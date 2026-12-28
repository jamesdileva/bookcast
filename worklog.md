# Worklog — the *why*

> Append-only record of decisions, sprint outcomes, and open questions.
> `docs/architecture.md` says *what* we're building; this file says *why* we
> chose it, what we tried, and what we learned. Newest entries at the top.
> Agents: update this at the end of every sprint (see `AGENTS.md`).

## 2026-12-27 — Fix: PDF audit (The Hot Zone) — chapters, paragraphs, spaces, integrity check

**Goal:** audit the pure-Rust PDF parser against PyMuPDF on *The Hot Zone*,
after the Sprint 4 `[HUMAN]` import still showed spelling/heading problems.

**Fixes (each caught by the audit):**

- **Whitespace fragments were dropped** (`trim().is_empty()` filter on Tj/TJ);
  this PDF encodes word spaces as per-glyph space fragments, so words glued.
  Kept whitespace fragments in both extraction paths; stray space glyphs at
  other baselines are now ignored when attaching to a line.
- **False "Equation omitted." replacements:** `symbol_heavy` counted curly
  quotes/apostrophes/dashes as math symbols (33 dialogue/copyright blocks
  lost). It now ignores prose punctuation and requires `>=2` non-prose math
  chars and `>30%` non-space ratio. `* * *` / bullet scene breaks are
  `SceneBreak` blocks via `is_scene_break` (deduped).
- **Paragraph indent threshold:** first-line indents are 1em in this PDF;
  the old `>1.1em` test merged most paragraphs (262 blocks, 97k words /
  ~1400-word blocks). Lowered same-page and cross-page indent tests to
  `>0.75em`, yielding **1,372 blocks** (median paragraph 56 words).
- **Outline chapters / parts:** outline headings on text-less pages are kept
  (Cover, Title Page, Map); sparse outlines (parts only, `<0.12` entries/page)
  are augmented with top-of-page large-font chapter headings, including
  merged multi-line display titles (`SOMETHING` + `IN THE FOREST`); wording
  matches outline headings ignoring whitespace/case.
- **Slicer guard:** tiny leading paragraphs/merged part-title sections can no
  longer become isolated 5-word episodes; tiny forward-merged groups take the
  title of the largest section (`SOMETHING IN THE FOREST`, not `Part One`).
- **Trust/diagnostics:** PDF assembly now reconciles every cleaned line word
  into (sections + consumed headings + scene-break markers + equation
  replacements + hyphen merges); a mismatch emits
  `extraction check mismatch: ...`. CLI `parse ... --sections` prints each
  section's kind, word count, heading, first and last words for chapter/start
  verification.

**Hot Zone verification:** 46 sections (8 front, 36 body, 2 back; 31 chapter
headings in order + 4 parts + Main Characters), 1,372 blocks, 100,116 words.
PyMuPDF whole-document word count = 100,266; delta 150 = 85 section-heading
words + 33 omitted scene-break markers (`• • •` ×11) + 32 de-hyphenated
line-end joins; no missing-chunk mismatch. Empty text pages = 5 (cover,
title, map, two blanks). Real local files re-parsed with no extraction
warnings: Kahneman 15 sections / 2,376 blocks / 190,591 words; King 10 /
6,991 / 244,412; Knight 27 / 27,325 / 876,547.

**Verification:** `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets -- -D warnings`, `cargo test --workspace` (71 core + 10 tts),
src-tauri fmt/clippy/test, `pnpm typecheck` + `pnpm build` all pass. New
tests cover 1em paragraph breaks, scene breaks/dialogue, sparse-outline font
chapter headings, textless outline pages, stray space glyphs, and tiny
leading-block/part slicer guards.

**[HUMAN] open:** re-parse (or re-import) *The Hot Zone* in-app and check the
chapter/episode titles and an episode listen; older Sprint 4/5/6 checks still
open. Parser diagnostics are CLI-visible now; surfacing warnings in the app
preview needs an IPC/shared-type task.

**Next:** Sprint 7 — release prep (licences screen/THIRD_PARTY espeak-ng GPL
review, packaging, final checks). Rebuild debug/release exes with
`--features tauri/custom-protocol` after `pnpm build`.

## 2026-12-26 — Fix: standalone exe showed "localhost refused to connect"

