//! Generation queue (§4.6): one render at a time, priority = playing
//! episode, next two (JIT), then whole-book remainder. The worker is a
//! single FIFO consumer, so enqueue order *is* priority order.

use bookcast_core::db::{render_hash, BookRow, Db, EpisodeRow};
use bookcast_core::model::{CanonicalBook, EpisodePlanItem};
use bookcast_core::ollama::{self, OllamaConfig};
use bookcast_tts::engine::{voice_by_name, Engine, EngineConfig};
use bookcast_tts::render::{render_episode_with_engine, RenderOptions};
use serde::{Deserialize, Serialize};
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

/// Where the effective model dir came from (shown in Settings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModelDirSource {
    Setting,
    Env,
    /// Found by auto-detection (bundled resources or repo-relative layout).
    Auto,
}

impl ModelDirSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelDirSource::Setting => "setting",
            ModelDirSource::Env => "env",
            ModelDirSource::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelDirResolution {
    pub path: Option<PathBuf>,
    pub source: Option<ModelDirSource>,
    /// Candidate paths that were checked (for error messages).
    pub searched: Vec<PathBuf>,
}

/// A directory counts as a Kokoro model dir if it has the files the engine loads.
pub fn is_model_dir(p: &std::path::Path) -> bool {
    [
        "model.onnx",
        "voices.bin",
        "tokens.txt",
        "lexicon-us-en.txt",
    ]
    .iter()
    .all(|f| p.join(f).is_file())
        && p.join("espeak-ng-data").is_dir()
}

const MODEL_SUBDIRS: &[&str] = &[
    "models/kokoro-multi-lang-v1_0",
    "spikes/sprint0-tts/models/kokoro-multi-lang-v1_0",
];

/// Auto-detection candidates, most-specific first: bundled resources next to
/// the exe (Sprint 7 layout), then `<cwd>` and each ancestor × MODEL_SUBDIRS
/// (covers `tauri dev` from repo root or from `src-tauri/`).
pub fn auto_candidates(cwd: &std::path::Path, exe_dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = vec![exe_dir.join("resources/models/kokoro-multi-lang-v1_0")];
    for anc in cwd.ancestors() {
        for sub in MODEL_SUBDIRS {
            out.push(anc.join(sub));
        }
    }
    out
}

fn auto_detect(
    cwd: &std::path::Path,
    exe_dir: &std::path::Path,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let candidates = auto_candidates(cwd, exe_dir);
    for c in &candidates {
        if is_model_dir(c) {
            return (Some(c.clone()), candidates);
        }
    }
    (None, candidates)
}

/// Resolve the effective model dir: DB setting → BOOKCAST_MODEL_DIR env →
/// auto-detection. A configured-but-invalid setting/env still wins as a
/// *value* (Settings shows it, renders fail with that path in the error) —
/// except we fall through to auto-detection when the configured path does
/// not look like a model dir, so a stale setting can't block a good
/// auto-detected one. (User report, 2026-12-23: Settings empty + render
/// error expected auto-fill.)
pub fn resolve_model_dir(db: &Db) -> ModelDirResolution {
    let mut searched: Vec<PathBuf> = Vec::new();
    if let Ok(Some(s)) = db.get_setting("model_dir") {
        if !s.trim().is_empty() {
            let p = PathBuf::from(&s);
            searched.push(p.clone());
            if is_model_dir(&p) {
                return ModelDirResolution {
                    path: Some(p),
                    source: Some(ModelDirSource::Setting),
                    searched,
                };
            }
            // fall through to auto-detection below, keeping the bad path recorded
        }
    }
    if let Some(env) = std::env::var_os("BOOKCAST_MODEL_DIR") {
        let p = PathBuf::from(&env);
        searched.push(p.clone());
        if is_model_dir(&p) {
            return ModelDirResolution {
                path: Some(p),
                source: Some(ModelDirSource::Env),
                searched,
            };
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| cwd.clone());
    let (found, mut auto_searched) = auto_detect(&cwd, &exe_dir);
    searched.append(&mut auto_searched);
    ModelDirResolution {
        source: found.as_ref().map(|_| ModelDirSource::Auto),
        path: found,
        searched,
    }
}

/// Human-readable "no model" error listing what was searched.
pub fn no_model_message(searched: &[PathBuf]) -> String {
    let shown: Vec<String> = searched
        .iter()
        .take(8)
        .map(|p| p.display().to_string())
        .collect();
    format!(
        "No Kokoro model found. Set the model directory in Settings (Browse…), set \
         BOOKCAST_MODEL_DIR, or place kokoro-multi-lang-v1_0 under ./models. \
         Searched: {}",
        shown.join("; ")
    )
}

/// One pronunciation pair (`find` → `say as`, §4.3/Sprint 5 settings).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PronunciationPair {
    pub find: String,
    pub say: String,
}

