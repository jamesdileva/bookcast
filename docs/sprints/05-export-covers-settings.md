# Sprint 5 — Export, Covers & Settings

**Goal (architecture §9):** generate whole book, export season, episode
covers, settings page, pronunciation list.
**Done when:** **[HUMAN]** files play in order on your phone.

## Scope

**In**
- [x] **Export season**: `export_book` command — copies every `ready` episode
      MP3 to a chosen folder as `001 - Title.mp3 …` (Trap 14: zero-padded,
      `\/:*?"<>|` stripped, overlong titles truncated; track tags already in
      files). Pure filename helper in core (`export::episode_filename`),
      unit-tested. UI: Export button + folder picker + result summary.
- [x] **Episode covers**: generated per-episode cover art attached to the MP3
      (`attached_pic`). Pure-Rust PNG generator in `bookcast-tts::cover`
      (no new deps): 600×600 mood-gradient (§4.5 moods) + accent bar +
      blocky episode-number glyphs. Queue generates when the book has no
      cover; CLI via `--generate-cover`. Real book-cover extraction and
      richer art remain later polish.
- [x] **Settings completion**: default narrator/host voices + default
      ambience volume (applied at import; Settings UI selects), existing
      model/ffmpeg/threads/minutes/ambience fields retained.
- [x] **Pronunciation list**: `pronunciation_pairs` setting (JSON in DB,
      `find = say` lines in UI) → applied by the queue's sanitizer
      (core support landed Sprint 2; UI was the missing piece).

**Out**
- [ ] Installer/bundling (Sprint 7) — export works from the dev app now.
- [ ] Bundled ambience loops (licence-safe assets decision; user-supplied
      loop file from Sprint 3 remains, presets later).
- [ ] Ollama (Sprint 6): mood auto-detect/titles/recaps.

## [HUMAN] items

- [ ] **[HUMAN]** Export a finished book; copy to phone; files play in order
      with titles/covers in your player app.
- [ ] **[HUMAN]** Eyeball generated episode covers in the player/file view:
      legible enough? Mood colors sensible?

## Results (2026-12-23)

- **Export**: `export_book` command + `core::export::episode_filename`
  (Trap 14 naming, unit-tested incl. illegal chars/truncation/fallbacks);
  UI button with folder picker + exported/skipped summary. Copies only
  `ready` episodes whose files exist; never moves/deletes originals.
- **Covers**: pure-Rust PNG generator (`bookcast-tts::cover`, zero new
  deps): mood gradient + accent bar/rings + blocky "EP n" numerals,
  deterministic. Queue auto-generates when a book has no cover; CLI via
  `--generate-cover`. Evidence render: 288.6 s MP3, RTF 0.32, attached
  `png 600×600` cover verified by ffprobe; file at
  `out/sprint5-evidence-ep01.mp3` (gitignored).
- **Settings**: default narrator/host voices + default ambience volume
  applied at import (validated against the voice table); pronunciation
  pairs (`pronunciation_pairs` JSON setting, `find = say` editor lines)
  flow Settings → DB → queue sanitizer on every render.
- **Gates**: root + src-tauri fmt/clippy/test ✓ (49 Rust tests) ·
  `pnpm typecheck`/`build` ✓ · evidence render ✓.

**Done-when:** **[HUMAN] phone check pending** — export a rendered book
from the app, copy to phone, confirm order/titles/covers in your player.
Known v1 limits: covers show numerals/mood art but not rendered title text
(font-crate decision deferred); no bundled ambience loops yet.
