<!-- One logical change per PR/commit. Conventional Commits title, e.g. `feat: slicer DP cut-points`. -->

## What & why

## Sprint / Done-when criteria addressed

## Verification (paste output)
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] Frontend typecheck/tests (if frontend touched)

## Checklist
- [ ] No books/models/audio staged (`git status` checked)
- [ ] No new dependency without discussion (pinned in `Cargo.lock`)
- [ ] Shared types / SQL schema untouched, or isolated in its own task
- [ ] `worklog.md` updated if a decision was made
- [ ] `[HUMAN]` items left unticked for the human