**Report:** launching `src-tauri/target/release/bookcast-app.exe` opened a
webview stuck on `http://localhost:1420`.

**Cause:** the exe had been built with plain `cargo build`, which does not
enable Tauri's `custom-protocol` feature; without it the app loads
`build.devUrl` (the Vite dev server) instead of embedded `dist/` assets.

**Fix:** rebuild debug + release with
`--features tauri/custom-protocol` (verified the exe now embeds the built
`assets/index-*.js`; release launched and stayed alive). AGENTS.md verify
commands now record the correct build command so future "rebuild exes"
steps don't regress. `vite build` output must exist first (`pnpm build`).

---

## 2026-12-26 — Sprint 6 done (pending [HUMAN] recap/mood/title/cut quality): Ollama (optional)

**Goal:** architecture §9 Sprint 6 — mood, titles, recaps, cut-point assist.
Plan/results: [`docs/sprints/06-ollama.md`](docs/sprints/06-ollama.md).

**Decisions (with why)**

- **No new dependencies for Ollama:** tiny HTTP/1.1 client over
  `std::net::TcpStream`, localhost-only, with timeouts/body cap/chunked —
  keeps the binary dependency-free and satisfies the no-network-except-local
  rule by construction; mock TCP server makes every failure path unit-tested.
- **Mood = heuristic at import, Ollama refines in background:** covers already
  look right offline; background result only replaces the heuristic value if
  the user hasn't picked a mood meanwhile; manual mood selector always wins.
- **Titles generated once per episode (first render, `render_hash` None):**
  avoids re-calling the model on every stale re-render (voice/ambience change);
  stored in `episodes.title`, which also feeds filename/export/cover. Title
  changes do not enter `render_hash` (hash contract unchanged).
- **Recaps generated only when `recap_text` is NULL** from the previous
  episode's stored `raw_text` (Trap 13); host says `Title. Previously on
  {book}. {recap}` or just `Title.`. Turning recaps off (per-book or global)
  clears the stored recap so audio re-renders without it and the hash stays
  consistent; enabling regenerates when online.
- **Cut assist only chooses among pre-validated candidates** (`cut_options`:
  nearest valid left/right break + current, both episodes within 0.65–1.35×
  target); it can never invent a cut. `move_cut` fixed to allow rightward
  cuts (`< next.end_block`) and to set next `chapter_index` correctly.
- **Schema v2** (`books.recaps_enabled`, default 1) migrated behind
  `user_version`; update helpers + migration test from a real v1 file.

**Verification:** root fmt/clippy/test ✓ (65 core incl. 18 mock-server Ollama
tests, 10 tts, 1 cli) · src-tauri fmt/clippy/test ✓ (6) · `pnpm typecheck`/
`build` ✓. Real Ollama e2e (`ollama serve`, `qwen2.5:7b-instruct`, probe
removed afterwards): 21 models listed; mood valid preset; title
"Hospital Fever Spread"; recap valid 2-sentence summary; cut choice 0.
Server stopped after the check. Exes rebuilt (debug+release).

**[HUMAN] open:** with Ollama running, render a confirmed book → are recaps
accurate (no invented events) and natural in `am_adam`'s voice? Are
Ollama moods/titles an improvement, and do cut-assist moves look sensible?
(Older [HUMAN] checks still open underneath.)

**Next:** Sprint 7 — release prep: licence screen/THIRD_PARTY (espeak-ng GPL
review), packaging (model/ffmpeg bundling, no pdfium needed — pure Rust),
final checks.

---

## 2026-12-25 — Fix: re-import duplicate bug + re-parse for existing books

**Report:** previously imported Hot Zone still garbled (parsed text is
persisted in SQLite/library at import, so the parser fix needs a re-parse);
re-importing the same file errored `invalid args bookId for command
get_preview: missing required key bookId`.

**Root causes**

1. `ImportResult` used `#[serde(tag="kind", rename_all="camelCase")]` but
   the variant field `book_id` stayed snake_case → JS `result.bookId` was
   `undefined` → `selectBook(undefined)` → `get_preview` with no bookId.
   Fixed with `rename_all_fields = "camelCase"` (no API shape change).
