# Sprint 0 spike — Kokoro via sherpa-onnx (throwaway)

Answers architecture §9 Sprint 0: *does Kokoro run fast enough on this Windows
machine, int8 vs fp32, and what do the voices sound like?*
Full results: [`docs/sprints/00-voice-speed-spike.md`](../../docs/sprints/00-voice-speed-spike.md).
This code is **not shipped** — Sprint 2 builds the real TTS crate.

## Headline result (Ryzen 5 5500, 16 GB)

| Model | Threads | Synth | Audio | RTF | Speedup |
| :--- | ---: | ---: | ---: | ---: | ---: |
| v1_1 fp32 | 12 | 21.9 s | 71.6 s | 0.307 | **3.26×** |
| v1_1 fp32 | 6 | 25.5 s | 71.6 s | 0.356 | 2.81× |
| v1_0 fp32 (sid 3 `af_heart`) | 6 | 25.5 s | 74.6 s | 0.342 | 2.93× |
| v1_1 fp32 | 2 | 46.1 s | 71.6 s | 0.645 | 1.55× |
| v1_1 **int8** | 6 | ~91 s | 71.4 s | **1.28** | 0.78× |

**int8 is 3.6× slower than fp32 on this CPU** (Zen 2, no fast int8 kernel path).
The architecture's warning ("do not assume int8 is faster") was correct.

## Reproduce

Models are downloaded, never committed (SHA-256 verified against the
`sherpa-onnx` `tts-models` release page):

| Package | Bytes | SHA-256 |
| :--- | ---: | :--- |
| `kokoro-multi-lang-v1_1.tar.bz2` | 364,855,331 | `b78e1ac42b852e839cceaafbe88f66806bf5860992d1d7b9a3f2ad1198427aed` |
| `kokoro-int8-multi-lang-v1_1.tar.bz2` | 147,052,523 | `259c9c8bc906d6078e4e0570421885dabb68b539c2f970fcbb890a58eeaf3e9c` |
| `kokoro-multi-lang-v1_0.tar.bz2` | 349,886,476 | `60703707bc05ccd48d60e1eb723f38b07d6e474795a0b6a588d7220400e0f7a4` |

```powershell
cd spikes\sprint0-tts
cargo build --release
# benchmark (fixed 266-word self-written text; prints key=value RESULT line)
.\target\release\sprint0-tts.exe --model-dir models\kokoro-multi-lang-v1_0 `
  --model-file model.onnx --lexicon lexicon-us-en.txt,lexicon-zh.txt `
  --sid 3 --threads 6 --out out\bench.wav
# voice samples (English sids 0-27 of v1_0; see sprint doc for the name map)
.\target\release\sprint0-tts.exe --model-dir models\kokoro-multi-lang-v1_0 `
  --model-file model.onnx --lexicon lexicon-us-en.txt,lexicon-zh.txt `
  --threads 6 --samples-dir out\samples-us --sids 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19
```

Notes discovered the hard way:

- `sherpa-onnx` **2.0.4**: `data_dir` (espeak-ng-data) is deprecated and ignored;
  use `lexicon`. Older examples using `data_dir` will silently misbehave.
- Lexicon-only mode **drops out-of-vocabulary words entirely** (`Marta`,
  `shopkeepers`, `doorways` observed). Sprint 2 needs a G2P fallback.
- Linker warning `LNK4098: defaultlib 'LIBCMT' conflicts` from
  `sherpa-onnx-sys` on Windows — benign, upstream-known.
