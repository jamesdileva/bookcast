//! Whole-book export naming (pitfalls Trap 14, Sprint 5).
//!
//! Phone players sort by filename and often ignore tags, so episode files
//! are `001 - Title.mp3`: zero-padded number, Windows-illegal characters
//! stripped, overlong titles truncated, plus the track tag inside the file.

/// Maximum characters of title kept in an export filename.
pub const MAX_TITLE_CHARS: usize = 100;

/// Build the export filename for one episode, e.g. `003 - Chapter 2 (Part 1).mp3`.
pub fn episode_filename(episode_number: u32, title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || (c as u32) < 32 {
                ' '
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim().trim_end_matches('.');
    let base = if cleaned.is_empty() {
        format!("Episode {episode_number}")
    } else {
        cleaned.to_string()
    };
    let base: String = base.chars().take(MAX_TITLE_CHARS).collect();
    let base = base.trim_end().trim_end_matches('.');
    let base = if base.is_empty() {
        format!("Episode {episode_number}")
    } else {
        base.to_string()
    };
    format!("{episode_number:03} - {base}.mp3")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_padded_and_named() {
        assert_eq!(
            episode_filename(3, "Chapter 2 (Part 1)"),
            "003 - Chapter 2 (Part 1).mp3"
        );
        assert_eq!(episode_filename(12, "Hello"), "012 - Hello.mp3");
        assert_eq!(episode_filename(1234, "Big"), "1234 - Big.mp3");
    }

    #[test]
    fn illegal_chars_stripped() {
        assert_eq!(
            episode_filename(1, r#"What: a/b\c*d?e"f<g>h|i"#),
            "001 - What a b c d e f g h i.mp3"
        );
    }

    #[test]
    fn empty_and_long_titles() {
        assert_eq!(episode_filename(7, "   "), "007 - Episode 7.mp3");
        assert_eq!(episode_filename(7, "///"), "007 - Episode 7.mp3");
        let long = "word ".repeat(60);
        let name = episode_filename(1, &long);
        assert!(name.ends_with(".mp3"));
        assert!(
            name.chars().count() <= 100 + 16,
            "bounded length: {} chars",
            name.chars().count()
        );
        assert!(!name.contains("  "), "no double spaces: {name}");
    }

    #[test]
    fn trailing_dot_trimmed() {
        assert_eq!(episode_filename(2, "The End."), "002 - The End.mp3");
    }
}