/// Parse the `pronunciation_pairs` setting (JSON array; invalid → empty).
pub fn parse_pronunciation_pairs(json: &str) -> Vec<(String, String)> {
    serde_json::from_str::<Vec<PronunciationPair>>(json)
        .map(|v| v.into_iter().map(|p| (p.find, p.say)).collect())
        .unwrap_or_default()
}

pub fn pronunciation_pairs_setting(db: &Db) -> Vec<PronunciationPair> {
    db.get_setting("pronunciation_pairs")
        .ok()
        .flatten()
        .map(|s| {
            parse_pronunciation_pairs(&s)
                .into_iter()
                .map(|(find, say)| PronunciationPair { find, say })
                .collect()
        })
        .unwrap_or_default()
}

pub fn effective_threads(db: &Db) -> i32 {
    db.get_setting("threads")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6)
}

/// Ollama settings snapshot: (enabled, base_url, model, auto_recaps).
/// Defaults keep the feature on when a local server is reachable.
pub fn ollama_settings(db: &Db) -> (bool, String, String, bool) {
    let get = |k: &str| db.get_setting(k).ok().flatten();
    let enabled = get("ollama_enabled").map(|v| v != "0").unwrap_or(true);
    let url = get("ollama_url")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ollama::DEFAULT_BASE_URL.to_string());
    let model = get("ollama_model").unwrap_or_default();
    let auto_recaps = get("auto_recaps").map(|v| v != "0").unwrap_or(true);
    (enabled, url, model, auto_recaps)
}

