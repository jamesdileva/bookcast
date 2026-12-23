//! BookCast core: shared types (`CanonicalBook`, episode plans) and the pure
//! Rust parsing / sanitizing / slicing logic (see `docs/architecture.md`).
//!
//! Sprint 0 skeleton: the workspace exists so CI and the verification gates
//! (`cargo fmt` / `clippy -D warnings` / `test`) are green from the first
//! commit. Real types land in Sprint 1 in a dedicated task (AGENTS.md rule 1).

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
