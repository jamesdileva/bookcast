# Sprint 2 — Narration & Mixing (command line)

**Goal (architecture §9):** sanitizer, chunker, synthesis, mixer, tags, cover.
**Done when:** one command makes a tagged MP3; **[HUMAN]** a full episode is
pleasant on earbuds.

## Scope

**In**
- [x] **Sanitizer** (§4.3, in `bookcast-core::sanitize`, pure): Roman numerals
      after Chapter/Part/Book/Act only; abbreviation expansion (Dr./Prof./Fig./
      Eq./e.g./i.e./vs. + Mr./Mrs./Ms.) *before* sentence splitting; bracketed
      citation stripping (`[12]`, `(Smith et al., 2020)`, ON by default per §6);
      per-book pronunciation pairs (`find → say as`, case-insensitive).
- [x] **Chunker** (§4.3): sentences → ≤250-char chunks, long sentences split at
      commas/spaces; paragraph boundaries preserved (350 ms sentence silence /
      750 ms paragraph silence applied at synthesis concat).
- [x] **TTS crate** `crates/bookcast-tts`: Kokoro via `sherpa-onnx`, fp32
      `kokoro-multi-lang-v1_0` (Sprint 0 decision), voice map for all 28 EN
      voices, defaults narrator `af_bella` (sid 2) / host `am_adam` (sid 11),
      host speaks the episode-title header (recaps are Sprint 6).
- [x] **OOV decision** (Sprint 0 blocker): lexicon-only mode *deletes* unknown
      words. Time-boxed experiment order: (B) `sherpa-onnx` 1.13.8 + `data_dir`
      espeak phonemizer (v1_0 package ships `espeak-ng-data`); (A) `piper-phonemize`
      + `phoneme_codepoints` on sherpa 2.x; (C) lexicon union (us+gb) + pronunciation
      list + OOV report as documented fallback. Both A/B embed espeak-ng (GPL-3.0) —
      flagged for Sprint 7 review per §9, recorded in worklog.
- [x] **Mixer** (§4.4 exactly): loudnorm voice, ambience bed at volume (default
      0.12, EQ scoop, 3 s fades, `amix normalize=0`, limiter), no-ambience path
      skips `amix`, 128 kbps MP3 + ID3v2.3 + track tag, args as argv (no shell),
      `.part.mp3` → rename on success. Optional cover image attached_pic
      (real generated covers are Sprint 5; `--cover` for now, generated test cover OK).
- [x] **CLI** (new `crates/bookcast-cli`, existing parse/plan move there):
      `bookcast render <epub> --episode N … -o ep01.mp3` — parse→plan→sanitize→
      synthesize→mix in one command. Model dir via `--model-dir`/env (never committed).

**Out**
- [ ] UI/queue/DB/JIT scheduling (Sprint 3), PDF (Sprint 4), covers/settings/
      pronunciation UI (Sprint 5), Ollama recaps/titles (Sprint 6).
- [ ] Installer/bundling of model+ffmpeg (Sprint 7). Sprint 2 uses local
      model dir + system `ffmpeg` on PATH (both documented, neither committed).
- [ ] Whole-book rendering (single episode per command is the Sprint 2 unit;
      queueing is Sprint 3/5).

## Layout decisions

- Pure text work (sanitizer/chunker) in `bookcast-core` per AGENTS rule 2
  ("parser, sanitizer, slicer are pure Rust libraries"); native engine +
  ffmpeg execution isolated in `crates/bookcast-tts`; binary in
  `crates/bookcast-cli`. Core stays free of sherpa/ffmpeg native deps.

## [HUMAN] items

- [ ] **[HUMAN]** Listen to the evidence-rendered full episode on earbuds:
      pleasant? Ambience level right? Names pronounced acceptably (OOV)?
- [ ] **[HUMAN]** Confirm host-header intro (title spoken by `am_adam`) is wanted.

## Evidence plan

Render episode 1 of a local real EPUB (short preset to bound wall time,
fp32 @ 6 threads ≈ RTF 0.34 → ~2 min synth), `ffprobe` the MP3 (duration,
tags, bitrate, cover), keep the MP3 local-only (gitignored), report stats.

## Results (2026-12-22)

**OOV experiment (path B adopted):** `sherpa-onnx =1.13.8` + `data_dir`
(committed `espeak-ng-data`) + us/gb lexicon → OOV words are *spoken* via
espeak phonemizer instead of deleted (probe: "Marta" 0.64 s ≈ "Maria" 0.66 s;
"Zebulon" 0.79 s). 1.13.8 *requires* `data_dir` (config validation fails
without it). Lexicon handles known words; espeak covers the rest.
`piper-phonemize` path (A) not needed. **Licence flag:** espeak-ng (GPL-3.0)
now inside the sherpa prebuilt + shipped data — Sprint 7 review must cover
this (already queued in §9).

**Evidence render:** episode 1 of a local novel EPUB, short preset (872
words), narrator `af_bella` + host `am_adam` header, ambience bed @0.12,
generated cover → **288.6 s MP3, synth 87.8 s (RTF 0.30), 31 chunks**;
`ffprobe`: 128 kbps, ID3 title/album/track `1/121`, attached-pic cover ✓.
MP3 kept local-only (gitignored), not committed. Render command:

```powershell
cargo run --release -p bookcast-cli -- render <book.epub> --episode 1 --preset short `
  --model-dir <kokoro-multi-lang-v1_0 dir> --threads 6 `
  --ambience bed.ogg --cover cover.jpg -o ep01.mp3
```

**Other findings**

- Passing *both* us+gb lexicons makes sherpa log a duplicate-word warning
  per shared word — fixed to one English lexicon by voice locale (+ zh).
- OOV report on the evidence book: 29 words, mostly compounds/concatenations
  in that particular EPUB ("lift-shaft", "withthe") — spoken via espeak,
  intelligible approximations; per-book pronunciation pairs (--pronounce)
  exist for fixes. UI for those pairs is Sprint 5.
- Sanitizer lesson: citation stripping stranded " ." — now punctuation is
  pulled back to its word; sentence splitter never splits after known
  abbreviations/initials (pipeline also expands them first).

**Tests:** 30 passing (`fmt` ✓, `clippy -D warnings` ✓, `cargo test` ✓):
sanitizer (roman/abbrev/citations/pronunciation), chunker (≤250, word
preservation), mixer argv (ambience/no-ambience/zero-volume), voice table,
CLI parse→plan smoke (moved crate). Heavy render path is covered by the
manual evidence render above (model+ffmpeg are local-only by design).

### Done-when verdict

- One command makes a tagged MP3 ✓ (`bookcast render … --episode N`).
- **[HUMAN] full episode pleasant on earbuds:** pending — evidence MP3 copied
  to `out/sprint2-evidence-ep01.mp3` in the repo folder (gitignored, local
  only) for the human to play. Re-render anytime with the command above.
- **[HUMAN] host header wanted?** pending same listen (title spoken by
  `am_adam` before `af_bella` starts; `--no-host` disables).