/// Usable Ollama config or a human-readable reason it isn't available.
/// Empty model setting auto-picks the first installed model.
pub fn resolve_ollama(shared: &Shared) -> Result<OllamaConfig, String> {
    let (enabled, url, model, _auto_recaps) = {
        let db = shared.db.lock().unwrap();
        ollama_settings(&db)
    };
    if !enabled {
        return Err("Ollama is disabled in Settings.".into());
    }
    ollama::validate_base_url(&url)?;
    let models = ollama::list_models(&url, ollama::CHECK_TIMEOUT)
        .map_err(|e| format!("Ollama is not reachable at {url}: {e}"))?;
    let model = if model.trim().is_empty() {
        models
            .into_iter()
            .next()
            .ok_or_else(|| format!("Ollama at {url} has no models installed."))?
    } else {
        model
    };
    Ok(OllamaConfig {
        base_url: url,
        model,
        timeout: ollama::DEFAULT_TIMEOUT,
    })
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
    let (mut ep_row, book_row) = {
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

    // Optional Ollama enhancement (§4.5), before hashing: any failure falls
    // back to the slicer title, skips the recap, and never blocks the render.
    let auto_recaps = {
        let db = shared.db.lock().unwrap();
        ollama_settings(&db).3
    };
    let recaps_for_book = book_row.recaps_enabled && auto_recaps;
    if !recaps_for_book && ep_row.recap_text.is_some() {
        let db = shared.db.lock().unwrap();
        let _ = db.set_episode_recap(episode_id, None);
        ep_row.recap_text = None;
    }
    if let Ok(cfg) = resolve_ollama(shared) {
        let want_title = ep_row.render_hash.is_none();
        let prev_text: Option<String> =
            if recaps_for_book && ep_row.episode_number > 1 && ep_row.recap_text.is_none() {
                let db = shared.db.lock().unwrap();
                db.get_episode_by_number(&book_row.id, ep_row.episode_number - 1)
                    .ok()
                    .flatten()
                    .map(|p| p.raw_text)
            } else {
                None
            };
        if want_title || prev_text.is_some() {
            let raw = ep_row.raw_text.clone();
            let res = tokio::task::spawn_blocking(move || {
                let title = if want_title {
                    ollama::generate_title(&cfg, &raw)
                } else {
                    None
                };
                let recap = prev_text
                    .as_deref()
                    .and_then(|p| ollama::generate_recap(&cfg, p));
                (title, recap)
            })
            .await;
            if let Ok((title, recap)) = res {
                let db = shared.db.lock().unwrap();
                if let Some(t) = title {
                    if db.set_episode_title(episode_id, &t).is_ok() {
                        ep_row.title = t;
                    }
                }
                if let Some(r) = recap {
                    if db.set_episode_recap(episode_id, Some(&r)).is_ok() {
                        ep_row.recap_text = Some(r);
                    }
                }
            }
        }
    }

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

    let resolution = {
        let db = shared.db.lock().unwrap();
        resolve_model_dir(&db)
    };
    let Some(model_dir) = resolution.path.clone() else {
        mark_error(
            shared,
            app,
            episode_id,
            &no_model_message(&resolution.searched),
        );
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
    let mut book: CanonicalBook = match std::fs::read_to_string(&parsed_path)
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

    let pronunciation = {
        let db = shared.db.lock().unwrap();
        pronunciation_pairs_setting(&db)
            .into_iter()
            .map(|p| (p.find, p.say))
            .collect::<Vec<_>>()
    };
    let mut opts = RenderOptions::new(engine_cfg.clone(), shared.data_dir.join("work"));
    opts.narrator = narrator;
    opts.host = host;
    opts.ambience = ambience;
    opts.ambience_volume = book_row.ambience_volume;
    opts.pronunciation = pronunciation;
    opts.ffmpeg = ffmpeg;
    opts.cover = book_row
        .cover_path
        .as_ref()
        .map(PathBuf::from)
        .filter(|p| p.exists());
    // No book cover yet (extraction is later polish): generate art per episode.
    opts.generate_cover = opts.cover.is_none();
    // Cover art follows the (possibly user-chosen) book mood from the DB.
    book.detected_mood = book_row.mood_preset.clone();
    opts.recap = ep_row.recap_text.clone();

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn make_fake_model(dir: &Path) {
        std::fs::create_dir_all(dir.join("espeak-ng-data")).unwrap();
        for f in [
            "model.onnx",
            "voices.bin",
            "tokens.txt",
            "lexicon-us-en.txt",
        ] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
    }

    fn temp_root(tag: &str) -> PathBuf {
        let p =
            std::env::temp_dir().join(format!("bookcast-model-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn is_model_dir_checks_required_files() {
        let root = temp_root("isdir");
        let dir = root.join("m");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_model_dir(&dir), "empty dir is not a model dir");
        make_fake_model(&dir);
        assert!(is_model_dir(&dir));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn setting_wins_when_valid() {
        let root = temp_root("setting");
        let dir = root.join("custom-model");
        make_fake_model(&dir);
        let db = Db::open_in_memory().unwrap();
        db.set_setting("model_dir", &dir.to_string_lossy()).unwrap();
        let res = resolve_model_dir(&db);
        assert_eq!(res.path.as_deref(), Some(dir.as_path()));
        assert_eq!(res.source, Some(ModelDirSource::Setting));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn auto_detect_finds_spikes_layout_from_ancestors() {
        let root = temp_root("auto");
        // simulate repo layout: root/spikes/sprint0-tts/models/kokoro-multi-lang-v1_0
        let model = root.join("spikes/sprint0-tts/models/kokoro-multi-lang-v1_0");
        make_fake_model(&model);
        // cwd is a nested dir (like src-tauri/): ancestors must find it
        let cwd = root.join("src-tauri");
        std::fs::create_dir_all(&cwd).unwrap();
        let (found, _searched) = auto_detect(&cwd, &root.join("bin"));
        assert_eq!(found.as_deref(), Some(model.as_path()));
        // also from repo root itself
        let (found2, _) = auto_detect(&root, &root.join("bin"));
        assert_eq!(found2.as_deref(), Some(model.as_path()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ollama_settings_default_on_and_respect_overrides() {
        let db = Db::open_in_memory().unwrap();
        let (enabled, url, model, auto_recaps) = ollama_settings(&db);
        assert!(enabled);
        assert_eq!(url, "http://localhost:11434");
        assert!(model.is_empty());
        assert!(auto_recaps);
        db.set_setting("ollama_enabled", "0").unwrap();
        db.set_setting("ollama_url", "http://127.0.0.1:11434")
            .unwrap();
        db.set_setting("ollama_model", "qwen2.5:7b-instruct")
            .unwrap();
        db.set_setting("auto_recaps", "0").unwrap();
        let (enabled, url, model, auto_recaps) = ollama_settings(&db);
        assert!(!enabled);
        assert_eq!(url, "http://127.0.0.1:11434");
        assert_eq!(model, "qwen2.5:7b-instruct");
        assert!(!auto_recaps);
    }

    #[test]
    fn pronunciation_pairs_parse() {
        let v = parse_pronunciation_pairs(
            r#"[{"find":"Marta","say":"Mar-tah"},{"find":"x","say":"y"}]"#,
        );
        assert_eq!(
            v,
            vec![("Marta".into(), "Mar-tah".into()), ("x".into(), "y".into())]
        );
        assert!(parse_pronunciation_pairs("not json").is_empty());
        assert!(parse_pronunciation_pairs("").is_empty());
    }

    #[test]
    fn no_model_message_lists_searched_paths() {
        let msg = no_model_message(&[PathBuf::from("/a/b"), PathBuf::from("/c/d")]);
        assert!(msg.contains("/a/b"), "{msg}");
        assert!(msg.contains("Settings"), "{msg}");
    }
}
