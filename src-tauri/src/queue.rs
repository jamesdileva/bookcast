//! Generation queue (§4.6): one render at a time, priority = playing
//! episode, next two (JIT), then whole-book remainder. The worker is a
//! single FIFO consumer, so enqueue order *is* priority order.

use bookcast_core::db::{render_hash, BookRow, Db, EpisodeRow};
use bookcast_core::model::{CanonicalBook, EpisodePlanItem};
use bookcast_tts::engine::{voice_by_name, Engine, EngineConfig};
use bookcast_tts::render::{render_episode_with_engine, RenderOptions};
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;

#[derive(Clone)]
pub struct Shared {
    pub db: Arc<Mutex<Db>>,
    pub queued: Arc<Mutex<HashSet<String>>>,
    pub data_dir: PathBuf,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusEvent {
    episode_id: String,
    status: String,
}

fn emit_status(app: &AppHandle, episode_id: &str, status: &str) {
    let _ = app.emit(
        "episode://status",
        StatusEvent {
            episode_id: episode_id.to_string(),
            status: status.to_string(),
        },
    );
}

/// Effective model dir: DB setting wins, then BOOKCAST_MODEL_DIR env.
pub fn effective_model_dir(db: &Db) -> Option<PathBuf> {
    if let Ok(Some(s)) = db.get_setting("model_dir") {
        if !s.trim().is_empty() {
            return Some(PathBuf::from(s));
        }
    }
    std::env::var_os("BOOKCAST_MODEL_DIR").map(PathBuf::from)
}

pub fn effective_threads(db: &Db) -> i32 {
    db.get_setting("threads")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6)
}

pub fn ambience_path(shared: &Shared) -> Option<PathBuf> {
    let db = shared.db.lock().unwrap();
    db.get_setting("ambience_path")
        .ok()
        .flatten()
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

fn needs_render(ep: &EpisodeRow, book: &BookRow, ambience: Option<&str>) -> bool {
    if ep.status != "ready" {
        return true;
    }
    let Some(audio) = &ep.audio_path else {
        return true;
    };
    if !PathBuf::from(audio).exists() {
        return true;
    }
    ep.render_hash.as_deref() != Some(current_hash_str(ep, book, ambience).as_str())
}

fn current_hash_str(ep: &EpisodeRow, book: &BookRow, ambience: Option<&str>) -> String {
    render_hash(
        &ep.raw_text,
        &book.narrator_voice,
        Some(&book.host_voice),
        ambience,
        book.ambience_volume,
        ep.recap_text.as_deref(),
    )
}

/// Enqueue one episode if it needs rendering and isn't already queued.
/// Returns true if newly queued.
pub fn enqueue_one(shared: &Shared, tx: &mpsc::UnboundedSender<String>, episode_id: &str) -> bool {
    let ambience = ambience_path(shared);
    let ambience_str = ambience.as_ref().map(|p| p.to_string_lossy().into_owned());
    let should = {
        let db = shared.db.lock().unwrap();
        let Some(ep) = db.get_episode(episode_id).ok().flatten() else {
            return false;
        };
        let Some(book) = db.get_book(&ep.book_id).ok().flatten() else {
            return false;
        };
        needs_render(&ep, &book, ambience_str.as_deref())
    };
    if !should {
        return false;
    }
    {
        let mut q = shared.queued.lock().unwrap();
        if !q.insert(episode_id.to_string()) {
            return false;
        }
    }
    let _ = tx.send(episode_id.to_string());
    true
}

/// JIT: enqueue `episode_id` plus the next two, in that order (§1 principle 3).
pub fn enqueue_jit(shared: &Shared, tx: &mpsc::UnboundedSender<String>, episode_id: &str) -> usize {
    let book_id = {
        let db = shared.db.lock().unwrap();
        db.get_episode(episode_id)
            .ok()
            .flatten()
            .map(|e| (e.book_id.clone(), e.episode_number))
    };
    let Some((book_id, number)) = book_id else {
        return 0;
    };
    let mut count = 0;
    if enqueue_one(shared, tx, episode_id) {
        count += 1;
    }
    let following: Vec<String> = {
        let db = shared.db.lock().unwrap();
        db.list_episodes(&book_id)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.episode_number > number)
            .take(2)
            .map(|e| e.id)
            .collect()
    };
    for id in following {
        if enqueue_one(shared, tx, &id) {
            count += 1;
        }
    }
    count
}

/// Generate Whole Book: enqueue everything not yet rendered, in order.
pub fn enqueue_book(shared: &Shared, tx: &mpsc::UnboundedSender<String>, book_id: &str) -> usize {
    let ids: Vec<String> = {
        let db = shared.db.lock().unwrap();
        db.list_episodes(book_id)
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.id)
            .collect()
    };
    ids.iter().filter(|id| enqueue_one(shared, tx, id)).count()
}

pub async fn run_worker(app: AppHandle, shared: Shared, mut rx: mpsc::UnboundedReceiver<String>) {
    let mut engine: Option<Engine> = None;
    while let Some(episode_id) = rx.recv().await {
        process_one(&app, &shared, &mut engine, &episode_id).await;
        shared.queued.lock().unwrap().remove(&episode_id);
    }
}

