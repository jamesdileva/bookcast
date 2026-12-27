//! BookCast core: shared types (`CanonicalBook`, episode plans) and the pure
//! Rust parsing / sanitizing / slicing logic (see `docs/architecture.md`).
//!
//! Sprint 1: `model` (shared types), `epub` (EPUB → CanonicalBook parser),
//! `slicer` (episode planning, §4.2). The `bookcast` binary in `main.rs` is
//! the CLI entry point promised by AGENTS.md rule 2.

pub mod db;
pub mod epub;
pub mod export;
pub mod model;
pub mod ollama;
pub mod pdf;
pub mod sanitize;
pub mod slicer;

/// Crate name as reported to the CLI / app `--version`.
pub const NAME: &str = "bookcast-core";

/// Crate version (workspace version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_and_version_are_nonempty() {
        assert!(!NAME.is_empty());
        assert!(!VERSION.is_empty());
    }
}
