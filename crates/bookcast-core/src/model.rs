//! Shared types: [`CanonicalBook`] and the episode plan (architecture §4.1/§4.2).
//!
//! These are the types AGENTS.md rule 1 protects: they change only in
//! dedicated tasks. Sprint 1 is that dedicated task for `CanonicalBook`.

use serde::{Deserialize, Serialize};

/// Narration-rate assumption used for all minute estimates (~155 wpm, §4.2).
pub const WORDS_PER_MIN: f64 = 155.0;

/// How a source file was parsed into a [`CanonicalBook`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceFormat {
    Epub,
    Pdf,
}

/// Section role. `front`/`back` are excluded from episode planning by
/// default (copyright page, contents, index, bibliography); the Sprint 3
/// preview can re-include them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionKind {
    Front,
    Body,
    Back,
}

/// One atomic unit of book text. Ids are unique across the book, assigned in
/// document order at parse time, and never change — episodes and listening
/// positions refer to them (§4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Paragraph { id: u32, text: String },
    Subheading { id: u32, text: String },
    SceneBreak { id: u32 },
}

impl Block {
    pub fn id(&self) -> u32 {
        match *self {
            Block::Paragraph { id, .. }
            | Block::Subheading { id, .. }
            | Block::SceneBreak { id } => id,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Block::Paragraph { text, .. } | Block::Subheading { text, .. } => Some(text),
            Block::SceneBreak { .. } => None,
        }
    }

    pub fn is_scene_break(&self) -> bool {
        matches!(self, Block::SceneBreak { .. })
    }

    pub fn is_subheading(&self) -> bool {
        matches!(self, Block::Subheading { .. })
    }

    /// Whitespace-delimited word count (scene breaks count 0).
    pub fn word_count(&self) -> usize {
        self.text().map_or(0, |t| t.split_whitespace().count())
    }
}

/// A chapter (or front/back-matter unit) of the book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub index: usize,
    pub heading: String,
    pub kind: SectionKind,
    pub blocks: Vec<Block>,
}

impl Section {
    pub fn word_count(&self) -> usize {
        self.blocks.iter().map(Block::word_count).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// The unified EPUB/PDF normalization output (§4.1). Both parsers emit this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalBook {
    pub book_id: String,
    pub title: String,
    pub author: Option<String>,
    pub source_format: SourceFormat,
    pub detected_mood: String,
    pub sections: Vec<Section>,
}

impl CanonicalBook {
    pub fn total_words(&self) -> usize {
        self.sections.iter().map(Section::word_count).sum()
    }

    pub fn total_blocks(&self) -> usize {
        self.sections.iter().map(|s| s.blocks.len()).sum()
    }

    /// Section index containing the block with this id, if any.
    pub fn section_of_block(&self, block_id: u32) -> Option<usize> {
        self.sections.iter().find_map(|s| {
            s.blocks
                .iter()
                .any(|b| b.id() == block_id)
                .then_some(s.index)
        })
    }
}

/// One planned episode: an inclusive block range within a single section
/// (or a tiny-merged group, §4.2 rule 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodePlanItem {
    pub episode_number: u32,
    pub title: String,
    pub chapter_index: usize,
    pub start_block: u32,
    pub end_block: u32,
    pub word_count: usize,
    /// `(part, parts)` when a chapter was split, e.g. `(2, 4)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<(u32, u32)>,
    /// True when no plan could keep this episode inside 0.65–1.35× target
    /// (§4.2 step 6): the preview must flag it.
    #[serde(default)]
    pub relaxed: bool,
    /// Excluded in the episode preview (§4.2.1): skipped at confirm time.
    #[serde(default)]
    pub excluded: bool,
}

impl EpisodePlanItem {
    pub fn minutes(&self) -> f64 {
        self.word_count as f64 / WORDS_PER_MIN
    }
}

/// The full episode plan for a book (§4.2.1 preview input).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodePlan {
    pub book_id: String,
    pub title: String,
    /// Target words per episode; `None` means by-chapter mode (Sprint 3 DB
    /// uses NULL the same way, §5).
    pub target_words: Option<usize>,
    pub episodes: Vec<EpisodePlanItem>,
    pub total_words: usize,
}

impl EpisodePlan {
    pub fn total_minutes(&self) -> f64 {
        self.total_words as f64 / WORDS_PER_MIN
    }
}

/// Stable uuid-shaped book id derived from file content (same file → same id;
/// doubles as the §5 `file_hash` source). Shared by EPUB/PDF parsers.
pub fn book_id_from_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// Estimated words for a custom minutes slider value (§4.2: `T = minutes × 155`).
pub fn target_words_for_minutes(minutes: f64) -> usize {
    (minutes * WORDS_PER_MIN).round().max(1.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_book_json_round_trip() {
        let book = CanonicalBook {
            book_id: "test-id".into(),
            title: "T".into(),
            author: Some("A".into()),
            source_format: SourceFormat::Epub,
            detected_mood: "neutral_warm".into(),
            sections: vec![Section {
                index: 0,
                heading: "Chapter 1".into(),
                kind: SectionKind::Body,
                blocks: vec![
                    Block::Paragraph {
                        id: 0,
                        text: "Hello world".into(),
                    },
                    Block::SceneBreak { id: 1 },
                    Block::Subheading {
                        id: 2,
                        text: "Part Two".into(),
                    },
                ],
            }],
        };
        let json = serde_json::to_string(&book).unwrap();
        assert!(json.contains("\"type\":\"paragraph\""), "{json}");
        assert!(json.contains("\"type\":\"scene_break\""), "{json}");
        let back: CanonicalBook = serde_json::from_str(&json).unwrap();
        assert_eq!(back, book);
        assert_eq!(back.section_of_block(2), Some(0));
        assert_eq!(back.total_words(), 4);
    }

    #[test]
    fn block_word_counts() {
        assert_eq!(Block::SceneBreak { id: 0 }.word_count(), 0);
        assert_eq!(
            Block::Paragraph {
                id: 1,
                text: "one two  three".into()
            }
            .word_count(),
            3
        );
    }
}