async fn process_one(
    app: &AppHandle,
    shared: &Shared,
    engine_slot: &mut Option<Engine>,
    episode_id: &str,
) {
    // Snapshot inputs.
    let (ep_row, book_row) = {
        let db = shared.db.lock().unwrap();
        let ep = db.get_episode(episode_id).ok().flatten();
        let book = ep
            .as_ref()
            .and_then(|e| db.get_book(&e.book_id).ok().flatten());
        match (ep, book) {
            (Some(e), Some(b)) => (e, b),
            _ => return,
        }
    };

    let ambience = ambience_path(shared);
    let ambience_str = ambience.as_ref().map(|p| p.to_string_lossy().into_owned());
    let hash = current_hash_str(&ep_row, &book_row, ambience_str.as_deref());
    if ep_row.status == "ready"
        && ep_row.render_hash.as_deref() == Some(hash.as_str())
        && ep_row
            .audio_path
            .as_ref()
            .is_some_and(|p| PathBuf::from(p).exists())
    {
        emit_status(app, episode_id, "ready");
        return;
    }

    let model_dir = {
        let db = shared.db.lock().unwrap();
        effective_model_dir(&db)
    };
    let Some(model_dir) = model_dir else {
        mark_error(shared, app, episode_id, "No Kokoro model configured. Set model_dir in Settings or BOOKCAST_MODEL_DIR (see README).");
        return;
    };
    let threads = {
        let db = shared.db.lock().unwrap();
        effective_threads(&db)
    };
    let ffmpeg = {
        let db = shared.db.lock().unwrap();
        db.get_setting("ffmpeg_path")
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "ffmpeg".into())
    };

    // Load canonical book from the library copy.
    let parsed_path = shared
        .data_dir
        .join("library")
        .join(&book_row.id)
        .join("parsed_book.json");
    let book: CanonicalBook = match std::fs::read_to_string(&parsed_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
    {
        Some(b) => b,
        None => {
            mark_error(
                shared,
                app,
                episode_id,
                &format!("missing parsed book at {}", parsed_path.display()),
            );
            return;
        }
    };

    let total = {
        let db = shared.db.lock().unwrap();
        db.list_episodes(&book_row.id).map(|v| v.len()).unwrap_or(0) as u32
    };
    let item = EpisodePlanItem {
        episode_number: ep_row.episode_number as u32,
        title: ep_row.title.clone(),
        chapter_index: ep_row.chapter_index as usize,
        start_block: ep_row.start_block as u32,
        end_block: ep_row.end_block as u32,
        word_count: ep_row.word_count as usize,
        part: None,
        relaxed: false,
        excluded: false,
    };
    let out_path = shared
        .data_dir
        .join("library")
        .join(&book_row.id)
        .join("episodes")
        .join(format!("ep_{:03}.mp3", ep_row.episode_number));
    let out_path_str = out_path.to_string_lossy().into_owned();

    let narrator =
        voice_by_name(&book_row.narrator_voice).unwrap_or(bookcast_tts::engine::DEFAULT_NARRATOR);
    let host = voice_by_name(&book_row.host_voice);
    let gb_selected = narrator.sid >= 20 || host.is_some_and(|h| h.sid >= 20);
    let mut engine_cfg = EngineConfig::new(&model_dir);
    engine_cfg.threads = threads;
    engine_cfg.lexicons = if gb_selected {
        vec!["lexicon-gb-en.txt".into(), "lexicon-zh.txt".into()]
    } else {
        vec!["lexicon-us-en.txt".into(), "lexicon-zh.txt".into()]
    };

    let mut opts = RenderOptions::new(engine_cfg.clone(), shared.data_dir.join("work"));
    opts.narrator = narrator;
    opts.host = host;
    opts.ambience = ambience;
    opts.ambience_volume = book_row.ambience_volume;
    opts.ffmpeg = ffmpeg;
    opts.cover = book_row
        .cover_path
        .as_ref()
        .map(PathBuf::from)
        .filter(|p| p.exists());

    {
        let db = shared.db.lock().unwrap();
        let _ = db.set_episode_status(episode_id, "generating", None);
    }
    emit_status(app, episode_id, "generating");

    let taken = engine_slot.take();
    let result = tokio::task::spawn_blocking(move || {
        let eng = match taken {
            Some(e) => e,
            None => match Engine::load(&engine_cfg) {
                Ok(e) => e,
                Err(e) => return (None, Err(e.to_string())),
            },
        };
        let r = render_episode_with_engine(&eng, &book, &item, total, &opts, &out_path);
        (Some(eng), r.map_err(|e| e.to_string()))
    })
    .await;

    let (returned_engine, outcome) = match result {
        Ok(pair) => pair,
        Err(join_err) => (None, Err(format!("render task crashed: {join_err}"))),
    };
    *engine_slot = returned_engine;

    match outcome {
        Ok(report) => {
            let db = shared.db.lock().unwrap();
            let _ = db.complete_render(episode_id, &out_path_str, report.duration_s, &hash);
        }
        Err(msg) => {
            mark_error(shared, app, episode_id, &msg);
            return;
        }
    }
    emit_status(app, episode_id, "ready");
}

fn mark_error(shared: &Shared, app: &AppHandle, episode_id: &str, msg: &str) {
    let truncated: String = msg.chars().take(500).collect();
    {
        let db = shared.db.lock().unwrap();
        let _ = db.set_episode_status(episode_id, "error", Some(&truncated));
    }
    emit_status(app, episode_id, "error");
}
