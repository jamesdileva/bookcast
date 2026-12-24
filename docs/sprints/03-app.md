# Sprint 3 — App (first usable version)

**Goal (architecture §9):** database, bookshelf, import with episode preview
and editing, queue, player, resume, speed, sleep timer.
**Done when:** closing mid-render and reopening recovers cleanly; position
survives restart. (Installer is Sprint 7 — `cargo build` + `tauri dev` are
the Sprint 3 verification builds.)

Scoped in parts per AGENTS rule 1 (schema is its own dedicated task = 3a):

## 3a — DB + preview-edit operations (bookcast-core, dedicated schema task)

- [x] SQLite schema per §5 (`rusqlite` bundled): books / episodes / settings,
      `user_version` migration stub. Defaults updated to human picks
      (narrator `af_bella`, host `am_adam`).
- [x] DB API: book insert/dedupe-by-hash, episode confirm (preserve unchanged
      ready episodes, report replaced audio for deletion), status/position
      updates, settings, `reset_generating_to_pending` recovery.
- [x] Preview-edit ops in core slicer: move cut, merge, split, rename,
      exclude (+`excluded` flag on plan items); word counts/relaxed recomputed.
- [x] Tests: DB round-trip incl. reopen-survival + recovery reset; edit-op invariants.

## 3b — Tauri backend (`src-tauri/`)

- [x] Commands: `list_books`, `import_book` (parse→draft plan→preview DTO with
      first/last sentence per episode), `get_preview`, `edit_*` (move/merge/
      split/rename/exclude), `confirm_plan`, `list_episodes`, `delete_book`,
      `get_settings`/`set_setting`, `save_position`, `enqueue_episode`,
      `enqueue_book` (Generate Whole Book).
- [x] Generation queue: single worker (`spawn_blocking`), priority =
      playing episode, next two (JIT), then whole-book remainder; one render
      at a time; `render_hash` staleness (text/voices/ambience/volume);
      startup recovery resets `generating → pending`.
- [x] App data layout per §3 (`%APPDATA%/…/lorecast.db`, `library/<id>/…` copied
      source + `parsed_book.json` + `plan_draft.json` + episode MP3s);
      asset protocol scoped to the library dir for the player.
- [x] Engine config: `BOOKCAST_MODEL_DIR` env or `model_dir` setting; missing
      model = clear error on render only (import/preview/player still work).

## 3c — Frontend (React + TS + Tailwind, Vite)

- [x] 3-pane studio (§7): bookshelf sidebar (import button, progress rings),
      episode list + preview editor (rename, exclude, merge, split, move-cut
      via ◂/▸\| numeric steppers for v1), bottom player bar (play/pause,
      ±15s/+30s, seek, speed 0.75–2.5×, sleep timer, resume).
- [x] Voice dropdowns (per-book narrator/host, favorites first — Sprint 0
      requirement; full list from `voices` command data in settings/toolbar).
- [x] Position saves (throttled timeupdate + pause/unload); sleep timer.

## Out (later sprints)

PDF (4) · covers/export//font settings/prounciation UI (5) · Ollama (6) ·
installer/licences (7) · drag-to-move-cut (v1 uses steppers; preview-UI
polish if time) · episode cover generation (5).

## New dependencies (scope-confirmed by "proceed with sprint 3")

Rust: `rusqlite` (bundled SQLite), Tauri v2 + `tauri-plugin-dialog`.
Frontend: react, vite, typescript, tailwindcss v4, `@tauri-apps/api`,
`@tauri-apps/plugin-dialog`, `@tauri-apps/cli` (dev). pnpm via corepack.

## [HUMAN] items

- [ ] **[HUMAN]** Sprint 1 cut review, now in-app: import 2 real books, check
      preview cuts/titles/front-back exclusion, try move-cut/merge/split.
- [ ] **[HUMAN]** Play an episode end-to-end (rendered): JIT keeps ahead,
      resume after quit, speed/sleep feel right.
- [ ] **[HUMAN]** Mid-render quit test (the §9 done-when, in the real app).

## Results (2026-12-23)

- **3a shipped** (`594aefa`): rusqlite schema v1 + confirm-preservation +
  recovery reset + preview-edit ops, all unit-tested (DB round-trip incl.
  reopen-survival, recovery, move-cut/merge/split/rename/exclude).
- **3b backend**: 19 Tauri commands; single-worker FIFO queue with JIT
  (ep + next 2), whole-book enqueue, `render_hash` staleness skip, engine
  loaded once and reused; startup reset of `generating` rows; library layout
  per §3 under `%APPDATA%/com.bookcast.lorecast/`; asset protocol scoped to
  the app-data dir for playback.
- **3c frontend**: React 19 + TS strict + Tailwind v4; bookshelf with
  progress, preview editor (rename/split/merge/move-cut steppers/exclude,
  first+last sentence per §4.2.1), episode list with per-book voice
  dropdowns (favorites first) + ambience slider, persistent player
  (seek, ±15/+30, speed 0.75–2.5×, sleep timer, throttled position saves,
  resume-on-load, auto-advance + auto-complete), settings panel.
- **Gates:** root fmt/clippy/test ✓ (38 tests) · src-tauri fmt/clippy/test ✓ ·
  `pnpm typecheck` ✓ · `pnpm build` ✓ · `pnpm tauri build --debug --no-bundle`
  ✓ (produces `bookcast-app.exe` with embedded frontend). CI extended with
  src-tauri steps + frontend job.

**Done-when status:** recovery + position-survival are unit-proven
(`reset_generating_to_pending`, on-disk reopen test) and wired at startup;
the in-real-app versions (mid-render quit, resume after quit) are the
`[HUMAN]` items above — run the app with `corepack pnpm tauri dev`, set
Settings → Kokoro model directory (or `BOOKCAST_MODEL_DIR`), import a book.

**Known v1 limits (Sprint 5/6 territory):** preview move-cut is stepper
buttons (±1/±10 blocks), not drag; no episode/cover art generation yet
(CSS gradient placeholders); ambience is a single user-supplied loop file;
settings page is functional-minimal. Installer remains Sprint 7.
