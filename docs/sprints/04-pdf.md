# Sprint 4 — PDF

**Goal (architecture §9):** columns, headers, hyphenation, bookmarks,
scanned-page and equation handling → `CanonicalBook` (same schema as EPUB).
**Done when:** fixtures pass; **[HUMAN]** one novel and one textbook PDF are
listenable (in-app preview + rendered episode, like the Sprint 1 review).

## Engine decision (deviation from §2, recorded)

§2 recommends `pdfium-render`, but that crate needs a native `pdfium.dll` +
bindgen/libclang at build time — heavy and fragile in CI (and the DLL must be
bundled anyway). Sprint 4 implements a **position-aware extractor on `lopdf`**
(pure Rust): content-stream interpretation (BT/ET, Tm/Td, Tj/TJ), simple-font
encodings (WinAnsi + Differences) and Type0/CID fonts via ToUnicode CMaps,
2-column detection per Trap 1. Same `CanonicalBook` output, same heuristics;
if the [HUMAN] listenable check fails on quality, swap the extractor behind
the identical interface (pdfium) in a later dedicated task.

New dependency: `lopdf =0.48` (MIT/Apache-2.0), pinned via `Cargo.lock`.

## Scope

**In**
- [x] Extraction: pages in tree order; text fragments with (x, y, size);
      MediaBox page size. Encrypted PDFs → clear error (no DRM removal, Trap 10).
- [x] Trap 1 columns: per page, detect left/right columns
      (`x < 0.48·W` / `x > 0.52·W`, both substantial) → read left column
      top-to-bottom, then right. Lines grouped by y within a column.
- [x] §4.1 cleanup: header/footer stripping (top-2/bottom-2 lines, digit-
      normalized, repeated on >60% of pages in same position); line unwrapping
      into paragraphs (vertical gap / indent heuristics); de-hyphenation
      (drop hyphen only if the joined word occurs elsewhere in the book);
      noise filtering (equation/code lines by symbol ratio → "Equation
      omitted." Trap 2; >70%-numeric pages skipped).
- [x] Scanned detection (Trap 3): <50 chars/page avg → warning, empty-ish book.
- [x] Chapters (§4.1 trust order): PDF outline/bookmarks (dest → page) →
      `Chapter N` lines / large-font heading lines → single section + warning.
      `kind` classification reuses the EPUB classifier (front/back rules).
- [x] Wiring: CLI `parse`/`plan` accept `.pdf`; app import accepts `.pdf`
      (dialog filter + backend); `source_format = pdf`.

**Out**
- [ ] OCR for scanned PDFs (warning only, per Trap 3).
- [ ] Figure/table structure, reading-order perfection on complex layouts
      (multi-column academic with floats is best-effort v1).
- [ ] pdfium swap (only if [HUMAN] check fails).

## [HUMAN] items

- [ ] **[HUMAN]** Import one novel PDF + one textbook PDF in-app: preview
      (chapters, cuts) sane? Render ep 1: listenable (columns in order,
      headers gone, no equation garbage)?

## Results (2026-12-23)

**Fixtures:** 4 tests (in-code lopdf-generated 3-page doc: running-header
strip via digit-normalized zone repeats, right-column-first stream order
corrected, hyphenation against book vocabulary, outline→sections with
Index→back; scanned-PDF warning; CMap array-form regression; helper units).

**Real local PDFs** (aggregate stats only; rerun `parse` via CLI):

| Book (local) | Sections (F/B/Bk) | Words | Notes |
| :--- | :--- | ---: | :--- |
| novel (King) | 9 (1/8/0) | 151,551 | clean |
| novel (Preston) | 13 (1/10/2) | 46,964 | clean |
| textbook (Kahneman) | 15 (1/14/0) | 100,212 | fixed by CMap array-form parsing (below) |
| textbook (Knight, 1375 pp.) | 27 (13/13/1) | 769,917 | see lessons; prefatory material = front |

**Lessons (each caught by a real book, fixed same-sprint)**

1. **ToUnicode bfrange array form** (`<lo> <hi> [<d1>…]`): subset CID fonts
   (Kahneman) use it exclusively; skipping it decoded glyph IDs as cipher
   text and every line flagged "symbol-heavy". Token-based CMap parser now
   handles bfchar + both bfrange forms, codespace-derived code length.
2. **Tm-carried font scale**: the Knight textbook sets size via
   `7.25 0 0 7.25 x y Tm` with Tf size 1 — effective size must be
   Tf×Tm-scale, and Td/T* offsets scale accordingly, or every line breaks
   (117k blocks → 41k after fix).
3. **Classifier back-matter trap**: an "About the Author" *front-matter*
   page flipped the whole textbook to `back` under the old rule. New
   state machine: back-start only after body start with no later chapter
   heading (shared EPUB/PDF; EPUB fixture still passes).

**Done-when status:** fixtures pass ✓; real-book parses sane on 4/4 PDFs ✓;
**[HUMAN] listenable check pending** (in-app import + render ep 1 of a novel
and the textbook). Known v1 limits: figures/sidebars/flowables are
best-effort (text order may interleave on complex textbook pages); no OCR.
