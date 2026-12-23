# Worklog — the *why*

> Append-only record of decisions, sprint outcomes, and open questions.
> `docs/architecture.md` says *what* we're building; this file says *why* we
> chose it, what we tried, and what we learned. Newest entries at the top.
> Agents: update this at the end of every sprint (see `AGENTS.md`).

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
