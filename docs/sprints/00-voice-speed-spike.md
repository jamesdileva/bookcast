# Sprint 0 — Voice & Speed Spike

**Goal (architecture §9):** prove local Kokoro TTS works on this Windows machine
fast enough to build on, before committing to it for Sprints 2–3.

**Done when:** audio renders faster than real time (ideally 3×+); **[HUMAN]** you
pick the voices. If it is too slow, stop and reconsider.

## Scope

**In**
- [x] Rust binary using the official `sherpa-onnx` crate, Kokoro-82M, CPU only.
- [x] Benchmark **int8 vs full precision** on the same text (wall time, audio
      duration, RTF = synth time ÷ audio duration, peak size on disk).
- [x] Render one sample per candidate voice — see Results:Lesson 3 for why the
      package changed from v1_1 to v1_0 (voice availability).
- [x] Run the architecture §4.4 FFmpeg mixing command once (voice + ambience
      bed at 12%, 3 s fades, MP3 + ID3 + cover) on a real generated `speech.wav`.
- [x] Record: machine specs, versions (crate/model/ffmpeg), numbers, failures,
      licence flags (espeak-ng) in this file + `worklog.md`.

**Out**
- [ ] Installer / Tauri bundling (that's Sprint 7; §9 lists it here, but it is
      meaningless until packaging exists — revisited at Sprint 3/7).
- [ ] Any production TTS code in `crates/` — spike lives in `spikes/`, throwaway
      by AGENTS.md convention. Sprint 2 creates the real crate with pinned deps.
- [ ] Ollama, sanitizer, chunking beyond the spike's own ≤250-char sentences.

## Decisions to record

- Which sherpa-onnx crate version compiles on Windows here, and which model
  package flavour it actually accepts (`espeak-ng-data` vs `lexicon`) — the
  upstream API changed in v2 (`data_dir` deprecated/ignored), so this must be
  verified, not assumed from older examples.
- int8 vs fp32: speed *and* any quality difference (quality itself is `[HUMAN]`).
- ONNX thread count used (architecture: ~half the cores, §9 Trap 9).

## Tasks

1. Pin `sherpa-onnx` + `hound` (WAV write) in `spikes/sprint0-tts/`; build a
   benchmark binary: args = model dir, threads, voice id, output wav; prints
   timing + RTF. Fixed benchmark text (~60 s of prose, public-domain style,
   self-written) so numbers are comparable across runs.
2. Download packages (never committed): `kokoro-int8-en-v0_19` (~98 MB) and
   `kokoro-en-v0_19` (~305 MB) from sherpa-onnx `tts-models` releases; record
   SHA-256 from the release before trusting them.
3. Run int8 and fp32 × {2 threads, half-cores threads}; table the results.
4. Render voice samples into `spikes/sprint0-tts/out/` (gitignored `.wav`).
5. FFmpeg §4.4 filter graph on one sample + a generated ambience loop +
   a generated cover image → tagged `.mp3`; verify tags with `ffprobe`.
6. Write results here + worklog. Leave `[HUMAN]` boxes unticked.

## [HUMAN] items (agent prepares, human decides)

- [x] **[HUMAN]** Listen to the voice samples; pick narrator + host voices.
      *(2026-12-22, human listened: narrator = **sid 2 `af_bella`** — "most
      expressive"; host = **sid 11 `am_adam`** — familiar, good narration voice.
      Human's switchable favorites for different books: **2, 5, 6, 11, 15, 16**
      (2 `af_bella`, 5 `af_kore`, 6 `af_nicole` read as whispering — potentially
      good for horror/mystery; 11 `am_adam`, 15 `am_liam`, 16 `am_michael` good
      male voices). Requirement recorded: per-book narrator/host **dropdown
      selector over all bundled English voices** (favorites pinned at top) —
      the §7 voice-selector pill + §6 settings dropdowns, implemented Sprint 3/5.
      Architecture §5/§6 defaults updated `af_heart` → `af_bella` accordingly.)*
