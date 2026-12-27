//! LoreCast desktop backend (Tauri v2, Sprint 3).
//!
//! Commands mirror the sprint plan: import → preview (editable) → confirm →
//! queue-render → play. State lives in SQLite (`bookcast_core::db`) plus
//! on-disk drafts (`plan_draft.json`) so a preview survives restarts.

mod queue;

use bookcast_core::db::{BookRow, Db, EpisodeRow, InsertBookOutcome, NewEpisode};
use bookcast_core::epub::parse_epub_bytes;
use bookcast_core::model::{target_words_for_minutes, CanonicalBook, EpisodePlan, EpisodePlanItem};
use bookcast_core::ollama;
use bookcast_core::sanitize::split_sentences;
use bookcast_core::slicer::{
    self, merge_episodes, move_cut, plan_book, rename_episode, set_excluded, split_episode,
    SliceMode, SliceOptions,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::mpsc;

pub struct AppState {
    shared: queue::Shared,
    drafts: Arc<Mutex<HashMap<String, Draft>>>,
    book_cache: Arc<Mutex<HashMap<String, CanonicalBook>>>,
    queue_tx: mpsc::UnboundedSender<String>,
}

struct Draft {
    book: CanonicalBook,
    plan: EpisodePlan,
}

type CmdResult<T> = Result<T, String>;
fn serr<T: std::fmt::Display>(e: T) -> String {
    e.to_string()
}

// --- DTOs -------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookSummary {
    #[serde(flatten)]
    pub book: BookRow,
    pub episodes_total: usize,
    pub episodes_ready: usize,
    pub episodes_completed: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEpisode {
    pub index: usize,
    pub episode_number: u32,
    pub title: String,
    pub chapter_index: usize,
    pub start_block: u32,
    pub end_block: u32,
    pub word_count: usize,
    pub minutes: f64,
    pub part: Option<(u32, u32)>,
    pub relaxed: bool,
    pub excluded: bool,
    pub first_sentence: String,
    pub last_sentence: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewDto {
    pub book_id: String,
    pub title: String,
    pub author: Option<String>,
    pub total_words: usize,
    pub plan_confirmed: bool,
    pub episodes: Vec<PreviewEpisode>,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ImportResult {
    Preview { preview: PreviewDto },
    Duplicate { book_id: String },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsDto {
    /// Effective (resolved) model dir: setting, env, or auto-detected.
    pub model_dir: Option<String>,
    /// "setting" | "env" | "auto" | null when model_dir is null.
    pub model_dir_source: Option<String>,
    pub ffmpeg_path: String,
    pub threads: i32,
    pub target_minutes: f64,
    pub ambience_path: Option<String>,
    /// Defaults applied to newly imported books.
    pub default_narrator_voice: String,
    pub default_host_voice: String,
    pub default_ambience_volume: f64,
    pub pronunciation_pairs: Vec<queue::PronunciationPair>,
    pub ollama_enabled: bool,
    pub ollama_url: String,
    pub ollama_model: String,
    pub auto_recaps: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OllamaStatusDto {
    pub connected: bool,
    pub models: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistReport {
    pub preview: PreviewDto,
    pub changed: bool,
    pub checked: usize,
    pub note: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub dir: String,
    pub exported: Vec<String>,
    pub skipped: Vec<i32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDto {
    pub name: String,
    pub sid: i32,
    pub favorite: bool,
}

// --- helpers ------------------------------------------------------------------

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn library_dir(data_dir: &Path, book_id: &str) -> PathBuf {
    data_dir.join("library").join(book_id)
}

fn db_lock(state: &AppState) -> std::sync::MutexGuard<'_, Db> {
    state.shared.db.lock().unwrap()
}

fn default_target_minutes(state: &AppState) -> f64 {
    let db = db_lock(state);
    db.get_setting("target_minutes")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(9.0)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

fn first_last_sentences(book: &CanonicalBook, ep: &EpisodePlanItem) -> (String, String) {
    let mut first = String::new();
    let mut last = String::new();
    for sec in &book.sections {
        for b in &sec.blocks {
            if b.id() < ep.start_block || b.id() > ep.end_block {
                continue;
            }
            if let Some(text) = b.text() {
                let sentences = split_sentences(text);
                if first.is_empty() {
                    if let Some(s) = sentences.first() {
                        first = s.clone();
                    }
                }
                if let Some(s) = sentences.last() {
                    last = s.clone();
                }
            }
        }
    }
    (truncate_chars(&first, 160), truncate_chars(&last, 160))
}

fn preview_dto(book: &CanonicalBook, plan: &EpisodePlan, confirmed: bool) -> PreviewDto {
    PreviewDto {
        book_id: book.book_id.clone(),
        title: book.title.clone(),
        author: book.author.clone(),
        total_words: plan.total_words,
        plan_confirmed: confirmed,
        episodes: plan
            .episodes
            .iter()
            .enumerate()
            .map(|(index, ep)| {
                let (first_sentence, last_sentence) = first_last_sentences(book, ep);
                PreviewEpisode {
                    index,
                    episode_number: ep.episode_number,
                    title: ep.title.clone(),
                    chapter_index: ep.chapter_index,
                    start_block: ep.start_block,
                    end_block: ep.end_block,
                    word_count: ep.word_count,
                    minutes: ep.minutes(),
                    part: ep.part,
                    relaxed: ep.relaxed,
                    excluded: ep.excluded,
                    first_sentence,
                    last_sentence,
                }
            })
            .collect(),
    }
}

/// Keyword mood guess from the title/author/opening: the immediate value on
/// import (so covers already match) and the fallback when Ollama is offline.
fn heuristic_mood(book: &CanonicalBook) -> String {
    ollama::mood_heuristic(
        &book.title,
        book.author.as_deref(),
        &ollama::book_sample_text(book, 1200),
    )
}

/// Background, non-blocking mood classification via Ollama (§4.5). Only
/// replaces the keyword guess if the user hasn't picked a mood meanwhile.
fn spawn_mood_detection(
    app: AppHandle,
    shared: queue::Shared,
    book_id: String,
    book: CanonicalBook,
    heuristic: String,
) {
    tauri::async_runtime::spawn(async move {
        let Ok(cfg) = queue::resolve_ollama(&shared) else {
            return;
        };
        let mood = tokio::task::spawn_blocking(move || ollama::detect_mood(&cfg, &book))
            .await
            .ok()
            .flatten();
        let Some(mood) = mood else { return };
        if mood == heuristic {
            return;
        }
        let changed = {
            let db = shared.db.lock().unwrap();
            let current = db.get_book(&book_id).ok().flatten().map(|b| b.mood_preset);
            current.as_deref() == Some(heuristic.as_str())
                && db.set_book_mood(&book_id, &mood).is_ok()
        };
        if changed {
            let _ = app.emit("book://updated", book_id);
        }
    });
}

fn save_draft(state: &AppState, book_id: &str, draft: &Draft) -> CmdResult<()> {
    let dir = library_dir(&state.shared.data_dir, book_id);
    std::fs::create_dir_all(&dir).map_err(serr)?;
    let json = serde_json::to_string_pretty(&draft.plan).map_err(serr)?;
    std::fs::write(dir.join("plan_draft.json"), json).map_err(serr)?;
    state.drafts.lock().unwrap().insert(
        book_id.to_string(),
        Draft {
            book: draft.book.clone(),
            plan: draft.plan.clone(),
        },
    );
    Ok(())
}

fn load_book_cached(state: &AppState, book_id: &str) -> CmdResult<CanonicalBook> {
    if let Some(b) = state.book_cache.lock().unwrap().get(book_id) {
        return Ok(b.clone());
    }
    // Drafts hold the book too.
    if let Some(d) = state.drafts.lock().unwrap().get(book_id) {
        return Ok(d.book.clone());
    }
    let path = library_dir(&state.shared.data_dir, book_id).join("parsed_book.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot load parsed book {}: {e}", path.display()))?;
    let book: CanonicalBook = serde_json::from_str(&text).map_err(serr)?;
    state
        .book_cache
        .lock()
        .unwrap()
        .insert(book_id.to_string(), book.clone());
    Ok(book)
}

fn load_draft(state: &AppState, book_id: &str) -> CmdResult<Draft> {
    if let Some(d) = state.drafts.lock().unwrap().get(book_id) {
        return Ok(Draft {
            book: d.book.clone(),
            plan: d.plan.clone(),
        });
    }
    let book = load_book_cached(state, book_id)?;
    let dir = library_dir(&state.shared.data_dir, book_id);
    if let Ok(text) = std::fs::read_to_string(dir.join("plan_draft.json")) {
        if let Ok(plan) = serde_json::from_str::<EpisodePlan>(&text) {
            let draft = Draft { book, plan };
            save_draft(state, book_id, &draft)?;
            return Ok(draft);
        }
    }
    // Reconstruct from confirmed DB episodes.
    let (rows, target_minutes) = {
        let db = db_lock(state);
        let book_row = db
            .get_book(book_id)
            .map_err(serr)?
            .ok_or("book not found")?;
        let rows = db.list_episodes(book_id).map_err(serr)?;
        (rows, book_row.target_minutes)
    };
    if rows.is_empty() {
        return Err("no preview draft for this book; re-import it".into());
    }
    let episodes = rows
        .iter()
        .map(|r| EpisodePlanItem {
            episode_number: r.episode_number as u32,
            title: r.title.clone(),
            chapter_index: r.chapter_index as usize,
            start_block: r.start_block as u32,
            end_block: r.end_block as u32,
            word_count: r.word_count as usize,
            part: None,
            relaxed: false,
            excluded: false,
        })
        .collect();
    let total_words: usize = rows.iter().map(|r| r.word_count as usize).sum();
    let plan = EpisodePlan {
        book_id: book_id.to_string(),
        title: book.title.clone(),
        target_words: target_minutes.map(target_words_for_minutes),
        episodes,
        total_words,
    };
    let draft = Draft { book, plan };
    save_draft(state, book_id, &draft)?;
    Ok(draft)
}

fn raw_text_for(book: &CanonicalBook, start: u32, end: u32) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for sec in &book.sections {
        for b in &sec.blocks {
            if b.id() >= start && b.id() <= end {
                if let Some(t) = b.text() {
                    parts.push(t);
                }
            }
        }
    }
    parts.join("\n\n")
}

// --- commands -----------------------------------------------------------------

#[tauri::command]
async fn list_books(state: State<'_, AppState>) -> CmdResult<Vec<BookSummary>> {
    let db = db_lock(&state);
    let books = db.list_books().map_err(serr)?;
    let mut out = Vec::with_capacity(books.len());
    for b in books {
        let eps = db.list_episodes(&b.id).unwrap_or_default();
        out.push(BookSummary {
            episodes_ready: eps.iter().filter(|e| e.status == "ready").count(),
            episodes_completed: eps.iter().filter(|e| e.is_completed).count(),
            episodes_total: eps.len(),
            book: b,
        });
    }
    Ok(out)
}

#[tauri::command]
async fn import_book(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> CmdResult<ImportResult> {
    let path = PathBuf::from(&path);
    let ext_lower = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if ext_lower.as_deref() != Some("epub") && ext_lower.as_deref() != Some("pdf") {
        return Err("only .epub and .pdf import are supported".into());
    }
    let is_pdf = ext_lower.as_deref() == Some("pdf");
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let file_hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    {
        let db = db_lock(&state);
        if let Some(existing) = db.book_id_by_hash(&file_hash).map_err(serr)? {
            return Ok(ImportResult::Duplicate { book_id: existing });
        }
    }
    let (mut book, _report) = if is_pdf {
        bookcast_core::pdf::parse_pdf_bytes(&bytes).map_err(serr)?
    } else {
        parse_epub_bytes(&bytes).map_err(serr)?
    };
    let heuristic = heuristic_mood(&book);
    book.detected_mood = heuristic.clone();
    let book_id = book.book_id.clone();
    let minutes = default_target_minutes(&state);
    let opts = SliceOptions {
        mode: SliceMode::Preset {
            target_words: target_words_for_minutes(minutes),
        },
        include_front_back: false,
    };
    let plan = plan_book(&book, opts);

    // Persist library copy + parsed JSON.
    let dir = library_dir(&state.shared.data_dir, &book_id);
    std::fs::create_dir_all(dir.join("episodes")).map_err(serr)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("epub")
        .to_ascii_lowercase();
    let stored_source = dir.join(format!("source.{ext}"));
    std::fs::copy(&path, &stored_source).map_err(serr)?;
    let parsed_json = serde_json::to_string_pretty(&book).map_err(serr)?;
    std::fs::write(dir.join("parsed_book.json"), parsed_json).map_err(serr)?;

    let (default_narrator, default_host, default_volume) = {
        let db = db_lock(&state);
        let pick = |key: &str, fallback: &str| {
            db.get_setting(key)
                .ok()
                .flatten()
                .filter(|v| bookcast_tts::engine::voice_by_name(v).is_some())
                .unwrap_or_else(|| fallback.to_string())
        };
        (
            pick("default_narrator_voice", "af_bella"),
            pick("default_host_voice", "am_adam"),
            db.get_setting("default_ambience_volume")
                .ok()
                .flatten()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.12),
        )
    };
    let row = BookRow {
        id: book_id.clone(),
        title: book.title.clone(),
        author: book.author.clone(),
        source_path: stored_source.to_string_lossy().into_owned(),
        cover_path: None,
        mood_preset: book.detected_mood.clone(),
        narrator_voice: default_narrator,
        host_voice: default_host,
        ambience_volume: default_volume,
        file_hash: Some(file_hash),
        target_minutes: Some(minutes),
        plan_confirmed: false,
        recaps_enabled: true,
        created_at: now_unix(),
    };
    {
        let db = db_lock(&state);
        match db.insert_book(&row).map_err(serr)? {
            InsertBookOutcome::Duplicate(existing) => {
                return Ok(ImportResult::Duplicate { book_id: existing });
            }
            InsertBookOutcome::Inserted => {}
        }
    }
    let draft = Draft {
        book: book.clone(),
        plan: plan.clone(),
    };
    save_draft(&state, &book_id, &draft)?;
    state
        .book_cache
        .lock()
        .unwrap()
        .insert(book_id.clone(), book.clone());
    spawn_mood_detection(
        app,
        state.shared.clone(),
        book_id.clone(),
        book.clone(),
        heuristic,
    );
    Ok(ImportResult::Preview {
        preview: preview_dto(&book, &plan, false),
    })
}

/// Re-parse a stored book with the current parser (e.g. after a parser fix).
/// Keeps id, voices and audio settings; replaces the parsed book, draft and
/// any episodes (old block ranges/audio are invalid after re-parsing).
#[tauri::command]
async fn reparse_book(
    app: AppHandle,
    state: State<'_, AppState>,
    book_id: String,
) -> CmdResult<PreviewDto> {
    let row = {
        let db = db_lock(&state);
        db.get_book(&book_id)
            .map_err(serr)?
            .ok_or("book not found")?
    };
    let mut src = PathBuf::from(&row.source_path);
    if !src.is_file() {
        let lib = library_dir(&state.shared.data_dir, &book_id);
        src = match ["pdf", "epub"]
            .iter()
            .map(|e| lib.join(format!("source.{e}")))
            .find(|p| p.is_file())
        {
            Some(p) => p,
            None => return Err(format!("source file missing: {}", row.source_path)),
        };
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "pdf" && ext != "epub" {
        return Err(format!("unsupported stored source type '.{ext}'"));
    }
    let bytes = std::fs::read(&src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if row.file_hash.as_deref().is_some_and(|h| h != hash) {
        return Err("stored source file no longer matches this book".into());
    }
    let (mut book, _report) = if ext == "pdf" {
        bookcast_core::pdf::parse_pdf_bytes(&bytes).map_err(serr)?
    } else {
        parse_epub_bytes(&bytes).map_err(serr)?
    };
    let heuristic = heuristic_mood(&book);
    book.detected_mood = heuristic.clone();
    let opts = SliceOptions {
        mode: match row.target_minutes {
            Some(m) => SliceMode::Preset {
                target_words: target_words_for_minutes(m),
            },
            None => SliceMode::ByChapter,
        },
        include_front_back: false,
    };
    let plan = plan_book(&book, opts);

    let old_audio = {
        let db = db_lock(&state);
        let paths = db.replace_plan_after_reparse(&book_id).map_err(serr)?;
        db.refresh_book_metadata(&book_id, &book.title, book.author.as_deref(), &heuristic)
            .map_err(serr)?;
        paths
    };
    for p in old_audio {
        let _ = std::fs::remove_file(p);
    }
    let dir = library_dir(&state.shared.data_dir, &book_id);
    std::fs::create_dir_all(dir.join("episodes")).map_err(serr)?;
    let parsed_json = serde_json::to_string_pretty(&book).map_err(serr)?;
    std::fs::write(dir.join("parsed_book.json"), parsed_json).map_err(serr)?;
    let draft = Draft {
        book: book.clone(),
        plan: plan.clone(),
    };
    save_draft(&state, &book_id, &draft)?;
    state
        .book_cache
        .lock()
        .unwrap()
        .insert(book_id.clone(), book.clone());
    spawn_mood_detection(app, state.shared.clone(), book_id, book.clone(), heuristic);
    Ok(preview_dto(&book, &plan, false))
}

#[tauri::command]
async fn get_preview(state: State<'_, AppState>, book_id: String) -> CmdResult<PreviewDto> {
    let draft = load_draft(&state, &book_id)?;
    let confirmed = {
        let db = db_lock(&state);
        db.get_book(&book_id)
            .map_err(serr)?
            .map(|b| b.plan_confirmed)
            .unwrap_or(false)
    };
    Ok(preview_dto(&draft.book, &draft.plan, confirmed))
}

async fn with_draft_edit<F>(state: &AppState, book_id: &str, f: F) -> CmdResult<PreviewDto>
where
    F: FnOnce(&CanonicalBook, &mut EpisodePlan) -> Result<(), slicer::EditError>,
{
    let mut draft = load_draft(state, book_id)?;
    f(&draft.book, &mut draft.plan).map_err(serr)?;
    slicer::renumber_preview(&mut draft.plan);
    let dto = preview_dto(&draft.book, &draft.plan, false);
    save_draft(state, book_id, &draft)?;
    Ok(dto)
}

#[tauri::command]
async fn preview_move_cut(
    state: State<'_, AppState>,
    book_id: String,
    index: usize,
    new_end_block: u32,
) -> CmdResult<PreviewDto> {
    with_draft_edit(&state, &book_id, |book, plan| {
        move_cut(plan, book, index, new_end_block)
    })
    .await
}

#[tauri::command]
async fn preview_merge(
    state: State<'_, AppState>,
    book_id: String,
    index: usize,
) -> CmdResult<PreviewDto> {
    with_draft_edit(&state, &book_id, |book, plan| {
        merge_episodes(plan, book, index)
    })
    .await
}

#[tauri::command]
async fn preview_split(
    state: State<'_, AppState>,
    book_id: String,
    index: usize,
    at_block: u32,
) -> CmdResult<PreviewDto> {
    with_draft_edit(&state, &book_id, |book, plan| {
        split_episode(plan, book, index, at_block)
    })
    .await
}

#[tauri::command]
async fn preview_rename(
    state: State<'_, AppState>,
    book_id: String,
    index: usize,
    title: String,
) -> CmdResult<PreviewDto> {
    with_draft_edit(&state, &book_id, |_book, plan| {
        rename_episode(plan, index, &title)
    })
    .await
}

#[tauri::command]
async fn preview_exclude(
    state: State<'_, AppState>,
    book_id: String,
    index: usize,
    excluded: bool,
) -> CmdResult<PreviewDto> {
    with_draft_edit(&state, &book_id, |_book, plan| {
        set_excluded(plan, index, excluded)
    })
    .await
}

#[tauri::command]
async fn confirm_plan(state: State<'_, AppState>, book_id: String) -> CmdResult<Vec<EpisodeRow>> {
    let draft = load_draft(&state, &book_id)?;
    let mut items: Vec<NewEpisode> = Vec::new();
    for (i, ep) in draft
        .plan
        .episodes
        .iter()
        .filter(|e| !e.excluded)
        .enumerate()
    {
        let number = i as i32 + 1;
        items.push(NewEpisode {
            episode_number: number,
            title: ep.title.clone(),
            chapter_index: ep.chapter_index as i32,
            start_block: ep.start_block as i32,
            end_block: ep.end_block as i32,
            raw_text: raw_text_for(&draft.book, ep.start_block, ep.end_block),
            word_count: ep.word_count as i32,
        });
    }
    let outcome = {
        let db = db_lock(&state);
        db.confirm_plan(&book_id, &items).map_err(serr)?
    };
    for p in &outcome.audio_to_delete {
        let _ = std::fs::remove_file(p);
    }
    // Persist the confirmed numbering into the draft so preview matches DB.
    let mut draft = draft;
    let mut n = 0u32;
    for ep in draft.plan.episodes.iter_mut() {
        if ep.excluded {
            ep.episode_number = 0;
        } else {
            n += 1;
            ep.episode_number = n;
        }
    }
    save_draft(&state, &book_id, &draft)?;
    let db = db_lock(&state);
    db.list_episodes(&book_id).map_err(serr)
}

#[tauri::command]
async fn list_episodes(state: State<'_, AppState>, book_id: String) -> CmdResult<Vec<EpisodeRow>> {
    let db = db_lock(&state);
    db.list_episodes(&book_id).map_err(serr)
}

#[tauri::command]
async fn delete_book(state: State<'_, AppState>, book_id: String) -> CmdResult<()> {
    {
        let db = db_lock(&state);
        // collect audio paths first (rows cascade-delete with the book)
        let eps = db.list_episodes(&book_id).unwrap_or_default();
        for e in &eps {
            if let Some(p) = &e.audio_path {
                let _ = std::fs::remove_file(p);
            }
        }
        db.delete_book(&book_id).map_err(serr)?;
    }
    state.drafts.lock().unwrap().remove(&book_id);
    state.book_cache.lock().unwrap().remove(&book_id);
    let _ = std::fs::remove_dir_all(library_dir(&state.shared.data_dir, &book_id));
    Ok(())
}

#[tauri::command]
async fn save_position(
    state: State<'_, AppState>,
    episode_id: String,
    seconds: f64,
) -> CmdResult<()> {
    let (ep, book) = {
        let db = db_lock(&state);
        let ep = db
            .get_episode(&episode_id)
            .map_err(serr)?
            .ok_or("episode not found")?;
        let book = db
            .get_book(&ep.book_id)
            .map_err(serr)?
            .ok_or("book not found")?;
        (ep, book)
    };
    // Approximate block from elapsed fraction of the episode's words.
    let block = if let Some(dur) = ep.duration_seconds.filter(|d| *d > 0.0) {
        let canon = load_book_cached(&state, &ep.book_id)?;
        let frac = (seconds / dur).clamp(0.0, 1.0);
        let target_words = frac * ep.word_count as f64;
        let mut acc = 0usize;
        let mut found = ep.start_block;
        'outer: for sec in &canon.sections {
            for b in &sec.blocks {
                let bid = b.id() as i32;
                if bid < ep.start_block || bid > ep.end_block {
                    continue;
                }
                acc += b.word_count();
                found = bid;
                if acc as f64 >= target_words {
                    break 'outer;
                }
            }
        }
        let _ = book;
        Some(found)
    } else {
        None
    };
    let db = db_lock(&state);
    db.set_position(&episode_id, seconds, block).map_err(serr)
}

#[tauri::command]
async fn mark_completed(
    state: State<'_, AppState>,
    episode_id: String,
    completed: bool,
) -> CmdResult<()> {
    let db = db_lock(&state);
    db.set_completed(&episode_id, completed).map_err(serr)
}

#[tauri::command]
async fn enqueue_episode(state: State<'_, AppState>, episode_id: String) -> CmdResult<usize> {
    Ok(queue::enqueue_jit(
        &state.shared,
        &state.queue_tx,
        &episode_id,
    ))
}

#[tauri::command]
async fn enqueue_book(state: State<'_, AppState>, book_id: String) -> CmdResult<usize> {
    Ok(queue::enqueue_book(
        &state.shared,
        &state.queue_tx,
        &book_id,
    ))
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> CmdResult<SettingsDto> {
    let db = db_lock(&state);
    let get = |k: &str| db.get_setting(k).ok().flatten();
    let resolution = queue::resolve_model_dir(&db);
    let (ollama_enabled, ollama_url, ollama_model, auto_recaps) = queue::ollama_settings(&db);
    Ok(SettingsDto {
        model_dir: resolution.path.map(|p| p.to_string_lossy().into_owned()),
        model_dir_source: resolution.source.map(|s| s.as_str().to_string()),
        ffmpeg_path: get("ffmpeg_path").unwrap_or_else(|| "ffmpeg".into()),
        threads: queue::effective_threads(&db),
        target_minutes: get("target_minutes")
            .and_then(|s| s.parse().ok())
            .unwrap_or(9.0),
        ambience_path: get("ambience_path"),
        default_narrator_voice: get("default_narrator_voice")
            .filter(|v| bookcast_tts::engine::voice_by_name(v).is_some())
            .unwrap_or_else(|| "af_bella".into()),
        default_host_voice: get("default_host_voice")
            .filter(|v| bookcast_tts::engine::voice_by_name(v).is_some())
            .unwrap_or_else(|| "am_adam".into()),
        default_ambience_volume: get("default_ambience_volume")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.12),
        pronunciation_pairs: queue::pronunciation_pairs_setting(&db),
        ollama_enabled,
        ollama_url,
        ollama_model,
        auto_recaps,
    })
}

const ALLOWED_SETTINGS: &[&str] = &[
    "model_dir",
    "ffmpeg_path",
    "threads",
    "target_minutes",
    "ambience_path",
    "default_narrator_voice",
    "default_host_voice",
    "default_ambience_volume",
    "pronunciation_pairs",
    "ollama_enabled",
    "ollama_url",
    "ollama_model",
    "auto_recaps",
];

#[tauri::command]
async fn set_setting(state: State<'_, AppState>, key: String, value: String) -> CmdResult<()> {
    if !ALLOWED_SETTINGS.contains(&key.as_str()) {
        return Err(format!("unknown setting '{key}'"));
    }
    if (key == "default_narrator_voice" || key == "default_host_voice")
        && bookcast_tts::engine::voice_by_name(&value).is_none()
    {
        return Err(format!("unknown voice '{value}'"));
    }
    let value = match key.as_str() {
        "ollama_url" => {
            let trimmed = value.trim().to_string();
            ollama::validate_base_url(&trimmed)?;
            trimmed
        }
        "ollama_enabled" | "auto_recaps" => {
            if value != "0" && value != "1" {
                return Err(format!("'{key}' must be \"0\" or \"1\""));
            }
            value
        }
        _ => value,
    };
    let db = db_lock(&state);
    db.set_setting(&key, &value).map_err(serr)
}

#[tauri::command]
async fn ollama_models(
    state: State<'_, AppState>,
    url: Option<String>,
) -> CmdResult<OllamaStatusDto> {
    let base = match url {
        Some(u) => u.trim().to_string(),
        None => {
            let db = db_lock(&state);
            queue::ollama_settings(&db).1
        }
    };
    if let Err(e) = ollama::validate_base_url(&base) {
        return Ok(OllamaStatusDto {
            connected: false,
            models: Vec::new(),
            error: Some(e),
        });
    }
    let res = tokio::task::spawn_blocking(move || {
        ollama::list_models(&base, std::time::Duration::from_millis(1500))
    })
    .await
    .map_err(serr)?;
    Ok(match res {
        Ok(models) => OllamaStatusDto {
            connected: true,
            models,
            error: None,
        },
        Err(e) => OllamaStatusDto {
            connected: false,
            models: Vec::new(),
            error: Some(e),
        },
    })
}

/// Optional Ollama cut-point assist (§4.2): offer the model nearby candidate
/// breaks for each episode and let it pick the most natural; it can only
/// choose positions already in `cut_options`. Never fails on an offline or
/// confused model — returns the unchanged (or best-effort) preview + a note.
#[tauri::command]
async fn assist_cuts(state: State<'_, AppState>, book_id: String) -> CmdResult<AssistReport> {
    let mut draft = load_draft(&state, &book_id)?;
    let confirmed = {
        let db = db_lock(&state);
        db.get_book(&book_id)
            .map_err(serr)?
            .map(|b| b.plan_confirmed)
            .unwrap_or(false)
    };
    let cfg = match queue::resolve_ollama(&state.shared) {
        Ok(c) => c,
        Err(note) => {
            return Ok(AssistReport {
                preview: preview_dto(&draft.book, &draft.plan, confirmed),
                changed: false,
                checked: 0,
                note,
            })
        }
    };
    let mut changed = false;
    let mut checked = 0usize;
    for idx in 0..draft.plan.episodes.len().saturating_sub(1) {
        let candidates = slicer::cut_options(&draft.book, &draft.plan, idx);
        if candidates.len() < 2 {
            continue;
        }
        let cur = draft.plan.episodes[idx].end_block;
        if !candidates.iter().any(|c| c.end_block != cur) {
            continue;
        }
        let current_idx = candidates.iter().position(|c| c.end_block == cur);
        checked += 1;
        let cfg2 = cfg.clone();
        let cand2 = candidates.clone();
        let picked = tokio::task::spawn_blocking(move || ollama::choose_cut(&cfg2, &cand2))
            .await
            .map_err(serr)?;
        if let Some(choice) = picked {
            if Some(choice) != current_idx
                && move_cut(
                    &mut draft.plan,
                    &draft.book,
                    idx,
                    candidates[choice].end_block,
                )
                .is_ok()
            {
                changed = true;
            }
        }
    }
    if changed {
        slicer::renumber_preview(&mut draft.plan);
        save_draft(&state, &book_id, &draft)?;
    }
    let note = if checked == 0 {
        "No movable cuts in this plan (assist needs fixed-length episodes with nearby valid breaks)."
            .to_string()
    } else if changed {
        format!("Ollama reviewed {checked} cut(s) and moved to the most natural nearby breaks.")
    } else {
        format!("Ollama reviewed {checked} cut(s) and kept the current breaks.")
    };
    Ok(AssistReport {
        preview: preview_dto(&draft.book, &draft.plan, confirmed),
        changed,
        checked,
        note,
    })
}

/// Per-book mood + recap toggle (Sprint 6).
#[tauri::command]
async fn update_book_options(
    state: State<'_, AppState>,
    book_id: String,
    mood: Option<String>,
    recaps_enabled: Option<bool>,
) -> CmdResult<BookRow> {
    if let Some(m) = &mood {
        if !ollama::MOODS.contains(&m.as_str()) {
            return Err(format!("unknown mood '{m}'"));
        }
    }
    let db = db_lock(&state);
    db.update_book_options(&book_id, mood.as_deref(), recaps_enabled)
        .map_err(serr)?;
    db.get_book(&book_id)
        .map_err(serr)?
        .ok_or_else(|| "book not found".into())
}

/// Copy every ready episode MP3 into `out_dir` as `001 - Title.mp3` (Trap 14).
#[tauri::command]
async fn export_book(
    state: State<'_, AppState>,
    book_id: String,
    out_dir: String,
) -> CmdResult<ExportReport> {
    let dir = PathBuf::from(&out_dir);
    std::fs::create_dir_all(&dir).map_err(serr)?;
    let eps = {
        let db = db_lock(&state);
        db.list_episodes(&book_id).map_err(serr)?
    };
    let mut report = ExportReport {
        dir: out_dir.clone(),
        exported: Vec::new(),
        skipped: Vec::new(),
    };
    for ep in &eps {
        let ready = ep.status == "ready"
            && ep
                .audio_path
                .as_ref()
                .is_some_and(|p| Path::new(p).exists());
        if ready {
            let name = bookcast_core::export::episode_filename(ep.episode_number as u32, &ep.title);
            let src = ep.audio_path.as_ref().expect("checked ready");
            std::fs::copy(src, dir.join(&name))
                .map_err(|e| format!("copy {}: {e}", dir.display()))?;
            report.exported.push(name);
        } else {
            report.skipped.push(ep.episode_number);
        }
    }
    Ok(report)
}

#[tauri::command]
async fn set_book_voices(
    state: State<'_, AppState>,
    book_id: String,
    narrator: String,
    host: Option<String>,
    ambience_volume: Option<f64>,
) -> CmdResult<BookRow> {
    if bookcast_tts::engine::voice_by_name(&narrator).is_none() {
        return Err(format!("unknown narrator voice '{narrator}'"));
    }
    if let Some(h) = &host {
        if bookcast_tts::engine::voice_by_name(h).is_none() {
            return Err(format!("unknown host voice '{h}'"));
        }
    }
    let db = db_lock(&state);
    db.update_book_voices(&book_id, &narrator, host.as_deref(), ambience_volume, None)
        .map_err(serr)?;
    db.get_book(&book_id)
        .map_err(serr)?
        .ok_or_else(|| "book not found".into())
}

#[tauri::command]
async fn voices() -> CmdResult<Vec<VoiceDto>> {
    Ok(bookcast_tts::ENGLISH_VOICES
        .iter()
        .map(|v| VoiceDto {
            name: v.name.to_string(),
            sid: v.sid,
            favorite: bookcast_tts::engine::FAVORITE_VOICES.contains(&v.name),
        })
        .collect())
}

// --- bootstrap ------------------------------------------------------------------

pub fn run() {
    let (queue_tx, queue_rx) = mpsc::unbounded_channel::<String>();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let data_dir = app.handle().path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let db_path = data_dir.join("lorecast.db");
            let db = Db::open(&db_path)
                .map_err(|e| Box::<dyn std::error::Error>::from(e.to_string()))?;
            let reset = db.reset_generating_to_pending().unwrap_or(0);
            if reset > 0 {
                eprintln!(
                    "[lorecast] startup recovery: reset {reset} generating episode(s) to pending"
                );
            }
            let shared = queue::Shared {
                db: Arc::new(Mutex::new(db)),
                queued: Arc::new(Mutex::new(std::collections::HashSet::new())),
                data_dir: data_dir.clone(),
            };
            app.manage(AppState {
                shared: shared.clone(),
                drafts: Arc::new(Mutex::new(HashMap::new())),
                book_cache: Arc::new(Mutex::new(HashMap::new())),
                queue_tx: queue_tx.clone(),
            });
            let handle: AppHandle = app.handle().clone();
            tauri::async_runtime::spawn(queue::run_worker(handle, shared, queue_rx));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_books,
            import_book,
            get_preview,
            reparse_book,
            preview_move_cut,
            preview_merge,
            preview_split,
            preview_rename,
            preview_exclude,
            confirm_plan,
            list_episodes,
            delete_book,
            save_position,
            mark_completed,
            enqueue_episode,
            enqueue_book,
            get_settings,
            set_setting,
            set_book_voices,
            voices,
            export_book,
            ollama_models,
            assist_cuts,
            update_book_options,
        ])
        .run(tauri::generate_context!())
        .expect("error while running LoreCast");
}
