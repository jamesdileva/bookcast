# Worklog — the *why*

> Append-only record of decisions, sprint outcomes, and open questions.
> `docs/architecture.md` says *what* we're building; this file says *why* we
> chose it, what we tried, and what we learned. Newest entries at the top.
> Agents: update this at the end of every sprint (see `AGENTS.md`).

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
