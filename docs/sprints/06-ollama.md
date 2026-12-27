# Sprint 6 — Ollama (optional)

**Goal (architecture §9):** mood, titles, recaps, cut-point assist.
**Done when:** with Ollama off or returning bad JSON, nothing breaks;
**[HUMAN]** recaps are accurate.

## Scope

**In**
- [x] **Ollama client** (`bookcast-core::ollama`, **no new dependencies**):
      minimal HTTP/1.1 over `std::net::TcpStream`, restricted to
      `http://localhost` / `127.0.0.1` / `[::1]` (§8 rule 6). Timeouts,
      body cap, Content-Length/chunked decoding. `list_models` (`/api/tags`,
      500 ms check), `generate` (`/api/generate`, `stream:false`).
- [x] **Mood detection** (§4.5): heuristic keyword scan on title + first
      1,200 words applied at import; background Ollama refinement (first
      1,200 words + TOC) returns JSON `{"mood": ...}`; validated against the
      6 mood presets. Fallback: heuristic / `neutral_warm`.
- [x] **Punchy episode titles**: when an episode renders and Ollama is
      online, generate a 4–6 word title from its text; validated (length,
      words) and saved before the header is synthesized; fallback keeps the
      slicer title. Never blocks/render-fails when offline or bad JSON.
- [x] **"Previously on…" recap** (Trap 13): built **only from the previous
      episode's stored text**, 2 sentences / ≤45 words, host reads
      "Title." then recap before the narrator; skip cleanly when offline,
      invalid, episode 1, or switched off. Stored in `episodes.recap_text`
      (already in `render_hash`).
- [x] **Cut-point assist** (§4.2): slicer exposes up to 3 nearby valid
      paragraph breaks per cut (with before/after snippets); Ollama only
      *picks a number* among them — never invents positions. Preview button
      runs the assist and reports changes; failure = no changes.
- [x] **Per-book recaps switch** (Trap 13): schema **v2** migration adds
      `books.recaps_enabled INTEGER NOT NULL DEFAULT 1`; toggle in book
      header. This is the dedicated schema task for Sprint 6.
- [x] **Settings/UI**: Ollama auto-detect toggle, URL, model dropdown (from
      `/api/tags`) + connection badge, global auto-recaps toggle; mood
      selector per book; episode list shows recap text.
- [x] **Also fixed** in `move_cut`: moving a cut *right* into the next
      episode's span was rejected (`>= next.start_block`), so the preview's
      `+` buttons failed; now bounded by both episodes staying non-empty and
      cut position staying in-chapter.

**Out**
- [ ] Embeddings / semantic search, streaming responses, model downloads.
- [ ] Installer/licence screen (Sprint 7).

## [HUMAN] items

- [ ] **[HUMAN]** Recaps are accurate (no invented events) and sound natural
      in the host voice.
- [ ] **[HUMAN]** Mood/title quality is a net improvement vs. fallbacks;
      cut assist moves are sensible.

## Results (2026-12-26)

- **Client** (`bookcast-core::ollama`, zero new deps): plain HTTP/1.1 over
  `TcpStream`, localhost-only (`validate_base_url`), connect/read timeouts,
  4 MB body cap, Content-Length + chunked decoding. 18 unit tests with a
  local mock server cover URL rejection, tags, POST body, bad JSON, error
  status, offline server, invalid cut answers, and all text cleaners.
- **Mood**: `mood_heuristic` keyword density (title/author/opening 1,200
  words) applied at import/re-parse so covers match immediately; background
  `detect_mood` call replaces it only if the user has not overridden the
  mood; UI emits `book://updated`. Mood selector per book in the header
  (cover art follows DB mood).
- **Titles**: generated before hashing on first render (`render_hash` is
  None) from the episode text; validated (2-10 words, <=80 chars, no
  quotes/markdown) or the slicer title stays. Stored in `episodes.title`.
- **Recaps**: only the previous episode's stored `raw_text`; 2 sentences /
  <=45 words, leading "Previously on" stripped (host says the header),
  stored in `episodes.recap_text` (already in `render_hash`); generated
  when missing, skipped on episode 1 / recaps off / Ollama off. Host intro
  = `Title. Previously on {book}. {recap}` (`render::host_intro`, tested),
  or just `Title.` without a recap. Recaps off clears the stored recap so
  audio re-renders without it; re-enabling regenerates.
- **Cut assist**: `slicer::cut_options` offers nearest valid nearby breaks
  each side + current (max 3) that keep both episodes in the 0.65-1.35x
  band; `ollama::choose_cut` only picks an index (invalid -> None). Preview
  button `Assist cuts (Ollama)` reports reviewed/changed counts and note;
  offline/disabled returns the unchanged preview with the reason.
- **Schema v2**: `books.recaps_enabled INTEGER NOT NULL DEFAULT 1`, migrated
  behind `user_version` (v1->v2 test with legacy row; update helpers
  tested). Per-book Recaps checkbox in the header; episode rows show recap
  text.
- **Settings/UI**: enable toggle, server URL (+ Test button + connected/
  offline badge), model dropdown (Auto = first installed model, populated
  from `/api/tags`), global auto-recaps toggle. `ollama_url` validated on
  save (localhost only). Missing model auto-picks the first installed one.
- **move_cut fix**: rightward moves allowed (`new_end_block < next.end_block`
  instead of `< next.start_block`); next episode `chapter_index` corrected;
  tests for right shift, chapter-crossing rejection, and `cut_options`.

**Verification**: root fmt/clippy/test (65 core incl. 18 ollama + db v2,
10 tts, 1 cli) and src-tauri fmt/clippy/test (6 tests) green;
`pnpm typecheck` + `build` green. Real Ollama e2e (local `ollama serve`,
`qwen2.5:7b-instruct`): tags 21 models; detect_mood -> valid preset; title
-> `Hospital Fever Spread`; recap -> valid 2-sentence summary; choose_cut
-> `Some(0)`. Offline/bad-JSON paths covered by mock-server tests; no probe
code kept.

**Done-when:** offline/bad-JSON graceful paths pass (tests + e2e);
**[HUMAN] recaps accurate & natural / mood-title-cut quality still open**
(needs ears in the app with real episodes).
