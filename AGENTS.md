# AGENTS.md — working rules for AI agents & contributors

> Read this first. Then [`docs/architecture.md`](docs/architecture.md) (canonical design —
> if docs disagree, it wins), [`docs/pitfalls-and-guide.md`](docs/pitfalls-and-guide.md), and
> [`worklog.md`](worklog.md) (the *why*: decisions, sprint history, open questions).

## Product in one line

**BookCast** (repo) / **LoreCast** (product) — offline-first Windows desktop app
(Rust + Tauri v2) turning `.epub`/`.pdf` books into ~9-minute podcast episodes with
local Kokoro TTS, subtle ambience, and one-click MP3 export. Zero cloud, zero API limits.

## Sprint workflow (every sprint, no exceptions)

1. **Plan** — write/update `docs/sprints/NN-<slug>.md`: goal, scope in/out, tasks,
   "Done when" criteria copied from `docs/architecture.md` §9. Mark human-only
   items `[HUMAN]` — agents must not tick them.
2. **Scope** — confirm scope with the human before implementing anything large,
   anything that adds a dependency, or anything touching shared types/SQL.
3. **Implement** — smallest change that meets the sprint criteria.
4. **Verify** — `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`,
   plus frontend typecheck/tests when a frontend exists. Report results honestly,
   including failures. "Done" means the sprint's "Done when" + these gates pass.
5. **Commit + push** — Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`,
   `spike:`), one logical change per commit. Push after every sprint.
6. **Update `worklog.md`** — append the sprint entry: what/why, decisions, verification
   evidence, `[HUMAN]` items still open, next sprint. No silent decisions.

## Hard rules (from architecture §8)

1. Shared types (`CanonicalBook`, episode plan, IPC) and the SQL schema change
   **only in dedicated tasks** — never opportunistically mid-sprint.
2. Parser, sanitizer, slicer are **pure Rust libraries with a CLI entry point**,
   testable without the UI.
3. **Never commit copyrighted books or audio.** Test with public-domain or
   self-made fixtures only. Real books (`.pdf`/`.epub` in the repo folder) are
   local-only testing material, gitignored on purpose. Check `git status`
   before every commit — if a book/model/audio file is staged, stop.
4. Done = verification gates pass (above) + sprint "Done when" met.
5. `[HUMAN]` items need human ears/eyes (voice picks, "does this chapter cut
   well?", "is this episode pleasant on earbuds?"). Agents prepare the artifact
   and leave the box unticked.
6. **No network except local Ollama** (`localhost:11434`). Ask before adding any
   dependency; pin versions (`Cargo.lock` is committed for this binary app).

## Repo conventions

- **Layout:** `crates/` (pure Rust libs + CLI), `src-tauri/` + frontend (Sprint 3),
  `docs/` (architecture, pitfalls, sprints, archive), `spikes/` (throwaway spikes —
  results documented, code not shipped), `worklog.md` at root.
- **Models/binaries are never committed:** Kokoro ONNX, `voices.bin`, `ffmpeg.exe`,
  `pdfium.dll` are downloaded/bundled at build/release time (`.gitignore` enforces).
- **Licences:** repo code is MIT (`LICENSE`). Third-party licences are tracked in
  `THIRD_PARTY.md` + the Sprint 7 licences screen. GPL deps (espeak-ng, `epub`
  crate) trigger a review *before* release — flag, don't ignore.
- **Doc hygiene:** superseded docs go to `docs/archive/` with a banner, never
  silently deleted. Decisions that future-sprint-you would question belong in
  `worklog.md` (or an ADR under `docs/adr/` once there are enough of them).
- **Branches:** solo sprints land directly on `main` with a clear commit per
  logical step. Use a branch + PR as soon as a second contributor appears.

## Verify commands (current)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# Tauri shell (excluded from root workspace, checked separately):
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
# Frontend:
corepack pnpm typecheck && corepack pnpm build
# Standalone desktop exe (embed frontend; without the feature Tauri loads
# devUrl http://localhost:1420 and shows "localhost refused to connect"):
cargo build --release --manifest-path src-tauri/Cargo.toml --features tauri/custom-protocol
```

Lesson (2026-12-26): plain `cargo build` of `src-tauri` is only good for
clippy/tests — `tauri/custom-protocol` is what embeds `dist/` for a runnable
exe (or use `corepack pnpm tauri build`).
