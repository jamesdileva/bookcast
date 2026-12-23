# Sprint 0 — Voice & Speed Spike

**Goal (architecture §9):** prove local Kokoro TTS works on this Windows machine
fast enough to build on, before committing to it for Sprints 2–3.

**Done when:** audio renders faster than real time (ideally 3×+); **[HUMAN]** you
pick the voices. If it is too slow, stop and reconsider.

## Scope

**In**
- [ ] Rust binary using the official `sherpa-onnx` crate, Kokoro-82M, CPU only.
- [ ] Benchmark **int8 vs full precision** on the same text (wall time, audio
      duration, RTF = synth time ÷ audio duration, peak size on disk).
- [ ] Render one sample per candidate voice (`af_heart`-class narrator +
      `am_adam`-class host are the architecture defaults if present in the
      package; otherwise the package's closest equivalents — note the mapping).
- [ ] Run the architecture §4.4 FFmpeg mixing command once (voice + ambience
      bed at 12%, 3 s fades, MP3 + ID3 + cover) on a real generated `speech.wav`.
- [ ] Record: machine specs, versions (crate/model/ffmpeg), numbers, failures,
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

- [ ] **[HUMAN]** Listen to the voice samples; pick narrator + host voices.
- [ ] **[HUMAN]** Listen to int8 vs fp32 (if both render); say if int8 quality loss is acceptable.
- [ ] **[HUMAN]** Listen to the mixed MP3 on earbuds: is ambience at 12% too loud/quiet?

## Results

*(filled in during the sprint — numbers, machine, versions, failures)*