- [x] **[HUMAN]** Listen to int8 vs fp32 (if both render); say if int8 quality loss is acceptable.
      *(Moot: fp32 chosen on speed alone — int8 is slower than real time here
      regardless of quality. Human accepted fp32 path by proceeding.)*
- [ ] **[HUMAN]** Listen to the mixed MP3 on earbuds: is ambience at 12% too loud/quiet?
      *(Still open — `out/ep_test.mp3`.)*

## Results (2026-12-22)

**Machine:** AMD Ryzen 5 5500 (6 cores / 12 threads), 16 GB RAM, Windows.
**Versions:** `sherpa-onnx` crate **2.0.4** (pinned `=2.0.4`), `hound` 3.5.x,
rustc 1.98.0, FFmpeg `N-124616-g3baab604db-20260524` (system install).
**Benchmark text:** fixed 266-word self-written prose, ≤250-char sentence
chunks, 350 ms silence between chunks. Model load (~1.6–2.5 s) excluded from RTF.

| Package | Precision | Threads | Synth s | Audio s | RTF | Speedup |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: |
| kokoro-multi-lang-v1_1 | fp32 | 12 | 21.9 | 71.6 | 0.307 | 3.26× |
| kokoro-multi-lang-v1_1 | fp32 | 6 | 25.5 | 71.6 | 0.356 | 2.81× |
| kokoro-multi-lang-v1_1 | fp32 | 4 | 28.6 | 71.6 | 0.399 | 2.50× |
| kokoro-multi-lang-v1_1 | fp32 | 3 | 36.7 | 71.6 | 0.512 | 1.95× |
| kokoro-multi-lang-v1_1 | fp32 | 2 | 46.1 | 71.6 | 0.645 | 1.55× |
| kokoro-multi-lang-v1_0 (sid 3) | fp32 | 6 | 25.5 | 74.6 | 0.342 | 2.93× |
| kokoro-int8-multi-lang-v1_1 | int8 | 6 | 91.2 / 93.8 | 71.4 | 1.28–1.31 | 0.76–0.78× |
| kokoro-int8-multi-lang-v1_1 | int8 | 2 | 105.8 | 71.4 | 1.481 | 0.68× |
| kokoro-int8-multi-lang-v1_1 | int8 | 12 | 94.9 | 71.4 | 1.329 | 0.75× |

On-disk (extracted): fp32 `model.onnx` 310.5 MB; int8 `model.int8.onnx`
108.9 MB; `voices.bin` 51.3 MB (v1_1) / 26.9 MB (v1_0). Peak sample amplitude
fp32 ≈ 0.40, int8 ≈ 0.30 (fp32 render is louder — `loudnorm` in §4.4 handles it).

### Lessons (each one changes a downstream sprint)

1. **int8 is 3.6× *slower* than fp32 here** (RTF 1.28 vs 0.356 @ 6 threads).
   Zen 2 has no fast int8 kernel path. Sprint 2 ships **fp32**; revisit int8
   only on newer CPUs. Cost: ~310 MB model in the bundle (Sprint 7 packaging).
   The architecture's "do not assume int8 is faster" was right.
2. **crate v2 API break:** `sherpa-onnx` 2.0.4 deprecates and *ignores*
   `data_dir` (espeak-ng-data). Older examples (incl. current upstream docs
   pages) still show it — they silently produce lexicon-less output. Use
   `lexicon` (pinned per-package, §Tasks 2 correction below).
3. **Lexicon-only drops unknown words.** `TokenizeFromLexiconStr: OOV word
   skipped` for `Marta`, `shopkeepers`, `doorways` — the words vanish from
   audio, they are not mispronounced. Sprint 2 **must** add a G2P fallback
   for OOV (e.g. `piper-phonemize`/espeak path via `phoneme_codepoints`, or
   pronunciation-list coverage) — this is a correctness issue, not polish.
   Note: it also affects the voice samples below ("Marta" may be missing);
   judge voices, not that word.
