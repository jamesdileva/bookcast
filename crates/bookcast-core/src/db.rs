//! SQLite persistence (architecture §5, Sprint 3a — the dedicated schema task).
//!
//! Schema evolves only here, behind `user_version` migrations. v1 is §5 as
//! written (defaults from the Sprint 0 human voice picks: narrator
//! `af_bella`, host `am_adam`); v2 adds `books.recaps_enabled` (Sprint 6).

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

pub type Result<T> = std::result::Result<T, rusqlite::Error>;

const SCHEMA_V1: &str = r"
CREATE TABLE IF NOT EXISTS books (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    author TEXT,
    source_path TEXT NOT NULL,
    cover_path TEXT,
    mood_preset TEXT DEFAULT 'neutral_warm',
    narrator_voice TEXT DEFAULT 'af_bella',
    host_voice TEXT DEFAULT 'am_adam',
    ambience_volume REAL DEFAULT 0.12,
    file_hash TEXT UNIQUE,
    target_minutes REAL,
    plan_confirmed INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS episodes (
    id TEXT PRIMARY KEY,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    episode_number INTEGER NOT NULL,
    title TEXT NOT NULL,
    chapter_index INTEGER NOT NULL,
    start_block INTEGER NOT NULL,
    end_block INTEGER NOT NULL,
    recap_text TEXT,
    raw_text TEXT NOT NULL,
    word_count INTEGER NOT NULL,
    duration_seconds REAL,
    audio_path TEXT,
    status TEXT DEFAULT 'pending',
    playback_position_sec REAL DEFAULT 0.0,
    playback_block INTEGER,
    is_completed INTEGER DEFAULT 0,
    render_hash TEXT,
    error_message TEXT,
    UNIQUE (book_id, episode_number)
);
CREATE INDEX IF NOT EXISTS idx_episodes_book ON episodes(book_id, episode_number);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

const SCHEMA_V2: &str = "ALTER TABLE books ADD COLUMN recaps_enabled INTEGER NOT NULL DEFAULT 1;";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookRow {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub source_path: String,
    pub cover_path: Option<String>,
    pub mood_preset: String,
    pub narrator_voice: String,
    pub host_voice: String,
    pub ambience_volume: f64,
    pub file_hash: Option<String>,
    pub target_minutes: Option<f64>,
    pub plan_confirmed: bool,
    pub recaps_enabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeRow {
    pub id: String,
    pub book_id: String,
    pub episode_number: i32,
    pub title: String,
    pub chapter_index: i32,
    pub start_block: i32,
    pub end_block: i32,
    pub recap_text: Option<String>,
    pub raw_text: String,
    pub word_count: i32,
    pub duration_seconds: Option<f64>,
    pub audio_path: Option<String>,
    pub status: String,
    pub playback_position_sec: f64,
    pub playback_block: Option<i32>,
    pub is_completed: bool,
    pub render_hash: Option<String>,
    pub error_message: Option<String>,
}

/// One episode to persist at confirm time (backend fills raw_text from blocks).
#[derive(Debug, Clone)]
pub struct NewEpisode {
    pub episode_number: i32,
    pub title: String,
    pub chapter_index: i32,
    pub start_block: i32,
    pub end_block: i32,
    pub raw_text: String,
    pub word_count: i32,
}

#[derive(Debug, Default)]
pub struct ConfirmOutcome {
    /// Audio files whose episodes changed/disappeared — backend unlinks these
    /// (§4.2.1: changing the plan deletes affected audio).
    pub audio_to_delete: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InsertBookOutcome {
    Inserted,
    /// Same file content already imported under this book id.
    Duplicate(String),
}

pub struct Db {
    conn: Connection,
}

fn episode_id(book_id: &str, number: i32, start: i32, end: i32) -> String {
    let digest = Sha256::digest(format!("{book_id}:{number}:{start}:{end}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..24].to_string()
}

const BOOK_COLS: &str = "id, title, author, source_path, cover_path, mood_preset, \
    narrator_voice, host_voice, ambience_volume, file_hash, target_minutes, \
    plan_confirmed, created_at, recaps_enabled";
const EP_COLS: &str = "id, book_id, episode_number, title, chapter_index, start_block, \
    end_block, recap_text, raw_text, word_count, duration_seconds, audio_path, status, \
    playback_position_sec, playback_block, is_completed, render_hash, error_message";

fn row_book(r: &rusqlite::Row<'_>) -> rusqlite::Result<BookRow> {
    Ok(BookRow {
        id: r.get(0)?,
        title: r.get(1)?,
        author: r.get(2)?,
        source_path: r.get(3)?,
        cover_path: r.get(4)?,
        mood_preset: r.get(5)?,
        narrator_voice: r.get(6)?,
        host_voice: r.get(7)?,
        ambience_volume: r.get(8)?,
        file_hash: r.get(9)?,
        target_minutes: r.get(10)?,
        plan_confirmed: r.get::<_, i64>(11)? != 0,
        created_at: r.get(12)?,
        recaps_enabled: r.get::<_, i64>(13)? != 0,
    })
}

fn row_episode(r: &rusqlite::Row<'_>) -> rusqlite::Result<EpisodeRow> {
    Ok(EpisodeRow {
        id: r.get(0)?,
        book_id: r.get(1)?,
        episode_number: r.get(2)?,
        title: r.get(3)?,
        chapter_index: r.get(4)?,
        start_block: r.get(5)?,
        end_block: r.get(6)?,
        recap_text: r.get(7)?,
        raw_text: r.get(8)?,
        word_count: r.get(9)?,
        duration_seconds: r.get(10)?,
        audio_path: r.get(11)?,
        status: r.get(12)?,
        playback_position_sec: r.get(13)?,
        playback_block: r.get(14)?,
        is_completed: r.get::<_, i64>(15)? != 0,
        render_hash: r.get(16)?,
        error_message: r.get(17)?,
    })
}

impl Db {
    /// Open (creating if needed) the database at `path`, applying schema v1.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).ok();
            }
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch(SCHEMA_V1)?;
            conn.pragma_update(None, "user_version", "1")?;
        }
        if version < 2 {
            conn.execute_batch(SCHEMA_V2)?;
            conn.pragma_update(None, "user_version", "2")?;
        }
        Ok(Db { conn })
    }

    pub fn insert_book(&self, b: &BookRow) -> Result<InsertBookOutcome> {
        if let Some(hash) = &b.file_hash {
            if let Some(existing) = self.book_id_by_hash(hash)? {
                if existing != b.id {
                    return Ok(InsertBookOutcome::Duplicate(existing));
                }
            }
        }
        self.conn.execute(
            &format!("INSERT OR REPLACE INTO books ({BOOK_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)"),
            params![
                b.id, b.title, b.author, b.source_path, b.cover_path, b.mood_preset,
                b.narrator_voice, b.host_voice, b.ambience_volume, b.file_hash,
                b.target_minutes, b.plan_confirmed as i64, b.created_at,
                b.recaps_enabled as i64
            ],
        )?;
        Ok(InsertBookOutcome::Inserted)
    }

    pub fn book_id_by_hash(&self, hash: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT id FROM books WHERE file_hash = ?1",
                params![hash],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn get_book(&self, id: &str) -> Result<Option<BookRow>> {
        self.conn
            .query_row(
                &format!("SELECT {BOOK_COLS} FROM books WHERE id = ?1"),
                params![id],
                row_book,
            )
            .optional()
    }

    pub fn list_books(&self) -> Result<Vec<BookRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {BOOK_COLS} FROM books ORDER BY created_at DESC"
        ))?;
        let rows = stmt.query_map([], row_book)?;
        rows.collect()
    }

    pub fn delete_book(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM books WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Fresh parse replaces the plan: drop old episode rows (their ranges and
    /// audio no longer match the new text) and mark the plan unconfirmed.
    /// Returns the old audio paths so the caller can delete the files.
    pub fn replace_plan_after_reparse(&self, book_id: &str) -> Result<Vec<String>> {
        let paths: Vec<String> = self
            .list_episodes(book_id)?
            .into_iter()
            .filter_map(|e| e.audio_path)
            .collect();
        self.conn
            .execute("DELETE FROM episodes WHERE book_id = ?1", params![book_id])?;
        self.set_plan_confirmed(book_id, false)?;
        Ok(paths)
    }

    /// Update title/author/mood from a fresh parse (voices and audio settings
    /// stay untouched).
    pub fn refresh_book_metadata(
        &self,
        book_id: &str,
        title: &str,
        author: Option<&str>,
        mood_preset: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET title=?2, author=?3, mood_preset=?4 WHERE id=?1",
            params![book_id, title, author, mood_preset],
        )?;
        Ok(())
    }

    /// Per-book options edited from the UI: `None` leaves a field alone.
    pub fn update_book_options(
        &self,
        book_id: &str,
        mood: Option<&str>,
        recaps_enabled: Option<bool>,
    ) -> Result<()> {
        if let Some(m) = mood {
            self.conn.execute(
                "UPDATE books SET mood_preset=?2 WHERE id=?1",
                params![book_id, m],
            )?;
        }
        if let Some(r) = recaps_enabled {
            self.conn.execute(
                "UPDATE books SET recaps_enabled=?2 WHERE id=?1",
                params![book_id, r as i64],
            )?;
        }
        Ok(())
    }

    pub fn set_book_mood(&self, book_id: &str, mood: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET mood_preset=?2 WHERE id=?1",
            params![book_id, mood],
        )?;
        Ok(())
    }

    pub fn set_plan_confirmed(&self, book_id: &str, confirmed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET plan_confirmed = ?2 WHERE id = ?1",
            params![book_id, confirmed as i64],
        )?;
        Ok(())
    }

    pub fn update_book_voices(
        &self,
        book_id: &str,
        narrator: &str,
        host: Option<&str>,
        ambience_volume: Option<f64>,
        target_minutes: Option<Option<f64>>,
    ) -> Result<()> {
        if let Some(t) = target_minutes {
            self.conn.execute(
                "UPDATE books SET target_minutes = ?2 WHERE id = ?1",
                params![book_id, t],
            )?;
        }
        if let Some(v) = ambience_volume {
            self.conn.execute(
                "UPDATE books SET ambience_volume = ?2 WHERE id = ?1",
                params![book_id, v],
            )?;
        }
        self.conn.execute(
            "UPDATE books SET narrator_voice = ?2, host_voice = COALESCE(?3, host_voice) WHERE id = ?1",
            params![book_id, narrator, host],
        )?;
        Ok(())
    }

    /// Persist a confirmed plan. Episodes whose number+range are unchanged
    /// keep their row (status/audio/position/render_hash survive); changed or
    /// removed episodes have their audio paths reported for deletion.
    pub fn confirm_plan(&self, book_id: &str, items: &[NewEpisode]) -> Result<ConfirmOutcome> {
        let mut outcome = ConfirmOutcome::default();
        let old: HashMap<i32, EpisodeRow> = self
            .list_episodes(book_id)?
            .into_iter()
            .map(|e| (e.episode_number, e))
            .collect();
        let new_numbers: HashMap<i32, &NewEpisode> =
            items.iter().map(|e| (e.episode_number, e)).collect();

        for (num, old_ep) in &old {
            if !new_numbers.contains_key(num) {
                if let Some(p) = &old_ep.audio_path {
                    outcome.audio_to_delete.push(p.clone());
                }
            }
        }

        for item in items {
            let unchanged = old.get(&item.episode_number).is_some_and(|o| {
                o.start_block == item.start_block && o.end_block == item.end_block
            });
            if unchanged {
                let o = &old[&item.episode_number];
                self.conn.execute(
                    "UPDATE episodes SET title=?2, chapter_index=?3, raw_text=?4, word_count=?5 \
                     WHERE id=?1",
                    params![
                        o.id,
                        item.title,
                        item.chapter_index,
                        item.raw_text,
                        item.word_count
                    ],
                )?;
            } else {
                if let Some(o) = old.get(&item.episode_number) {
                    if let Some(p) = &o.audio_path {
                        outcome.audio_to_delete.push(p.clone());
                    }
                    self.conn
                        .execute("DELETE FROM episodes WHERE id=?1", params![o.id])?;
                }
                self.conn.execute(
                    &format!(
                        "INSERT INTO episodes ({EP_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9,NULL,NULL,'pending',0.0,NULL,0,NULL,NULL)"
                    ),
                    params![
                        episode_id(book_id, item.episode_number, item.start_block, item.end_block),
                        book_id,
                        item.episode_number,
                        item.title,
                        item.chapter_index,
                        item.start_block,
                        item.end_block,
                        item.raw_text,
                        item.word_count
                    ],
                )?;
            }
        }
        // Remove leftovers not in the new plan (changed-number rows handled above;
        // numbers absent from `items` deleted here).
        for (num, old_ep) in &old {
            if !new_numbers.contains_key(num) {
                self.conn
                    .execute("DELETE FROM episodes WHERE id=?1", params![old_ep.id])?;
            }
        }
        self.set_plan_confirmed(book_id, true)?;
        Ok(outcome)
    }

    pub fn list_episodes(&self, book_id: &str) -> Result<Vec<EpisodeRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EP_COLS} FROM episodes WHERE book_id = ?1 ORDER BY episode_number"
        ))?;
        let rows = stmt.query_map(params![book_id], row_episode)?;
        rows.collect()
    }

    pub fn get_episode(&self, id: &str) -> Result<Option<EpisodeRow>> {
        self.conn
            .query_row(
                &format!("SELECT {EP_COLS} FROM episodes WHERE id = ?1"),
                params![id],
                row_episode,
            )
            .optional()
    }

    pub fn get_episode_by_number(&self, book_id: &str, number: i32) -> Result<Option<EpisodeRow>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {EP_COLS} FROM episodes WHERE book_id = ?1 AND episode_number = ?2"
                ),
                params![book_id, number],
                row_episode,
            )
            .optional()
    }

    pub fn set_episode_title(&self, id: &str, title: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE episodes SET title=?2 WHERE id=?1",
            params![id, title],
        )?;
        Ok(())
    }

    pub fn set_episode_recap(&self, id: &str, recap: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE episodes SET recap_text=?2 WHERE id=?1",
            params![id, recap],
        )?;
        Ok(())
    }

    pub fn set_episode_status(&self, id: &str, status: &str, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE episodes SET status=?2, error_message=?3 WHERE id=?1",
            params![id, status, error],
        )?;
        Ok(())
    }

    pub fn complete_render(
        &self,
        id: &str,
        audio_path: &str,
        duration_s: f64,
        render_hash: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE episodes SET status='ready', audio_path=?2, duration_seconds=?3, \
             render_hash=?4, error_message=NULL WHERE id=?1",
            params![id, audio_path, duration_s, render_hash],
        )?;
        Ok(())
    }

    pub fn set_position(&self, id: &str, seconds: f64, block: Option<i32>) -> Result<()> {
        self.conn.execute(
            "UPDATE episodes SET playback_position_sec=?2, playback_block=COALESCE(?3, playback_block) WHERE id=?1",
            params![id, seconds, block],
        )?;
        Ok(())
    }

    pub fn set_completed(&self, id: &str, completed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE episodes SET is_completed=?2 WHERE id=?1",
            params![id, completed as i64],
        )?;
        Ok(())
    }

    /// Startup recovery (§4.6/Done-when): anything left `generating` by a
    /// crash or quit mid-render goes back to `pending`. Returns rows reset.
    pub fn reset_generating_to_pending(&self) -> Result<usize> {
        let n = self.conn.execute(
            "UPDATE episodes SET status='pending', error_message=NULL WHERE status='generating'",
            [],
        )?;
        Ok(n)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

/// Stable render fingerprint (§4.6): any change to text/voices/ambience/
/// volume/recap makes prior audio stale.
pub fn render_hash(
    raw_text: &str,
    narrator: &str,
    host: Option<&str>,
    ambience: Option<&str>,
    ambience_volume: f64,
    recap: Option<&str>,
) -> String {
    let mut h = Sha256::new();
    for part in [
        raw_text,
        narrator,
        host.unwrap_or(""),
        ambience.unwrap_or(""),
        &format!("{ambience_volume:.3}"),
        recap.unwrap_or(""),
    ] {
        h.update(part.as_bytes());
        h.update(b"\0");
    }
    let digest = h.finalize();
    digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..32]
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(id: &str) -> BookRow {
        BookRow {
            id: id.into(),
            title: "T".into(),
            author: Some("A".into()),
            source_path: "src.epub".into(),
            cover_path: None,
            mood_preset: "neutral_warm".into(),
            narrator_voice: "af_bella".into(),
            host_voice: "am_adam".into(),
            ambience_volume: 0.12,
            file_hash: Some(format!("hash-{id}")),
            target_minutes: Some(9.0),
            plan_confirmed: false,
            recaps_enabled: true,
            created_at: 1_700_000_000,
        }
    }

    fn ep(n: i32, start: i32, end: i32) -> NewEpisode {
        NewEpisode {
            episode_number: n,
            title: format!("Ep {n}"),
            chapter_index: 0,
            start_block: start,
            end_block: end,
            raw_text: format!("raw {n}"),
            word_count: 100,
        }
    }

    #[test]
    fn insert_and_duplicate_by_hash() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(
            db.insert_book(&book("b1")).unwrap(),
            InsertBookOutcome::Inserted
        );
        let mut dupe = book("b2");
        dupe.file_hash = Some("hash-b1".into()); // same content hash as b1
        assert_eq!(
            db.insert_book(&dupe).unwrap(),
            InsertBookOutcome::Duplicate("b1".into())
        );
        assert_eq!(db.list_books().unwrap().len(), 1);
    }

    #[test]
    fn confirm_preserves_unchanged_and_reports_changed_audio() {
        let db = Db::open_in_memory().unwrap();
        db.insert_book(&book("b1")).unwrap();
        let out = db
            .confirm_plan("b1", &[ep(1, 0, 9), ep(2, 10, 19)])
            .unwrap();
        assert!(out.audio_to_delete.is_empty());
        assert!(db.get_book("b1").unwrap().unwrap().plan_confirmed);

        // Mark ep1 ready with audio + position, then re-confirm with ep1 range
        // changed and ep2 untouched.
        let eps = db.list_episodes("b1").unwrap();
        let ep1_id = eps[0].id.clone();
        db.complete_render(&ep1_id, "ep1.mp3", 540.0, "hash1")
            .unwrap();
        db.set_position(&ep1_id, 123.0, Some(4)).unwrap();

        let out2 = db
            .confirm_plan("b1", &[ep(1, 0, 7), ep(2, 10, 19)])
            .unwrap();
        assert_eq!(out2.audio_to_delete, vec!["ep1.mp3".to_string()]);
        let eps2 = db.list_episodes("b1").unwrap();
        // ep2 preserved (same id), ep1 fresh
        assert_eq!(eps2[1].id, eps[1].id);
        assert_ne!(eps2[0].id, ep1_id);
        assert_eq!(eps2[0].status, "pending");
        // position survives on the preserved episode path (set on ep2)
        db.set_position(&eps2[1].id, 42.0, Some(12)).unwrap();
        let re = db.get_episode(&eps2[1].id).unwrap().unwrap();
        assert_eq!(re.playback_position_sec, 42.0);
        assert_eq!(re.playback_block, Some(12));
    }

    #[test]
    fn reparse_replaces_plan_and_keeps_book_audio_settings() {
        let db = Db::open_in_memory().unwrap();
        db.insert_book(&book("b1")).unwrap();
        db.confirm_plan("b1", &[ep(1, 0, 9), ep(2, 10, 19)])
            .unwrap();
        let eps = db.list_episodes("b1").unwrap();
        db.complete_render(&eps[0].id, "old1.mp3", 540.0, "h")
            .unwrap();
        db.update_book_voices("b1", "af_kore", Some("am_liam"), Some(0.2), None)
            .unwrap();

        let audio = db.replace_plan_after_reparse("b1").unwrap();
        assert_eq!(audio, vec!["old1.mp3".to_string()]);
        assert!(db.list_episodes("b1").unwrap().is_empty());
        assert!(!db.get_book("b1").unwrap().unwrap().plan_confirmed);
        // voices/volume survive
        let b = db.get_book("b1").unwrap().unwrap();
        assert_eq!(b.narrator_voice, "af_kore");
        assert_eq!(b.host_voice, "am_liam");
        assert_eq!(b.ambience_volume, 0.2);

        db.refresh_book_metadata("b1", "New Title", Some("New Author"), "mystery_noir")
            .unwrap();
        let b = db.get_book("b1").unwrap().unwrap();
        assert_eq!(b.title, "New Title");
        assert_eq!(b.author.as_deref(), Some("New Author"));
        assert_eq!(b.mood_preset, "mystery_noir");
    }

    #[test]
    fn recovery_resets_generating() {
        let db = Db::open_in_memory().unwrap();
        db.insert_book(&book("b1")).unwrap();
        db.confirm_plan("b1", &[ep(1, 0, 9)]).unwrap();
        let id = db.list_episodes("b1").unwrap()[0].id.clone();
        db.set_episode_status(&id, "generating", None).unwrap();
        assert_eq!(db.reset_generating_to_pending().unwrap(), 1);
        assert_eq!(db.get_episode(&id).unwrap().unwrap().status, "pending");
        assert_eq!(db.reset_generating_to_pending().unwrap(), 0);
    }

    #[test]
    fn settings_round_trip_and_on_disk_survival() {
        let path = std::env::temp_dir().join(format!("bookcast-db-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            db.insert_book(&book("b1")).unwrap();
            db.set_setting("model_dir", "/somewhere").unwrap();
            db.confirm_plan("b1", &[ep(1, 0, 9)]).unwrap();
            let id = db.list_episodes("b1").unwrap()[0].id.clone();
            db.set_position(&id, 77.0, Some(3)).unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(
            db.get_setting("model_dir").unwrap().as_deref(),
            Some("/somewhere")
        );
        let ep = db.list_episodes("b1").unwrap()[0].clone();
        assert_eq!(ep.playback_position_sec, 77.0);
        assert_eq!(ep.playback_block, Some(3));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn v1_database_migrates_to_v2_with_recaps_on() {
        let path = std::env::temp_dir().join(format!(
            "bookcast-db-v1-migration-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.pragma_update(None, "user_version", "1").unwrap();
            conn.execute(
                "INSERT INTO books (id,title,source_path,created_at) VALUES (?1,?2,?3,?4)",
                params!["legacy", "Legacy", "old.pdf", 123_i64],
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        let b = db.get_book("legacy").unwrap().unwrap();
        assert!(b.recaps_enabled);
        assert_eq!(b.title, "Legacy");
        db.update_book_options("legacy", None, Some(false)).unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        assert!(!db.get_book("legacy").unwrap().unwrap().recaps_enabled);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn book_options_and_episode_text_helpers() {
        let db = Db::open_in_memory().unwrap();
        db.insert_book(&book("b1")).unwrap();
        db.confirm_plan("b1", &[ep(1, 0, 9)]).unwrap();
        let id = db.list_episodes("b1").unwrap()[0].id.clone();
        db.update_book_options("b1", Some("horror_dark"), Some(false))
            .unwrap();
        db.set_book_mood("b1", "adventure_pulse").unwrap();
        let b = db.get_book("b1").unwrap().unwrap();
        assert_eq!(b.mood_preset, "adventure_pulse");
        assert!(!b.recaps_enabled);
        db.set_episode_title(&id, "Short Title").unwrap();
        db.set_episode_recap(&id, Some("Last time, things happened."))
            .unwrap();
        let e = db.get_episode(&id).unwrap().unwrap();
        assert_eq!(e.title, "Short Title");
        assert_eq!(e.recap_text.as_deref(), Some("Last time, things happened."));
    }

    #[test]
    fn render_hash_changes_with_inputs() {
        let a = render_hash("text", "af_bella", Some("am_adam"), None, 0.12, None);
        let b = render_hash("text", "af_bella", Some("am_adam"), None, 0.12, None);
        let c = render_hash("text!", "af_bella", Some("am_adam"), None, 0.12, None);
        let d = render_hash("text", "af_kore", Some("am_adam"), None, 0.12, None);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
    }
}
