# BookCast — LoreCast

> **LoreCast** is an offline-first Windows desktop app that turns `.epub` / `.pdf`
> books into podcast-style audio episodes (~9 minutes by default) — locally
> synthesized voice, subtle genre-matched ambience, optional "Previously on…"
> recaps, one-click MP3 export for your phone. No cloud, no API keys, no limits.

*(Repo: `bookcast` · Product: `LoreCast` — see [`worklog.md`](worklog.md) for why both names exist.)*

## Status

🚧 **Sprint 4 done** (PDF import via position-aware `lopdf` extractor —
pending human listenable check). Sprint 3: Tauri app (bookshelf, editable
preview, JIT queue, player). Run with `corepack pnpm tauri dev` (Kokoro
model dir auto-detects in dev checkouts; see Settings). Not yet packaged
as an installer (Sprint 7).

## How it works (planned)

1. **Import** EPUB/PDF → normalized `CanonicalBook` JSON (chapters, paragraphs, blocks)
2. **Episode preview** — slicer plans ~5–18 min episodes at natural breaks; you confirm/edit cuts
3. **Generate** — Kokoro-82M TTS locally via `sherpa-onnx`, mixed with ambience by FFmpeg,
   encoded once to a cached, tagged `.mp3` (JIT: keeps 2 episodes ahead of playback)
4. **Listen / export** — in-app player, or copy MP3s to your phone. Optional local
   Ollama adds genre/mood detection, punchy titles, and recaps (degrades gracefully offline)

## Tech stack

| Layer | Choice |
| :--- | :--- |
| Desktop shell | Tauri v2 (Windows `.exe`) |
| Frontend | React + TypeScript + Tailwind CSS |
| Database | SQLite (`rusqlite` / `sqlx`) |
| EPUB / PDF parsing | `zip`+XML/`rbook` (not GPL `epub` crate) / `pdfium-render` |
| TTS | Kokoro-82M via `sherpa-onnx` (Rust) |
| Audio | bundled `ffmpeg.exe` (mix + 128 kbps MP3 + ID3) |
| Optional LLM | Ollama REST, `localhost:11434` only |

Full rationale: [`docs/architecture.md`](docs/architecture.md).

## Roadmap

| Sprint | Goal |
| :--- | :--- |
| 0 | Voice & speed spike (Kokoro benchmark, voice picks, FFmpeg check) |
| 1 | EPUB → `CanonicalBook` + episode slicer (CLI) |
| 2 | Narration & mixing (sanitizer → TTS → MP3, CLI) |
| 3 | App v1 — database, bookshelf, preview, queue, player |
| 4 | PDF support (columns, headers, hyphenation) |
| 5 | Export, covers & settings |
| 6 | Ollama enhancements (optional) |
| 7 | Release — licences screen, installer |

## Development

Prerequisites: Rust (stable, pinned via `rust-toolchain.toml` once the workspace
lands), Node (Sprint 3+), FFmpeg (Sprint 0 spike check).

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

**Rules of the road:** [`AGENTS.md`](AGENTS.md) (agent/contributor rules + sprint
workflow) · [`worklog.md`](worklog.md) (decision history — the *why*) ·
[`docs/pitfalls-and-guide.md`](docs/pitfalls-and-guide.md) (known traps).

⚠️ **Never commit books, models, or audio.** Real `.pdf`/`.epub` files are
local-only test material (gitignored). Repo fixtures must be public-domain or
self-made.

## License

MIT for BookCast's own code — see [`LICENSE`](LICENSE). Third-party components
(Kokoro, sherpa-onnx, espeak-ng/GPL, FFmpeg, ambience) keep their own licences
(tracked in `THIRD_PARTY.md` / the Sprint 7 licences screen).