4. **v1_1 ≠ v1_0 voices.** v1_1 (103 speakers) has only 3 English voices, all
   female (0 `af_maple`, 1 `af_sol`, 2 `bf_vale`); the other 100 are Chinese.
   The architecture defaults (`af_heart`, `am_adam`, `bm_george`) exist only
   in **v1_0** (53+ speakers). Sprint 2 candidate = `kokoro-multi-lang-v1_0`
   fp32 + `lexicon-us-en.txt,lexicon-zh.txt` (+ gb lexicon for GB voices).
5. **Threads:** fp32 scales 2→12 threads (RTF 0.645→0.307) but 12 threads
   saturates the machine (Trap 9: UI/playback stutter). Production default
   ≈ 6 (half the logical cores), user-tunable. At 6 threads ≈ **1.9 min synth
   per 9-min episode** — JIT (keep 2 ahead) is comfortably feasible; whole-book
   overnight render of a 55k-word book ≈ 2.1 h wall-clock at RTF 0.34.
6. **FFmpeg §4.4 verified end-to-end:** generated pink-noise bed `.ogg` +
   solid cover `.jpg` + `af_heart` speech → `ep_test.mp3` (74.6 s, 128 kbps,
   stereo 44.1 kHz, ID3 title/album/track, attached-pic cover; `ffprobe`
   checked). `normalize=0` + `alimiter` kept as designed.

### Voice samples for the [HUMAN] pick

In `spikes/sprint0-tts/out/` (gitignored, local only) — v1_0 fp32, 6 threads:

- `samples-us/sid-00.wav … sid-19.wav` — US voices with the mapping from
  sherpa-onnx docs: 0 `af_alloy`, 1 `af_aoede`, 2 `af_bella`, **3 `af_heart`**,
  4 `af_jessica`, 5 `af_kore`, 6 `af_nicole`, 7 `af_nova`, 8 `af_river`,
  9 `af_sarah`, 10 `af_sky`, **11 `am_adam`**, 12 `am_echo`, 13 `am_eric`,
  14 `am_fenrir`, 15 `am_liam`, 16 `am_michael`, 17 `am_onyx`, 18 `am_puck`,
  19 `am_santa`.
- `samples-gb/sid-20.wav … sid-27.wav` — GB voices (gb lexicon): 20 `bf_alice`,
  21 `bf_emma`, 22 `bf_isabella`, 23 `bf_lily`, 24 `bm_daniel`, 25 `bm_fable`,
  **26 `bm_george`**, 27 `bm_lewis`.
- Full 74 s renders: `out/v10-fp32-t6-afheart.wav` (v1_0 `af_heart`),
  `out/fp32-t6-sid0.wav` (v1_1 sid 0), `out/ep_test.mp3` (mixed master).

Each sample reads the same ~14 s text (`SAMPLE_TEXT` in `../spikes/sprint0-tts/src/main.rs`).

### Corrections to the plan above

- Task 2 said download `kokoro-en-v0_19`/`-int8-en-v0_19`. Superseded by
  Lesson 4: those have 11 voices and no `af_heart`; v1_0/v1_1 multi-lang were
  used instead (SHA-256s in `spikes/sprint0-tts/README.md`, all verified).
- Installer checkbox (§9) moved out of Sprint 0 scope — see **Out** above.

### Done-when verdict

- Faster than real time? **Yes — fp32 only** (RTF 0.34 @ 6 threads ≈ 2.9×,
  near the "ideally 3×" bar; int8 fails it outright).
- **[HUMAN] voice pick:** pending (samples above). Sprint 0 is *not* fully
  done until the human listens — do not tick those boxes for them.
- **[HUMAN] earbuds check** on `ep_test.mp3`: pending.