2. Duplicate import only selected the old book — no way to refresh parsed
   text. Added `reparse_book(book_id)`: reads the stored `source.*` copy,
   re-parses with the current parser, replaces `parsed_book.json` + draft,
   deletes old episodes/audio and resets `plan_confirmed` (old block ranges
   are invalid), keeps voices/volume/settings; DB helpers
   `replace_plan_after_reparse` + `refresh_book_metadata` (tested).
   UI: import of an existing book opens a prompt (Re-parse / Open existing /
   Cancel); EpisodeList gains a Re-parse button.

**Decisions:** re-parse is explicit (not automatic on startup) because it
discards existing episodes; sources are already stored in the library copy,
so no re-pick needed; parser changes don't need a schema version because the
user triggers the refresh.

**Verification:** fmt/clippy/test root + src-tauri ✓ (new DB test);
pnpm typecheck/build ✓. Exe rebuilt for immediate Hot Zone re-parse.

---

## 2026-12-23 — Fix: Hot Zone PDF garbled spacing (per-glyph streams + CTM)

**Report:** Hot Zone PDF imported with garbled/spaced-out words in the app.

**Root causes (diagnosed from the PDF's raw content stream)**

1. **CTM ignored**: pages wrap text in `cm` scale/flip transforms with
   per-glyph `Td` advances. Positions/sizes only make sense in user space.
2. **False two-column detection**: counting fragments left/right of midline
   splits ordinary single-column text (which spans both halves) into
   interleaved half-lines. Replaced with a widest-empty-gutter test.
3. **Space glyphs trimmed**: per-glyph streams encode spaces as glyphs or
   as wider advances; trimming destroyed boundaries, width guesses invented
   others. Now fragments carry true glyph widths (CID `/W`+`/DW`,
   simple `/Widths`) and joining uses real advances.
4. `Part One` (spelled-out numeral) wasn't a chapter pattern, so front
   matter classified as body. Spelled numerals now count (shared classifier).

**Verification:** regression tests (CTM user-space mapping, per-glyph
joining, spelled chapters) ✓; all 4 local PDFs re-parsed — Hot Zone
100,143 words clean body text (was 46,964 with half the lines eaten as
"equations"), Thinking, Fast and Slow 186,099, Knight 862,112, Wolves
244,592 (matches PyMuPDF's count to within 13 words). fmt/clippy/test
(root + src-tauri) ✓.

---

## 2026-12-23 — Sprint 5 done (pending [HUMAN] phone check): export, covers, settings

**Goal:** architecture §9 Sprint 5 — whole-book generate/export, episode
covers, settings page, pronunciation list. Plan/results:
[`docs/sprints/05-export-covers-settings.md`](docs/sprints/05-export-covers-settings.md).

**Decisions (with why)**

- **Export copies, never moves**; only `ready` episodes with files on disk
  export, the rest are reported skipped by number. Naming is a pure core
  helper (`episode_filename`): zero-padded, illegal chars → spaces,
  100-char title cap, empty-title fallback — phone-sortable per Trap 14.
- **Covers are generated, not drawn with a font crate (yet):** a dependency-
  free PNG encoder (stored zlib blocks + hand CRC32/Adler32) renders mood
  gradients with blocky "EP n" numerals. Deterministic, CI-safe, no system
  font dependency. Title text on covers is deferred polish; MP3 tags carry
  titles. Queue auto-generates when a book lacks a cover image.
- **Settings defaults land at import** (narrator/host/volume validated
  against the voice table, falling back to Sprint 0 picks), so existing
  books are never silently re-voiced. Pronunciation pairs are one JSON
  setting parsed at queue time (invalid JSON → empty, never a render
  failure).

**Verification:** fmt/clippy/test root + src-tauri ✓ (49 Rust tests incl.
export naming, cover PNG structure/determinism, pronunciation parsing) ·
`pnpm typecheck`/`build` ✓. Evidence render with `--generate-cover`:
288.6 s MP3, RTF 0.32, attached png 600×600 cover verified via ffprobe
(local copy `out/sprint5-evidence-ep01.mp3`, gitignored).

**[HUMAN] open:** export a finished book in-app → phone: order/titles/
covers right in your player? Covers legible/sensible? (Sprint 3/4 items —
cut review, earbuds, PDF listenable — still open underneath; batch them in
one app session.)

**Next:** Sprint 6 — Ollama (mood/titles/recaps/cut-assist, all optional
with graceful offline fallback). Then Sprint 7 release (licences incl.
espeak-ng GPL review, installer with bundled model/ffmpeg/pdfium-less
resources).

---

## 2026-12-23 — Sprint 4 done (pending [HUMAN] PDF listenable check): PDF → CanonicalBook

**Goal:** architecture §9 Sprint 4 — PDF columns/headers/hyphenation/
bookmarks/scanned/equations. Plan/results: [`docs/sprints/04-pdf.md`](docs/sprints/04-pdf.md).

**Decisions (with why)**

- **Engine = `lopdf` 0.48 (pure Rust), not pdfium-render.** §2's recommendation
  needs native pdfium + bindgen/libclang at build time (fragile in CI,
  bundled DLL anyway). A position-aware extractor over lopdf content
  streams (Tm/Td/Tj/TJ interpretation) delivers the same §4.1 heuristics
  with zero native deps; the `CanonicalBook` interface is the swap point if
  the human PDF check fails on quality. Fonts: simple (WinAnsi +
  Differences) and Type0/CID via ToUnicode CMaps (codespace-aware).
- **Three real-book bugs found and fixed same-sprint** (details in sprint
  doc): ToUnicode bfrange *array* form (Kahneman cipher text), Tm-carried
  font scale (Knight line-per-paragraph), classifier back-matter state
  machine ("About the Author" front page flipped a textbook to all-back).
  The classifier fix is shared EPUB+PDF.
- CLI `parse`/`plan`/`render` and app import accept `.pdf` end-to-end
  (dialog filter updated); encrypted PDFs produce a clear unsupported
  error (Trap 10 — no DRM circumvention attempted).

**Verification:** root fmt/clippy/test ✓ (35+4 pdf-inclusive tests) ·
src-tauri fmt/clippy/test ✓ · `pnpm typecheck`/`build` ✓. Real local PDFs
(aggregate stats in sprint doc): 4/4 parse to sane books (novel 47k words
clean; Kahneman 100k words 15 sections post-CMap-fix; Knight 1375pp →
front13/body13/back1, 41k blocks post-scale-fix). No book text committed.

**[HUMAN] open:** import one novel PDF + the textbook in-app; preview sane?
Render ep 1 of each: columns in order, headers gone, equations omitted not
read aloud? (Sprint 3 items — cut review, earbuds, mid-render quit — still
open underneath.)

**Next:** Sprint 5 — whole-book export naming/folder, episode covers,
settings page (voices/pronunciation/ambience defaults), Generate Whole Book
polish. Human's PDF-heavy library now fully importable.

---

## 2026-12-23 — Fix: Kokoro model dir auto-detection (user report)

**Report:** Generate Whole Book failed with "No Kokoro model configured" and
Settings showed the field empty — human expected it built-in/auto-filled.

**Fix:** `resolve_model_dir` in the queue: DB setting (if it actually looks
like a model dir) → `BOOKCAST_MODEL_DIR` → auto-detection (bundled
`resources/models/…` next to the exe, then `<cwd>` + ancestors ×
`models/kokoro-multi-lang-v1_0` and `spikes/sprint0-tts/models/…` — covers
`tauri dev` from repo root or `src-tauri/`). Settings now displays the
resolved path with a source badge (auto-detected / env / not found) and
Browse… pickers for model dir and ambience; the render error lists every
searched path. Bundling the model into the installer remains Sprint 7.

**Verification:** src-tauri fmt/clippy `-D warnings` ✓, tests ✓ (4 new:
is_model_dir, setting precedence, spikes-layout ancestor detection,
error-message contents), `pnpm typecheck` ✓, `pnpm build` ✓.

---

## 2026-12-23 — Sprint 3 done (pending [HUMAN] in-app review): the LoreCast app

**Goal:** architecture §9 Sprint 3 — DB, bookshelf, import+preview editing,
queue, player/resume/speed/sleep. Plan/results: [`docs/sprints/03-app.md`](docs/sprints/03-app.md).
Shipped as 3a (`594aefa`, core DB + edit ops) + 3b/3c (this commit).

**Decisions (with why)**

- **DB in `bookcast-core`** (`rusqlite` bundled) per AGENTS rule 1's dedicated
  schema task: §5 schema v1 verbatim, defaults updated to human voice picks.
  `confirm_plan` preserves unchanged episodes' audio/status/position and
  reports replaced audio for unlinking — re-planning can't silently orphan
  files or lose listening position.
- **Queue = single FIFO worker** (`spawn_blocking`, one render at a time):
  JIT order is just enqueue order (playing ep, +1, +2, then whole-book).
  Engine loads once and is threaded through jobs (new
  `render_episode_with_engine`); `render_hash` makes re-plays skip
  up-to-date audio. Startup resets `generating → pending` (unit-tested +
  wired in `setup`).
- **Tauri layout is the standard one** (`src-tauri/` excluded from root
  workspace, checked via `--manifest-path` in AGENTS/CI). Asset protocol
  (feature on) scoped to the app-data dir serves episode MP3s to the
  `<audio>` element; no custom streaming protocol needed.
- **Preview drafts persist** (`plan_draft.json` in the book's library dir),
  so the deferred Sprint 1 cut review survives restarts; editing after
  confirm re-runs the confirm diff (changed ranges lose audio by design).
- **Frontend**: React 19 + TS strict + Tailwind v4 + Vite 6, pnpm via
  corepack (`packageManager` pinned). `beforeDev/BuildCommand` use
  `corepack pnpm …` so a fresh clone with only Node works (bare `pnpm`
  isn't on PATH until enabled). pnpm 12 needs build-script approval:
  `allowBuilds: esbuild` in `pnpm-workspace.yaml`.
- **v1 simplifications, recorded honestly**: move-cut = ±1/±10 block
  steppers (no drag yet); covers are CSS gradients (Sprint 5); ambience is
  one user-supplied loop from Settings; playback-block-from-seconds is a
  word-proportional approximation (position-seconds are authoritative).

**Verification:** root fmt/clippy/test ✓ (38 tests) · src-tauri
fmt/clippy/test ✓ · `pnpm typecheck` ✓ · `pnpm build` ✓ ·
`pnpm tauri build --debug --no-bundle` ✓ (`bookcast-app.exe` produced).
CI: rust job gained src-tauri gate steps; new frontend job
(pnpm frozen install → typecheck → build).

**[HUMAN] open (in-app, via `corepack pnpm tauri dev`):**
- Sprint 1's deferred cut review: import 2 books, check preview (incl. the
  9-front-section memoir), try move-cut/merge/split/rename/exclude.
- Play a rendered episode end-to-end: JIT keeps ahead? resume after quit?
  speed/sleep feel right? Ambience/earbuds verdict from Sprint 2 still open.
- Mid-render quit → reopen: episode back to pending/queued (done-when).

**Next:** Sprint 4 — PDF (`pdfium-render`): columns, headers/footers,
hyphenation, bookmarks. Then Sprint 5 (export/covers/settings/pronunciation).

---

## 2026-12-22 — Sprint 2 done (pending [HUMAN] earbuds listen): one command → tagged MP3

**Goal:** architecture §9 Sprint 2 — sanitizer, chunker, synthesis, mixer,
tags, cover. Plan/results: [`docs/sprints/02-narration-and-mixing.md`](docs/sprints/02-narration-and-mixing.md).

**Decisions (with why)**

- **OOV/phonemizer = path B: `sherpa-onnx =1.13.8` + `data_dir`.** Sprint 0
  showed 2.x lexicon-only mode *deletes* unknown words. Probe evidence:
  1.13.8 + shipped `espeak-ng-data` speaks them ("Marta" 0.64 s; "Zebulon"
  0.79 s) and actually *requires* `data_dir` to load. `piper-phonemize` path
  not needed. **Licence flag raised now, reviewed Sprint 7:** espeak-ng is
  GPL-3.0 and is now inside the sherpa prebuilt lib + data files we ship.
  Sprint 0's RTF numbers were on 2.0.4; 1.13.8 render measured RTF 0.30 —
  same ballpark, no speed regression from the pin.
- **Single English lexicon by voice locale** (gb voices → gb lexicon, else
  us; + zh). Passing us+gb makes sherpa log thousands of duplicate-word
  warnings for zero benefit (espeak covers OOV anyway).
- **Crate layout:** sanitizer/chunker are pure code in `bookcast-core`
  (AGENTS rule 2 names the sanitizer a pure library); native engine + FFmpeg
  execution isolated in new `crates/bookcast-tts`; binary moved to new
  `crates/bookcast-cli` (`bookcast parse|plan|render|voices`). Core gained
  `sanitize` module; its `[[bin]]` and dev-deps removed.
- **Dual voice in Sprint 2 = host title header only** (`am_adam` speaks
  "Episode title.", then `af_bella` narrates; `--host`/`--no-host`/
  `--narrator` flags, `bookcast voices` lists all 28). Recaps stay Sprint 6.
- **Cover:** `--cover <img>` passthrough to attached_pic now; generated
  covers/naming polish remain Sprint 5. Ambience files are user-supplied
  paths (bundling + licences Sprint 5/7).

**Verification:** `cargo fmt --check` ✓ · `clippy --workspace --all-targets
-- -D warnings` ✓ · `cargo test --workspace` ✓ (30 tests). **Evidence render:**
episode 1 of a local novel (872 words, short preset) → 288.6 s MP3, synth
87.8 s (RTF 0.30), 31 chunks; `ffprobe` verified tags/track/cover/bitrate.
MP3 copied to `out/sprint2-evidence-ep01.mp3` (gitignored, local only).

**[HUMAN] open:**
- Listen to `out/sprint2-evidence-ep01.mp3` on earbuds: pleasant? Ambience
  12% right? Host header wanted? Names intelligible?
- Sprint 1 cut review remains deferred to the Sprint 3 preview UI (human
  decision, recorded in the Sprint 1 doc).

**Next:** Sprint 3 — the app: Tauri shell + SQLite + bookshelf + episode
preview/editing (where the deferred cut review happens) + queue + player.
Big sprint; will be scoped in parts (DB/schema task first, per AGENTS rule 1).

---

## 2026-12-22 — Sprint 1 done (pending [HUMAN] cut review): EPUB → CanonicalBook + slicer CLI

**Goal:** architecture §9 Sprint 1 — EPUB → `CanonicalBook`, chapter detection,
slicer, plan as a table. Plan/results: [`docs/sprints/01-epub-and-slicer.md`](docs/sprints/01-epub-and-slicer.md).

**Decisions (with why)**

- **Avoided the `epub` crate** (GPL-3.0, §2): used `zip` + `quick-xml` for
  container/OPF/NCX and `scraper` for spine XHTML (both sanctioned in §2).
  Added and pinned (workspace `Cargo.lock`): `serde`, `serde_json`, `sha2`,
  `zip 9`, `quick-xml 0.43`, `scraper 0.29`, `ego-tree 0.11` (scraper's tree
  type). All permissive; still tracked for Sprint 7 `THIRD_PARTY.md`.
- **HTML-mode `epub:type` trap (caught by fixture test):** html5ever keeps
  `epub:type` as a literal attribute name — footnotes/noterefs initially
  leaked into blocks. `epub_type()` now matches literal + prefix + ns forms.
  Footnote asides and noteref markers are dropped; tables/images skipped+counted.
- **`kind` heuristics:** body starts at first `Chapter/Part/Book N` heading
  (roman numerals count), else first non-front-matter heading; back matter
  from first Index/Bibliography/References/Glossary heading. Front/back
  excluded by default. On one local war memoir this puts 9 sections in
  `front` (preface/intros before Chapter 1) — conservative, flagged [HUMAN].
- **Slicer:** DP over `k−1/k/k+1` with §4.2 costs/penalties, transitions
  windowed to [0.30T, 1.75T] (fast on big chapters); greedy fallback when the
  window admits nothing. By-chapter mode uses the *absolute* >6200w split
  rule (test caught the 1.35·T rule wrongly keeping a 7000w chapter whole).
  Oversized single paragraphs → episode flagged `relaxed`, never split here
  (Sprint 2 sanitizer owns sentence splitting, §4.2 step 5).
- **`book_id` = content-derived** (SHA-256 uuid-shaped): same file → same id,
  doubles as Sprint 3 `file_hash` source. No `uuid` dependency needed.

**Verification:** `cargo fmt --all -- --check` ✓ · `cargo clippy --workspace
--all-targets -- -D warnings` ✓ · `cargo test --workspace` ✓ (17 tests: parser
fixture w/ footnotes/tables/scene-breaks/TOC anchors, 10 slicer invariants —
partition, tiny-merge-only crossing, no tiny tail, scene-break/linking-word
cuts, by-chapter, front/back exclusion, oversized flag — CLI parse→plan smoke).
Real local EPUBs (aggregate stats in sprint doc): 4 books parse cleanly;
partition check on one novel: 1,361 body blocks covered exactly once,
69 episodes, 970–1869 words each, 0 relaxed. No book text committed (fixtures
are generated in-code; real books stay gitignored).

**[HUMAN] open:**
- Eyeball the plan table for 2 real books (`cargo run --release -p bookcast-core -- plan <file.epub>`):
  titles, cuts, lengths sane? Front/back exclusion right (incl. the 9-front memoir)?
- Sprint 0 earbuds check on `ep_test.mp3` still open.

**Next:** Sprint 2 — sanitizer (incl. the OOV fallback problem from Sprint 0),
chunker, Kokoro synthesis in a production crate (fp32 v1_0, `af_bella`/`am_adam`
defaults), mixer → tagged MP3, one-command CLI. PDF note: human's library is
mostly PDF; Sprint 4 remains the PDF sprint by design — EPUB path proves the
whole pipeline first.

---

## 2026-12-22 — Sprint 0 [HUMAN] voice picks + Sprint 1 started

**Human listened to all 28 sample voices.** Picks:

- **Narrator (default): sid 2 `af_bella`** — "most expressive".
- **Host (default): sid 11 `am_adam`** — familiar, good narration voice.
- **Favorites for per-book switching: sids 2, 5, 6, 11, 15, 16.** Notes from
  listening: 2/5/6 (`af_bella`/`af_kore`/`af_nicole`) read as *whispering* —
  flagged as potentially a feature for horror/mystery books (mood→voice
  suggestion is a possible Sprint 5/6 idea, not committed scope); 15
  (`am_liam`) and 16 (`am_michael`) are good male voices. Overall verdict:
  "all the voices were good".

**Decisions**

- Architecture §5/§6 defaults updated: narrator `af_heart` → `af_bella`.
  (Schema default change lands for real in the Sprint 3 DB task; the doc
  change is the record.) Human's earlier `[HUMAN]` earbuds check on
  `ep_test.mp3` still open — not ticked.
- **Dropdown selector is a hard requirement**, not a nicety: per-book
  narrator *and* host dropdowns over all bundled English voices, favorites
  pinned first. §6/§7 already sketch this; Sprint 3 (player/bookshelf) and
  Sprint 5 (settings page) must implement it. Voices are data (sid+name),
  never hard-coded single choice.
- **Sprint 1 (EPUB + slicer) proceeds now**, in parallel with the still-open
  earbuds check. Human noted most of their library is PDF — acknowledged:
  PDF is Sprint 4 by design (hardest parser); EPUB/Sprint 3 gives a usable
  app first, and the `CanonicalBook`/block model transfers directly.

---

## 2026-12-22 — Sprint 0 done (pending [HUMAN] listens): fp32 yes, int8 no

**Goal:** Kokoro via `sherpa-onnx` on Windows; time int8 vs fp32; render voice
samples; run the §4.4 FFmpeg mix once. Full numbers:
[`docs/sprints/00-voice-speed-spike.md`](docs/sprints/00-voice-speed-spike.md),
repro steps in [`spikes/sprint0-tts/README.md`](spikes/sprint0-tts/README.md).

**Decisions (with why)**

- **Ship fp32, not int8.** On the Ryzen 5 5500 int8 measured RTF 1.28 (slower
  than real time) vs fp32 RTF 0.34 @ 6 threads (~2.9×). Zen 2 lacks a fast int8
  path; the architecture warned not to assume int8 wins — it didn't. Cost
  accepted: 310 MB fp32 model in the bundle (Sprint 7). Revisit int8 on newer CPUs.
- **Model package = `kokoro-multi-lang-v1_0` fp32** (not v1_1, not en-v0_19):
  v1_1 has only 3 English voices (all female, 100 Chinese); v0_19 lacks
  `af_heart`. v1_0 has the full English set the architecture defaults assume.
- **crate pinned `sherpa-onnx =2.0.4`:** its v2 API *ignores* `data_dir`
  (deprecated) — current upstream examples still show `data_dir` and would
  silently break. We use `lexicon`. Lesson recorded in the sprint doc.
- **OOV dropping is a Sprint 2 blocker, found here:** lexicon mode silently
  deletes unknown words (`Marta`, `shopkeepers`…). Sprint 2 must add a G2P
  fallback (`phoneme_codepoints`/piper-phonemize) — flagged for espeak-ng GPL
  review at that point, not now.
- **Threads default ≈ 6** (half logical cores): RTF 0.34, leaves headroom for
  UI/playback (Trap 9). 12 threads hits 3.26× but saturates the machine.
- **Spike is throwaway** in `spikes/sprint0-tts/` (standalone workspace, own
  lockfile); Sprint 2 creates the production TTS crate. FFmpeg §4.4 graph
  verified end-to-end (`ep_test.mp3`: tags, cover, 128 kbps all `ffprobe`-checked).

**Verification:** spike `cargo fmt --check` ✓, `clippy --release -- -D warnings` ✓,
`cargo test --release` ✓ (1 chunking test); root workspace gates ✓ (see commit).
Benchmark repeats were consistent (int8 t6: 91.2 s / 93.8 s on same text).

**[HUMAN] open (agent must not tick):**
- Listen to `spikes/sprint0-tts/out/samples-us|gb/` (28 voices, sid→name map in
  the sprint doc); pick narrator + host. Architecture defaults to audition
  first: `af_heart` (sid 3) narrator, `am_adam` (sid 11) host, `bm_george` (sid 26).
- Listen to `out/ep_test.mp3` on earbuds: ambience at 12% too loud/quiet?
- int8-vs-fp32 quality listen is now moot for speed reasons unless the human
  wants it anyway (`out/int8-t6-sid0.wav` exists).

**Next:** Sprint 1 — EPUB → `CanonicalBook` + slicer CLI (pure Rust, no model
needed; can proceed in parallel with the human's voice listening).

---

## 2026-12-22 — Project bootstrapped, Sprint 0 (voice spike) started

**Decisions**

- **Repo:** public GitHub repo `jamesdileva/bookcast` (created via `gh repo create`).
  Repo name "BookCast" vs product name "LoreCast" (architecture v2) — both kept:
  repo/files say BookCast, product/title says LoreCast. Flagged as a possible
  future rename, not worth blocking Sprint 0 on.
- **Docs:** v2 files became canonical `docs/architecture.md` + `docs/pitfalls-and-guide.md`;
  v1 files moved to `docs/archive/` with superseded banners (history preserved,
  nobody implements from v1 by accident).
- **License:** MIT for our own code. A public repo with no license means "all
  rights reserved", so this was needed on day one. GPL components (espeak-ng)
  are tracked separately (`THIRD_PARTY.md`, Sprint 7) — MIT here does not
  relicense them.
- **Book files:** the three local PDFs (including copyrighted novels/textbooks)
  are gitignored and used only for local testing. Committing them would be both
  a licence violation and (394 MB) over GitHub's file-size limits. Fixtures in
  repo must be public-domain/self-made.
- **Best-practice scaffold added alongside the existing docs:** `AGENTS.md`
  (agent rules + sprint workflow), this `worklog.md`, `.gitignore`,
  `.gitattributes`, `.editorconfig`, `LICENSE`, `README.md`, `.github/`
  templates + CI workflow. What was *not* in the original docs and why:
  CI catches `cargo test/clippy` regressions on every push; issue/PR templates
  keep future contributions shaped; `Cargo.lock` committed because this is a
  binary app (reproducible deps); conventional commits make sprint history
  readable. Deliberately deferred: branch protection / required PRs (solo
  project — direct-to-`main` per sprint until a second contributor), ADRs
  folder (add when the first hard-to-reverse decision lands).

**Sprint 0 scope** — see [`docs/sprints/00-voice-speed-spike.md`](docs/sprints/00-voice-speed-spike.md).
Kokoro via `sherpa-onnx` on Windows; time `int8` vs full precision; render voice
samples for the `[HUMAN]` pick; run the FFmpeg mixing command once.
**Status:** in progress. `[HUMAN]` voice selection pending — agent must not tick it.

**Next:** finish Sprint 0 benchmark → Sprint 1 (EPUB → `CanonicalBook` + slicer CLI).

---

## Template for future entries

```markdown
## YYYY-MM-DD — Sprint N: <name>

**Goal:** …
**Decisions:** … (with why)
**Verification:** commands run + results (numbers, pass/fail)
**[HUMAN] open:** …
**Next:** …
```
