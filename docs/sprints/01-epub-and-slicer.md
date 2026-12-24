# Sprint 1 — EPUB & Slicer (command line)

**Goal (architecture §9):** EPUB → `CanonicalBook`; chapter detection; slicer;
plan printed as a table. Pure Rust library + CLI, testable without the UI (§8 rule 2).

**Done when:** tests show no lost or repeated blocks, no cross-chapter parts
beyond tiny merges, and no tiny tail; **[HUMAN]** cuts on 2 real books read well.
Parallel track (§9): parser and slicer developed against a fixture JSON.

## Scope

**In**
- [x] `CanonicalBook` shared types (dedicated task per AGENTS rule 1 — this
      sprint *is* that task): sections (`front|body|back`), blocks
      (`paragraph|subheading|scene_break`) with book-unique stable ids, serde JSON.
- [x] EPUB parser: container.xml → OPF (title/author/spine/manifest) → spine
      XHTML in order. TOC (EPUB3 nav preferred, NCX fallback) → section starts
      at (file, anchor). No-TOC fallback: `Chapter N`/heading patterns.
  - Footnote/endnote asides + noteref markers dropped (Trap 11); tables and
    images skipped (counted as warnings); nav/toc documents contribute no blocks.
  - `kind` classification: before first body chapter → `front`; from an
    Index/Bibliography heading onward → `back`. (Copyright/contents land in
    `front`/`back` and are excluded by default; preview re-include is Sprint 3.)
- [x] Slicer per §4.2: presets Short 800w / Standard 1400w / Long 2800w words,
      custom minutes (`T = minutes × 155`), ByChapter (split only >40 min);
      tiny-chapter (`<0.35T`) merge only; DP cut-point choice over
      `k-1/k/k+1` with §4.2 costs and penalties; parts targeted 0.65–1.35T,
      otherwise relaxed + flagged; titles `Chapter… (Part i of k)`.
- [x] CLI: `parse` (EPUB → CanonicalBook JSON + summary), `plan` (EPUB or
      CanonicalBook JSON → episode table), `plan --json` for machine output.
- [x] Tests: parser fixture (self-built minimal EPUB in code, no binary
      fixture needed), slicer invariants on synthetic books (partition,
      tiny-merge-only crossing, no tiny tail, whole short chapters),
      CLI smoke test. Local real-book runs for evidence (aggregate stats only).

**Out**
- [ ] PDF (§ Sprint 4), TTS/sanitizer (§ Sprint 2), UI/DB (§ Sprint 3).
- [ ] Sentence-level splitting of giant paragraphs (§4.2 step 5's exception is
      sanitizer territory; slicer flags oversized episodes as relaxed instead).
- [ ] Cover extraction, mood detection (Sprint 5/6; `detected_mood` defaults).
- [ ] Ollama cut-point assist (§4.2 optional, Sprint 6).

## Dependencies to add (pinned, `Cargo.lock` committed)

`zip` (EPUB container — architecture §2 "zip + XML", *not* the GPL `epub`
crate), `quick-xml` (container/OPF/NCX — well-formed XML), `scraper`
(spine XHTML — architecture §2 sanctioned; tolerant of sloppy HTML),
`serde`/`serde_json`, `sha2` (stable `book_id`/`file_hash` from content).
All permissive licences; tracked for `THIRD_PARTY.md` (Sprint 7).

## [HUMAN] items

- [ ] **[HUMAN]** Read the plan table for 2 real books (local EPUBs): do the
      cuts land at sensible places? Is the front/back exclusion right?
      *(2026-12-22 DEFERRED by human decision to the Sprint 3 episode-preview
      UI — CLI table eyeballing is poor UX; the preview (architecture §4.2.1)
      is exactly the designed safety net (Trap 12). Do not tick until the
      human reviews cuts in-app. The 9-`front`-section memoir classification
      is first on that review list.)*

## Notes / risks

- Real EPUBs are messy: TOCs can be useless (Trap 12) — the Sprint 3 preview
  is the safety net; Sprint 1 just needs sane defaults + honest warnings.
- DP cost must stay fast on textbook-scale chapters (thousands of blocks):
  transitions windowed by part length.

## Results (2026-12-22)

**Tests:** 17 passing (3 model/parser unit groups incl. in-code EPUB fixture,
10 slicer invariants, 1 CLI parse→plan smoke, 3 href/pattern units).
`cargo fmt --check` ✓ · `clippy --all-targets -- -D warnings` ✓ · `cargo test` ✓.

**Local real-book evidence** (human's EPUBs, aggregate stats only — no book
text in repo; rerun anytime with `cargo run --release -p bookcast-core -- plan <file.epub>`):

| Book (local) | Sections (F/B/Bk) | Words | Plan @1400w | Notes |
| :--- | :--- | ---: | :--- | :--- |
| dystopian novel | 15 (1/14/0) | 103,075 | 69 eps, 0 relaxed | clean parse, no warnings |
| sci-fi novel | 72 (3/65/4) | 156,141 | 110 eps | 12 tables skipped; TOC-cover warning (benign) |
| war memoir | 51 (7/42/2) | 164,034 | — | clean |
| war memoir II | 28 (9/17/2) | 127,483 | — | 9 `front` sections — conservative pre-chapter classification, for [HUMAN] review |

Partition verified on the dystopian novel: all 1,361 body blocks covered
exactly once (contiguous, unique), episode lengths 970–1869 words
(target band 910–1890), 0 relaxed.

**Lessons**

- `sherpa`-style API surprise, EPUB edition: html5ever in HTML mode keeps
  `epub:type` as a *literal* attribute local-name (no namespace/prefix).
  Fixture test caught footnotes/noterefs leaking; `epub_type()` now matches
  all forms. (A typo-level bug that would have read footnote bodies aloud.)
- Chapter-boundary rule needs the absolute form in by-chapter mode: split
  iff chapter > 6200 words, *not* the 1.35·T keep-whole rule (caught by test).
- Oversized single paragraphs are flagged `relaxed`, not split — sentence
  splitting belongs to the Sprint 2 sanitizer (§4.2 step 5 exception).

### Done-when verdict

- No lost/repeated blocks ✓ (tests + real-book partition check).
- No cross-chapter parts beyond tiny merges ✓ (test).
- No tiny tail ✓ (tests: min episode ≥ 0.65·T on feasible inputs).
- **[HUMAN] cuts on 2 real books read well:** pending — run the CLI plan
  command above on two local EPUBs and eyeball the table (titles/words/min).
  Also sanity-check the 9-`front`-section memoir classification.
