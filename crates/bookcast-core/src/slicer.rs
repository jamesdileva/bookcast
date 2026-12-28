//! Episode slicer (architecture §4.2, Sprint 1).
//!
//! Rules implemented:
//! 1. Never cross a chapter boundary, except merging a tiny body chapter
//!    (`< 0.35·T` words) with its neighbour (preset modes only).
//! 2. A chapter/group of `W ≤ 1.35·T` words is one episode.
//! 3. Otherwise try `k ∈ {k₀−1, k₀, k₀+1}` (`k₀ ≈ W/T`) and choose **all** cut
//!    points of the chapter together via dynamic programming (no tiny tail).
//!    Cost per plan = Σ((lenᵢ − W/k)/T)² + Σ cut penalties.
//! 4. Cut penalties: scene break / subheading boundary `0`, ordinary
//!    paragraph end `0.15`, linking-word opener / mid-dialogue `0.4`.
//!    Cuts are only ever between blocks — never mid-sentence (blocks are
//!    paragraphs; a single oversized paragraph is flagged `relaxed`, §4.2.6).
//! 5. Parts should land in `0.65–1.35·T`; if no candidate plan achieves that,
//!    relax and flag those episodes.
//! 6. By-chapter mode splits only chapters over 40 minutes (6200 words).

use crate::model::{
    Block, CanonicalBook, EpisodePlan, EpisodePlanItem, SectionKind, WORDS_PER_MIN,
};

/// Preset targets in words (§4.2 table: ~5 / ~9 / ~18 minutes).
pub const PRESET_SHORT_WORDS: usize = 800;
pub const PRESET_STANDARD_WORDS: usize = 1400;
pub const PRESET_LONG_WORDS: usize = 2800;
/// By-chapter split threshold: 40 minutes (§4.2 rule 7).
pub const BY_CHAPTER_SPLIT_WORDS: usize = 40 * 155;

const TINY_MERGE_FRACTION: f64 = 0.35;
const KEEP_WHOLE_FRACTION: f64 = 1.35;
const MIN_PART_FRACTION: f64 = 0.65;
const MAX_PART_FRACTION: f64 = 1.35;
/// DP transition window (part length bounds while searching cuts).
const DP_MIN_FRACTION: f64 = 0.30;
const DP_MAX_FRACTION: f64 = 1.75;

const PENALTY_NATURAL: f64 = 0.0;
const PENALTY_PARAGRAPH: f64 = 0.15;
const PENALTY_LINKING_OR_DIALOGUE: f64 = 0.4;

const LINKING_STARTERS: &[&str] = &[
    "but",
    "however",
    "this",
    "and",
    "so",
    "yet",
    "still",
    "meanwhile",
    "then",
    "now",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliceMode {
    /// Fixed target words per episode (presets or custom slider).
    Preset { target_words: usize },
    /// One episode per chapter; split only chapters over 40 minutes.
    ByChapter,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliceOptions {
    pub mode: SliceMode,
    /// Include `front`/`back` sections in planning (default false, §4.1).
    pub include_front_back: bool,
}

impl Default for SliceOptions {
    fn default() -> Self {
        SliceOptions {
            mode: SliceMode::Preset {
                target_words: PRESET_STANDARD_WORDS,
            },
            include_front_back: false,
        }
    }
}

/// One block flattened with its owning section (for group planning).
#[derive(Clone, Copy)]
struct FlatBlock<'a> {
    section_index: usize,
    block: &'a Block,
}

fn eligible_sections(
    book: &CanonicalBook,
    include_front_back: bool,
) -> Vec<&crate::model::Section> {
    book.sections
        .iter()
        .filter(|s| s.word_count() > 0 && (s.kind == SectionKind::Body || include_front_back))
        .collect()
}

/// Group section indices for planning. Preset mode merges tiny sections
/// (`< 0.35·T`) forward into the next section (or backward at the end);
/// by-chapter mode keeps every section separate.
fn group_sections(sections: &[&crate::model::Section], opts: SliceOptions) -> Vec<Vec<usize>> {
    match opts.mode {
        SliceMode::ByChapter => sections.iter().map(|s| vec![s.index]).collect(),
        SliceMode::Preset { target_words } => {
            let t = target_words as f64;
            let mut groups: Vec<Vec<usize>> = Vec::new();
            let mut current: Vec<usize> = Vec::new();
            let mut current_words = 0usize;
            for s in sections {
                current.push(s.index);
                current_words += s.word_count();
                if (current_words as f64) >= TINY_MERGE_FRACTION * t {
                    groups.push(std::mem::take(&mut current));
                    current_words = 0;
                }
            }
            if !current.is_empty() {
                if (current_words as f64) < TINY_MERGE_FRACTION * t {
                    if let Some(last) = groups.last_mut() {
                        last.extend(current);
                    } else {
                        groups.push(current);
                    }
                } else {
                    groups.push(current);
                }
            }
            groups
        }
    }
}

/// Penalty for cutting *before* `blocks[j]` (j in 1..n), or `None` if the
/// cut is forbidden (before a scene-break block).
fn cut_penalty(blocks: &[FlatBlock<'_>], j: usize) -> Option<f64> {
    let next = blocks[j].block;
    let prev = blocks[j - 1].block;
    if next.is_scene_break() {
        return None;
    }
    if next.is_subheading() || prev.is_scene_break() {
        return Some(PENALTY_NATURAL);
    }
    if starts_with_linking_word(next) || continues_dialogue(prev, next) {
        return Some(PENALTY_LINKING_OR_DIALOGUE);
    }
    Some(PENALTY_PARAGRAPH)
}

fn starts_with_linking_word(block: &Block) -> bool {
    let Some(text) = block.text() else {
        return false;
    };
    let first = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric());
    LINKING_STARTERS
        .iter()
        .any(|w| first.eq_ignore_ascii_case(w))
}

fn continues_dialogue(prev: &Block, next: &Block) -> bool {
    let (Some(prev_text), Some(next_text)) = (prev.text(), next.text()) else {
        return false;
    };
    let prev_trim = prev_text.trim_end();
    let ends_continuation = prev_trim.ends_with([',', ':', ';', '—', '–']);
    let open_straight = prev_text.matches('"').count() % 2 == 1;
    let open_curly = prev_text.matches('“').count() > prev_text.matches('”').count();
    let next_opens_quote = next_text.starts_with(['"', '“']);
    ends_continuation || open_straight || open_curly || next_opens_quote
}

struct CandidatePlan {
    /// Inclusive-exclusive block ranges `[start, end)` per part.
    parts: Vec<(usize, usize)>,
    cost: f64,
    all_in_range: bool,
}

/// DP: choose k-1 cut positions minimizing \u03a3((len_i \u2212 W/k)/T)\u00b2 + penalties.
/// Returns None when the transition window admits no complete plan.
fn dp_plan(
    blocks: &[FlatBlock<'_>],
    words: &[usize],
    k: usize,
    target: usize,
) -> Option<CandidatePlan> {
    let n = blocks.len();
    let total: usize = words.iter().sum();
    let t = target as f64;
    let ideal = total as f64 / k as f64;

    // prefix[j] = words of blocks[0..j]
    let mut prefix = vec![0usize; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + words[i];
    }
    let part_cost = |j: usize, i: usize| -> f64 {
        let len = (prefix[i] - prefix[j]) as f64;
        let dev = (len - ideal) / t;
        dev * dev
    };

    // dp[p][i], parent[p][i]. Transitions windowed to parts within
    // [DP_MIN_FRACTION*T, DP_MAX_FRACTION*T] (zero-word parts excluded);
    // j==0 (first part) may exceed the window so a single oversized block
    // still yields a flagged-relaxed plan instead of no plan.
    let inf = f64::INFINITY;
    let mut dp = vec![vec![inf; n + 1]; k + 1];
    let mut parent = vec![vec![usize::MAX; n + 1]; k + 1];
    dp[0][0] = 0.0;
    for p in 1..=k {
        for i in 1..=n {
            let mut j = i;
            while j > 0 {
                j -= 1;
                let part_len = prefix[i] - prefix[j];
                if part_len as f64 > DP_MAX_FRACTION * t && j > 0 {
                    break; // longer parts as j decreases
                }
                if part_len == 0 {
                    continue;
                }
                if (part_len as f64) < DP_MIN_FRACTION * t {
                    continue;
                }
                if dp[p - 1][j] == inf {
                    continue;
                }
                let pen = if j == 0 {
                    0.0
                } else {
                    match cut_penalty(blocks, j) {
                        Some(x) => x,
                        None => continue,
                    }
                };
                let c = dp[p - 1][j] + part_cost(j, i) + pen;
                if c < dp[p][i] {
                    dp[p][i] = c;
                    parent[p][i] = j;
                }
            }
        }
    }
    if dp[k][n] == inf {
        return None;
    }
    // Reconstruct.
    let mut parts = Vec::with_capacity(k);
    let mut end = n;
    for pp in (1..=k).rev() {
        let start = parent[pp][end];
        if start == usize::MAX {
            return None;
        }
        parts.push((start, end));
        end = start;
    }
    parts.reverse();
    let lo = MIN_PART_FRACTION * t;
    let hi = MAX_PART_FRACTION * t;
    let all_in_range = parts.iter().all(|&(a, b)| {
        let len = (prefix[b] - prefix[a]) as f64;
        len >= lo && len <= hi
    });
    Some(CandidatePlan {
        parts,
        cost: dp[k][n],
        all_in_range,
    })
}

/// Greedy fallback when DP's window admits nothing (e.g. one paragraph
/// larger than the whole window): cut at the block boundary nearest each
/// ideal multiple of W/k.
fn greedy_plan(blocks_len: usize, words: &[usize], k: usize) -> Vec<(usize, usize)> {
    let total: usize = words.iter().sum();
    let ideal = total as f64 / k as f64;
    let mut prefix = vec![0usize; blocks_len + 1];
    for i in 0..blocks_len {
        prefix[i + 1] = prefix[i] + words[i];
    }
    let mut parts = Vec::with_capacity(k);
    let mut start = 0usize;
    for p in 1..k {
        let target = ideal * p as f64;
        // boundary j in (start+1)..blocks_len minimizing |prefix[j]-target|
        let mut best_j = start + 1;
        let mut best_dev = f64::INFINITY;
        for (j, &pj) in prefix.iter().enumerate().take(blocks_len).skip(start + 1) {
            let dev = (pj as f64 - target).abs();
            if dev < best_dev {
                best_dev = dev;
                best_j = j;
            }
        }
        parts.push((start, best_j));
        start = best_j;
    }
    parts.push((start, blocks_len));
    parts
}

/// Plan one merged group (one chapter, or tiny-merged chapters).
/// `by_chapter` switches the split rule to the absolute 40-minute cap
/// (§4.2 rule 7) instead of the 1.35·T keep-whole rule.
fn plan_group(
    blocks: Vec<FlatBlock<'_>>,
    target_words: usize,
    title_base: &str,
    groups_first_section: usize,
    by_chapter: bool,
    out: &mut Vec<EpisodePlanItem>,
) {
    if blocks.is_empty() {
        return;
    }
    let words: Vec<usize> = blocks.iter().map(|f| f.block.word_count()).collect();
    let total: usize = words.iter().sum();
    let t = target_words as f64;

    let mut chosen: Vec<(usize, usize)> = Vec::new();
    let mut chosen_relaxed = Vec::new(); // per-part relaxed flags

    let keep_whole = if by_chapter {
        total <= BY_CHAPTER_SPLIT_WORDS
    } else {
        (total as f64) <= KEEP_WHOLE_FRACTION * t
    };
    if keep_whole {
        chosen.push((0, blocks.len()));
        chosen_relaxed.push(total as f64 > MAX_PART_FRACTION * t);
    } else {
        let k0 = ((total as f64 / t).round() as usize).max(2);
        let mut candidates: Vec<usize> = Vec::new();
        for k in [k0.saturating_sub(1), k0, k0 + 1] {
            if k >= 2 && !candidates.contains(&k) {
                candidates.push(k);
            }
        }
        let mut best_feasible: Option<CandidatePlan> = None;
        let mut best_any: Option<CandidatePlan> = None;
        for k in candidates {
            if let Some(plan) = dp_plan(&blocks, &words, k, target_words) {
                let replace_any = best_any.as_ref().is_none_or(|b| plan.cost < b.cost);
                if replace_any {
                    best_any = Some(CandidatePlan {
                        parts: plan.parts.clone(),
                        cost: plan.cost,
                        all_in_range: plan.all_in_range,
                    });
                }
                if plan.all_in_range {
                    let replace_feasible =
                        best_feasible.as_ref().is_none_or(|b| plan.cost < b.cost);
                    if replace_feasible {
                        best_feasible = Some(plan);
                    }
                }
            }
        }
        let plan = best_feasible.or(best_any);
        match plan {
            Some(plan) => {
                let lo = MIN_PART_FRACTION * t;
                let hi = MAX_PART_FRACTION * t;
                let mut prefix = vec![0usize; blocks.len() + 1];
                for i in 0..blocks.len() {
                    prefix[i + 1] = prefix[i] + words[i];
                }
                for &(a, b) in &plan.parts {
                    let len = (prefix[b] - prefix[a]) as f64;
                    // By-chapter splits are "relaxed" only if a part still
                    // exceeds the 40-minute cap (shorter parts are the point).
                    let relaxed = if by_chapter {
                        len > BY_CHAPTER_SPLIT_WORDS as f64
                    } else {
                        !(len >= lo && len <= hi)
                    };
                    chosen_relaxed.push(relaxed);
                }
                chosen = plan.parts;
            }
            None => {
                // Window admitted nothing: greedy nearest-boundary cuts, all flagged.
                chosen = greedy_plan(blocks.len(), &words, k0);
                chosen_relaxed = vec![true; chosen.len()];
            }
        }
    }

    let k = chosen.len() as u32;
    for (idx, &(a, b)) in chosen.iter().enumerate() {
        let part_words: usize = words[a..b].iter().sum();
        let part_no = idx as u32 + 1;
        let title = if k > 1 {
            format!("{title_base} (Part {part_no} of {k})")
        } else {
            title_base.to_string()
        };
        out.push(EpisodePlanItem {
            episode_number: 0, // renumbered by caller
            title,
            chapter_index: blocks[a].section_index,
            start_block: blocks[a].block.id(),
            end_block: blocks[b - 1].block.id(),
            word_count: part_words,
            part: (k > 1).then_some((part_no, k)),
            relaxed: chosen_relaxed.get(idx).copied().unwrap_or(false),
            excluded: false,
        });
    }
    let _ = groups_first_section;
}

/// Build the full episode plan for a book.
pub fn plan_book(book: &CanonicalBook, opts: SliceOptions) -> EpisodePlan {
    let eligible = eligible_sections(book, opts.include_front_back);
    let groups = group_sections(&eligible, opts);
    let by_index: std::collections::HashMap<usize, &crate::model::Section> =
        eligible.iter().map(|s| (s.index, *s)).collect();
    // Body ordinal (1-based) per section, for fallback chapter titles.
    let body_ordinal: std::collections::HashMap<usize, usize> = book
        .sections
        .iter()
        .filter(|s| s.kind == SectionKind::Body)
        .enumerate()
        .map(|(i, s)| (s.index, i + 1))
        .collect();

    let target_words = match opts.mode {
        SliceMode::Preset { target_words } => Some(target_words),
        SliceMode::ByChapter => None,
    };
    let effective_target = match opts.mode {
        SliceMode::Preset { target_words } => target_words,
        SliceMode::ByChapter => BY_CHAPTER_SPLIT_WORDS,
    };

    let mut episodes: Vec<EpisodePlanItem> = Vec::new();
    for group in &groups {
        let mut flat: Vec<FlatBlock<'_>> = Vec::new();
        for &sec_idx in group {
            let Some(sec) = by_index.get(&sec_idx) else {
                continue;
            };
            for b in &sec.blocks {
                flat.push(FlatBlock {
                    section_index: sec_idx,
                    block: b,
                });
            }
        }
        if flat.is_empty() {
            continue;
        }
        // Title base from the group's largest section (a tiny forward-merged
        // section must not rename the chapter it was merged into).
        let title_sec = group
            .iter()
            .filter_map(|i| by_index.get(i))
            .max_by(|a, b| {
                a.word_count()
                    .cmp(&b.word_count())
                    .then_with(|| b.index.cmp(&a.index))
            })
            .copied()
            .unwrap_or(by_index[&group[0]]);
        let title_base = if !title_sec.heading.trim().is_empty() {
            title_sec.heading.trim().to_string()
        } else {
            let ord = body_ordinal
                .get(&title_sec.index)
                .copied()
                .unwrap_or(title_sec.index + 1);
            format!("Chapter {ord}")
        };
        let by_chapter = matches!(opts.mode, SliceMode::ByChapter);
        plan_group(
            flat,
            effective_target,
            &title_base,
            group[0],
            by_chapter,
            &mut episodes,
        );
    }

    let mut total_words = 0usize;
    for (i, ep) in episodes.iter_mut().enumerate() {
        ep.episode_number = i as u32 + 1;
        total_words += ep.word_count;
    }

    EpisodePlan {
        book_id: book.book_id.clone(),
        title: book.title.clone(),
        target_words,
        episodes,
        total_words,
    }
}

/// Estimated total listening time for a word count.
pub fn minutes_for_words(words: usize) -> f64 {
    words as f64 / WORDS_PER_MIN
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, CanonicalBook, Section, SectionKind, SourceFormat};
    use std::collections::HashSet;

    fn para(id: u32, words: usize) -> Block {
        Block::Paragraph {
            id,
            text: "word ".repeat(words).trim().to_string(),
        }
    }

    fn para_starting(id: u32, first: &str, words: usize) -> Block {
        let mut text = format!("{first} ");
        text.push_str(&"word ".repeat(words.saturating_sub(1)));
        Block::Paragraph {
            id,
            text: text.trim().to_string(),
        }
    }

    /// Build a book from chapters, each a list of paragraph word-counts.
    fn make_book(chapters: Vec<Vec<usize>>) -> CanonicalBook {
        let mut next_id = 0u32;
        let sections = chapters
            .iter()
            .enumerate()
            .map(|(i, paras)| {
                let blocks: Vec<Block> = paras
                    .iter()
                    .map(|&w| {
                        let b = para(next_id, w);
                        next_id += 1;
                        b
                    })
                    .collect();
                Section {
                    index: i,
                    heading: format!("Chapter {}", i + 1),
                    kind: SectionKind::Body,
                    blocks,
                }
            })
            .collect();
        CanonicalBook {
            book_id: "slicer-test".into(),
            title: "Slicer Test".into(),
            author: None,
            source_format: SourceFormat::Epub,
            detected_mood: "neutral_warm".into(),
            sections,
        }
    }

    fn preset(t: usize) -> SliceOptions {
        SliceOptions {
            mode: SliceMode::Preset { target_words: t },
            include_front_back: false,
        }
    }

    /// Every body block appears exactly once, in order, no gaps.
    fn assert_partition(book: &CanonicalBook, plan: &EpisodePlan, include_front_back: bool) {
        let mut covered: Vec<u32> = Vec::new();
        for ep in &plan.episodes {
            for id in ep.start_block..=ep.end_block {
                covered.push(id);
            }
        }
        let mut want: Vec<u32> = Vec::new();
        for sec in &book.sections {
            if sec.kind == SectionKind::Body || include_front_back {
                for b in &sec.blocks {
                    want.push(b.id());
                }
            }
        }
        // Scene-break-only gaps cannot occur (ids are contiguous); ids are sequential.
        assert_eq!(covered, want, "partition mismatch");
        let unique: HashSet<u32> = covered.iter().copied().collect();
        assert_eq!(unique.len(), covered.len(), "no repeated blocks");
    }

    #[test]
    fn partition_no_loss_no_repeat() {
        let book = make_book(vec![vec![200; 20], vec![150; 30]]);
        let plan = plan_book(&book, preset(1000));
        assert_partition(&book, &plan, false);
        assert!(
            plan.episodes.len() >= 6,
            "expected several episodes: {}",
            plan.episodes.len()
        );
    }

    #[test]
    fn short_chapter_kept_whole() {
        let book = make_book(vec![vec![100; 12]]); // 1200w <= 1.35*1000
        let plan = plan_book(&book, preset(1000));
        assert_eq!(plan.episodes.len(), 1);
        assert_eq!(plan.episodes[0].word_count, 1200);
        assert!(plan.episodes[0].part.is_none());
    }

    #[test]
    fn no_tiny_tail() {
        for total_paras in [19usize, 21, 32] {
            let book = make_book(vec![vec![100; total_paras]]);
            let plan = plan_book(&book, preset(1000));
            for ep in &plan.episodes {
                assert!(
                    ep.word_count >= 650,
                    "{} paras: episode {} has only {} words",
                    total_paras,
                    ep.episode_number,
                    ep.word_count
                );
            }
            assert_partition(&book, &plan, false);
        }
    }

    #[test]
    fn tiny_chapter_merges_only_with_neighbour() {
        // ch0 2000w, ch1 200w (tiny <350), ch2 2000w, T=1000
        let book = make_book(vec![vec![100; 20], vec![100; 2], vec![100; 20]]);
        let plan = plan_book(&book, preset(1000));
        assert_partition(&book, &plan, false);
        for ep in &plan.episodes {
            let s0 = book.section_of_block(ep.start_block).unwrap();
            let s1 = book.section_of_block(ep.end_block).unwrap();
            // The only allowed crossing is ch1->ch2 (tiny merged forward).
            assert!(
                !(s0 == 0 && s1 >= 1),
                "episode {} crosses ch0->ch1 boundary (sections {s0}..{s1})",
                ep.episode_number
            );
        }
    }

    #[test]
    fn tiny_leading_block_and_tiny_part_are_not_isolated() {
        let one_chapter = make_book(vec![vec![5, 1500, 500]]);
        let plan = plan_book(&one_chapter, preset(1000));
        assert!(
            plan.episodes[0].word_count >= 1500,
            "tiny leading block isolated: {:?}",
            plan.episodes
                .iter()
                .map(|e| e.word_count)
                .collect::<Vec<_>>()
        );
        assert_partition(&one_chapter, &plan, false);

        let tiny_part = make_book(vec![vec![5], vec![300; 20]]);
        let plan = plan_book(&tiny_part, preset(1000));
        assert!(
            plan.episodes.iter().all(|ep| ep.word_count >= 650),
            "tiny part isolated: {:?}",
            plan.episodes
                .iter()
                .map(|e| e.word_count)
                .collect::<Vec<_>>()
        );
        assert!(
            plan.episodes
                .iter()
                .all(|ep| ep.title.starts_with("Chapter 2")),
            "tiny part renamed the merged chapter: {:?}",
            plan.episodes.iter().map(|e| &e.title).collect::<Vec<_>>()
        );
        assert_partition(&tiny_part, &plan, false);
    }

    #[test]
    fn scene_break_is_preferred_cut() {
        // 9x100w, scene break, 11x100w (W=2000, T=1000): ideal cut is right
        // after the scene break (ep1 = 900w ending in the break block).
        let mut next_id = 0u32;
        let mut blocks: Vec<Block> = Vec::new();
        for _ in 0..9 {
            blocks.push(para(next_id, 100));
            next_id += 1;
        }
        let break_id = next_id;
        blocks.push(Block::SceneBreak { id: break_id });
        next_id += 1;
        for _ in 0..11 {
            blocks.push(para(next_id, 100));
            next_id += 1;
        }
        let book = CanonicalBook {
            book_id: "sb".into(),
            title: "SB".into(),
            author: None,
            source_format: SourceFormat::Epub,
            detected_mood: "neutral_warm".into(),
            sections: vec![Section {
                index: 0,
                heading: "Chapter 1".into(),
                kind: SectionKind::Body,
                blocks,
            }],
        };
        let plan = plan_book(&book, preset(1000));
        assert_eq!(plan.episodes.len(), 2);
        assert_eq!(
            plan.episodes[0].end_block, break_id,
            "cut should land after the scene break"
        );
        assert_eq!(plan.episodes[0].word_count, 900);
    }

    #[test]
    fn linking_word_opener_is_avoided() {
        // 20x100w (W=2000, T=1000): perfect cut after p10, but p11 starts
        // with "However" (penalty 0.4) -> DP should shift to 900/1100.
        let mut blocks: Vec<Block> = Vec::new();
        for i in 0..20u32 {
            if i == 10 {
                blocks.push(para_starting(i, "However", 100));
            } else {
                blocks.push(para(i, 100));
            }
        }
        let book = CanonicalBook {
            book_id: "lw".into(),
            title: "LW".into(),
            author: None,
            source_format: SourceFormat::Epub,
            detected_mood: "neutral_warm".into(),
            sections: vec![Section {
                index: 0,
                heading: "Chapter 1".into(),
                kind: SectionKind::Body,
                blocks,
            }],
        };
        let plan = plan_book(&book, preset(1000));
        assert_eq!(plan.episodes.len(), 2);
        // 900 (cut before p10) and 1100 (cut after the "However" paragraph)
        // are equally costly; what matters is the cut is NOT at 1000 (right
        // before the linking-word paragraph).
        assert_ne!(
            plan.episodes[0].word_count, 1000,
            "cut must avoid the linking-word opener"
        );
        assert!(
            matches!(plan.episodes[0].word_count, 900 | 1100),
            "cut shifted by one paragraph: {}",
            plan.episodes[0].word_count
        );
    }

    #[test]
    fn by_chapter_splits_only_over_40_minutes() {
        let book = make_book(vec![vec![100; 50], vec![100; 70]]); // 5000w, 7000w
        let plan = plan_book(
            &book,
            SliceOptions {
                mode: SliceMode::ByChapter,
                include_front_back: false,
            },
        );
        assert_eq!(plan.target_words, None);
        let ch1: Vec<_> = plan
            .episodes
            .iter()
            .filter(|e| e.chapter_index == 0)
            .collect();
        let ch2: Vec<_> = plan
            .episodes
            .iter()
            .filter(|e| e.chapter_index == 1)
            .collect();
        assert_eq!(ch1.len(), 1);
        assert_eq!(ch2.len(), 2, "7000w chapter split in two");
        assert_eq!(ch2[0].title, "Chapter 2 (Part 1 of 2)");
        assert_partition(&book, &plan, false);
    }

    #[test]
    fn front_and_back_excluded_by_default() {
        let mut book = make_book(vec![vec![100; 12]]);
        book.sections.insert(
            0,
            Section {
                index: 0,
                heading: "Copyright".into(),
                kind: SectionKind::Front,
                blocks: vec![Block::Paragraph {
                    id: 900,
                    text: "front words here".into(),
                }],
            },
        );
        // reindex body section to 1 for realism
        book.sections[1].index = 1;
        let plan = plan_book(&book, preset(1000));
        assert!(plan.episodes.iter().all(|e| e.start_block != 900));
        let plan_fb = plan_book(
            &book,
            SliceOptions {
                mode: SliceMode::Preset { target_words: 1000 },
                include_front_back: true,
            },
        );
        assert_eq!(plan_fb.episodes[0].start_block, 900);
    }

    #[test]
    fn oversized_paragraph_flagged_relaxed_not_lost() {
        let mut chapters = vec![vec![3000]];
        chapters[0].extend(vec![100; 10]);
        let book = make_book(chapters);
        let plan = plan_book(&book, preset(1000));
        assert_partition(&book, &plan, false);
        assert!(
            plan.episodes.iter().any(|e| e.relaxed),
            "oversized episode must be flagged: {plan:?}"
        );
    }

    #[test]
    fn split_titles_carry_part_numbers() {
        let book = make_book(vec![vec![100; 30]]); // 3000w -> 3 eps at T=1000
        let plan = plan_book(&book, preset(1000));
        assert_eq!(plan.episodes.len(), 3);
        assert_eq!(plan.episodes[0].title, "Chapter 1 (Part 1 of 3)");
        assert_eq!(plan.episodes[2].title, "Chapter 1 (Part 3 of 3)");
        assert_eq!(plan.episodes[1].part, Some((2, 3)));
    }
}

// ---------------------------------------------------------------------------
// Preview editing (§4.2.1, Sprint 3a): pure operations on an EpisodePlan.
// The UI calls these; results are re-rendered as the preview table.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    IndexOutOfRange,
    InvalidCut(String),
    CrossesChapter(String),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::IndexOutOfRange => write!(f, "episode index out of range"),
            EditError::InvalidCut(m) => write!(f, "invalid cut: {m}"),
            EditError::CrossesChapter(m) => write!(f, "cut crosses chapter boundary: {m}"),
        }
    }
}
impl std::error::Error for EditError {}

fn words_between(book: &CanonicalBook, start: u32, end: u32) -> usize {
    book.sections
        .iter()
        .flat_map(|s| &s.blocks)
        .filter(|b| b.id() >= start && b.id() <= end)
        .map(|b| b.word_count())
        .sum()
}

fn is_relaxed(target_words: Option<usize>, words: usize) -> bool {
    match target_words {
        Some(t) => {
            let t = t as f64;
            (words as f64) < MIN_PART_FRACTION * t || (words as f64) > MAX_PART_FRACTION * t
        }
        None => words > BY_CHAPTER_SPLIT_WORDS,
    }
}

/// Base title with any " (Part i of k)" suffix removed (for re-splitting).
fn base_title(title: &str) -> String {
    if let Some(idx) = title.rfind(" (Part ") {
        if title.ends_with(')') {
            return title[..idx].to_string();
        }
    }
    title.to_string()
}

/// Preview numbering: sequential over ALL items (including excluded, which
/// the UI greys out). Confirm-time numbering (skipping excluded) is the
/// backend's job when writing episodes.
pub fn renumber_preview(plan: &mut EpisodePlan) {
    for (i, ep) in plan.episodes.iter_mut().enumerate() {
        ep.episode_number = i as u32 + 1;
    }
    plan.total_words = plan
        .episodes
        .iter()
        .filter(|e| !e.excluded)
        .map(|e| e.word_count)
        .sum();
}

/// Move the cut after episode `idx` so it ends at `new_end_block`
/// (inclusive). The cut may move within the episode's own chapter span and
/// into space before the next episode starts — never across chapters (§4.2).
pub fn move_cut(
    plan: &mut EpisodePlan,
    book: &CanonicalBook,
    idx: usize,
    new_end_block: u32,
) -> Result<(), EditError> {
    if idx >= plan.episodes.len() {
        return Err(EditError::IndexOutOfRange);
    }
    let (start, old_end) = {
        let ep = &plan.episodes[idx];
        (ep.start_block, ep.end_block)
    };
    if new_end_block < start {
        return Err(EditError::InvalidCut(
            "cut cannot end before the episode starts".into(),
        ));
    }
    if let Some(next) = plan.episodes.get(idx + 1) {
        // The next episode must keep at least one block (`new_end` can move
        // to its second-to-last block at most).
        if new_end_block >= next.end_block {
            return Err(EditError::InvalidCut(
                "cut cannot leave the next episode empty; merge instead".into(),
            ));
        }
    }
    let start_sec = book.section_of_block(start);
    let end_sec = book.section_of_block(old_end);
    let new_sec = book.section_of_block(new_end_block);
    match (start_sec, end_sec, new_sec) {
        (Some(lo), Some(hi), Some(n)) if n >= lo && n <= hi => {}
        _ => {
            return Err(EditError::CrossesChapter(format!(
                "new end block {new_end_block} is outside the episode's chapters"
            )))
        }
    }
    let right_sec = book.section_of_block(new_end_block + 1);
    plan.episodes[idx].end_block = new_end_block;
    if let Some(next) = plan.episodes.get_mut(idx + 1) {
        next.start_block = new_end_block + 1;
        if let Some(sec) = right_sec {
            next.chapter_index = sec;
        }
    }
    let (a_words, b_words) = {
        let a = &plan.episodes[idx];
        let b = plan.episodes.get(idx + 1);
        (
            words_between(book, a.start_block, a.end_block),
            b.map(|n| words_between(book, n.start_block, n.end_block)),
        )
    };
    plan.episodes[idx].word_count = a_words;
    plan.episodes[idx].relaxed = is_relaxed(plan.target_words, a_words);
    if let (Some(n), Some(w)) = (plan.episodes.get_mut(idx + 1), b_words) {
        n.word_count = w;
        n.relaxed = is_relaxed(plan.target_words, w);
    }
    renumber_preview(plan);
    Ok(())
}

/// Snippets + valid nearby paragraph breaks offered to the optional Ollama
/// cut-point assist (§4.2). The model only picks an index into this list;
/// every candidate is a position the slicer itself allows (`move_cut`) and
/// keeps both episodes within the 0.65–1.35× target band (or is the current
/// cut). Empty when there is nothing to choose (by-chapter mode, excluded
/// episode, last episode, no legal neighbour).
pub fn cut_options(
    book: &CanonicalBook,
    plan: &EpisodePlan,
    idx: usize,
) -> Vec<crate::ollama::CutCandidate> {
    let (Some(ep), Some(next)) = (plan.episodes.get(idx), plan.episodes.get(idx + 1)) else {
        return Vec::new();
    };
    let Some(target) = plan.target_words else {
        return Vec::new();
    };
    if ep.excluded || next.excluded {
        return Vec::new();
    }
    let t = target as f64;
    let lo = MIN_PART_FRACTION * t;
    let hi = MAX_PART_FRACTION * t;

    let make = |end_block: u32| -> Option<crate::ollama::CutCandidate> {
        if end_block < ep.start_block || end_block >= next.end_block {
            return None;
        }
        let words_left = words_between(book, ep.start_block, end_block);
        let words_right = words_between(book, end_block + 1, next.end_block);
        if words_left == 0 || words_right == 0 {
            return None;
        }
        // Offer only breaks that don't wreck the plan's length guarantees
        // (the current cut stays on the list even if it was relaxed).
        if end_block != ep.end_block
            && !((words_left as f64) >= lo
                && (words_left as f64) <= hi
                && (words_right as f64) >= lo
                && (words_right as f64) <= hi)
        {
            return None;
        }
        let mut trial = plan.clone();
        move_cut(&mut trial, book, idx, end_block).ok()?;
        let mut before_words: Vec<&str> = Vec::new();
        let mut after_words: Vec<&str> = Vec::new();
        for sec in &book.sections {
            for b in &sec.blocks {
                let id = b.id();
                if id >= ep.start_block && id <= end_block {
                    if let Some(text) = b.text() {
                        before_words.extend(text.split_whitespace());
                    }
                } else if id > end_block && id <= next.end_block {
                    if let Some(text) = b.text() {
                        after_words.extend(text.split_whitespace());
                    }
                }
            }
        }
        let before = before_words[before_words.len().saturating_sub(35)..].join(" ");
        let after = after_words[..after_words.len().min(35)].join(" ");
        Some(crate::ollama::CutCandidate {
            end_block,
            words_left,
            words_right,
            before,
            after,
        })
    };

    let current = make(ep.end_block);
    // Nearest legal break on each side of the current cut (within ±0.4·T
    // words, so the alternatives are genuinely "nearby").
    let max_shift = (t * 0.4) as usize;
    let mut before_opt: Option<crate::ollama::CutCandidate> = None;
    let mut after_opt: Option<crate::ollama::CutCandidate> = None;
    for j in ep.start_block..next.end_block {
        if j == ep.end_block {
            continue;
        }
        let Some(c) = make(j) else { continue };
        if j < ep.end_block {
            let shift = current.as_ref().map_or(usize::MAX, |cur| {
                cur.words_left.saturating_sub(c.words_left)
            });
            if shift <= max_shift && before_opt.as_ref().is_none_or(|o| j > o.end_block) {
                before_opt = Some(c);
            }
        } else {
            let shift = current.as_ref().map_or(usize::MAX, |cur| {
                c.words_left.saturating_sub(cur.words_left)
            });
            if shift <= max_shift && after_opt.as_ref().is_none_or(|o| j < o.end_block) {
                after_opt = Some(c);
            }
        }
    }
    let mut out: Vec<crate::ollama::CutCandidate> = Vec::with_capacity(3);
    if let Some(c) = before_opt {
        out.push(c);
    }
    if let Some(c) = current {
        out.push(c);
    }
    if let Some(c) = after_opt {
        out.push(c);
    }
    out
}

/// Merge episodes `idx` and `idx+1` into one (title = first episode's base).
pub fn merge_episodes(
    plan: &mut EpisodePlan,
    book: &CanonicalBook,
    idx: usize,
) -> Result<(), EditError> {
    if idx + 1 >= plan.episodes.len() {
        return Err(EditError::IndexOutOfRange);
    }
    let second = plan.episodes.remove(idx + 1);
    let first = &mut plan.episodes[idx];
    first.end_block = second.end_block;
    first.title = base_title(&first.title.clone());
    first.part = None;
    first.word_count = words_between(book, first.start_block, first.end_block);
    first.excluded = first.excluded && second.excluded;
    first.relaxed = is_relaxed(plan.target_words, first.word_count);
    renumber_preview(plan);
    Ok(())
}

/// Split episode `idx` so the second part starts at `at_block`.
pub fn split_episode(
    plan: &mut EpisodePlan,
    book: &CanonicalBook,
    idx: usize,
    at_block: u32,
) -> Result<(), EditError> {
    if idx >= plan.episodes.len() {
        return Err(EditError::IndexOutOfRange);
    }
    let ep = plan.episodes[idx].clone();
    if at_block <= ep.start_block || at_block > ep.end_block {
        return Err(EditError::InvalidCut(format!(
            "split block {at_block} must be within {}..={}",
            ep.start_block + 1,
            ep.end_block
        )));
    }
    let new_sec = book
        .section_of_block(at_block)
        .ok_or_else(|| EditError::InvalidCut(format!("unknown block {at_block}")))?;
    let cur_sec_end = book.section_of_block(ep.end_block).unwrap_or(usize::MAX);
    if new_sec > cur_sec_end {
        return Err(EditError::CrossesChapter(
            "split outside episode chapters".into(),
        ));
    }
    let base = base_title(&ep.title);
    let w1 = words_between(book, ep.start_block, at_block - 1);
    let w2 = words_between(book, at_block, ep.end_block);
    {
        let first = &mut plan.episodes[idx];
        first.end_block = at_block - 1;
        first.title = format!("{base} (Part 1 of 2)");
        first.part = Some((1, 2));
        first.word_count = w1;
        first.relaxed = is_relaxed(plan.target_words, w1);
    }
    plan.episodes.insert(
        idx + 1,
        EpisodePlanItem {
            episode_number: 0,
            title: format!("{base} (Part 2 of 2)"),
            chapter_index: new_sec,
            start_block: at_block,
            end_block: ep.end_block,
            word_count: w2,
            part: Some((2, 2)),
            relaxed: is_relaxed(plan.target_words, w2),
            excluded: ep.excluded,
        },
    );
    renumber_preview(plan);
    Ok(())
}

pub fn rename_episode(plan: &mut EpisodePlan, idx: usize, title: &str) -> Result<(), EditError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(EditError::InvalidCut("title cannot be empty".into()));
    }
    let Some(ep) = plan.episodes.get_mut(idx) else {
        return Err(EditError::IndexOutOfRange);
    };
    ep.title = title.to_string();
    Ok(())
}

pub fn set_excluded(plan: &mut EpisodePlan, idx: usize, excluded: bool) -> Result<(), EditError> {
    let Some(ep) = plan.episodes.get_mut(idx) else {
        return Err(EditError::IndexOutOfRange);
    };
    ep.excluded = excluded;
    renumber_preview(plan);
    Ok(())
}

#[cfg(test)]
mod edit_tests {
    use super::*;
    use crate::model::{Block, CanonicalBook, Section, SectionKind, SourceFormat};

    fn make_book(chapters: Vec<Vec<usize>>) -> CanonicalBook {
        let mut next_id = 0u32;
        let sections = chapters
            .iter()
            .enumerate()
            .map(|(i, paras)| {
                let blocks: Vec<Block> = paras
                    .iter()
                    .map(|&w| {
                        let b = Block::Paragraph {
                            id: next_id,
                            text: "word ".repeat(w).trim().to_string(),
                        };
                        next_id += 1;
                        b
                    })
                    .collect();
                Section {
                    index: i,
                    heading: format!("Chapter {}", i + 1),
                    kind: SectionKind::Body,
                    blocks,
                }
            })
            .collect();
        CanonicalBook {
            book_id: "edit-test".into(),
            title: "Edit Test".into(),
            author: None,
            source_format: SourceFormat::Epub,
            detected_mood: "neutral_warm".into(),
            sections,
        }
    }

    fn plan3(book: &CanonicalBook) -> EpisodePlan {
        plan_book(
            book,
            SliceOptions {
                mode: SliceMode::Preset { target_words: 1000 },
                include_front_back: false,
            },
        )
    }

    #[test]
    fn move_cut_shifts_boundary_and_recounts() {
        let book = make_book(vec![vec![100; 20]]);
        let mut plan = plan3(&book);
        assert_eq!(plan.episodes.len(), 2);
        assert_eq!(plan.episodes[0].word_count, 1000);
        move_cut(&mut plan, &book, 0, 8).unwrap();
        assert_eq!(plan.episodes[0].end_block, 8);
        assert_eq!(plan.episodes[0].word_count, 900);
        assert_eq!(plan.episodes[1].start_block, 9);
        assert_eq!(plan.episodes[1].word_count, 1100);
        assert!(move_cut(&mut plan, &book, 0, 19).is_err());
    }

    #[test]
    fn move_cut_can_shift_right_within_chapter() {
        let book = make_book(vec![vec![100; 20]]);
        let mut plan = plan3(&book);
        assert_eq!(plan.episodes[0].end_block, 9);
        move_cut(&mut plan, &book, 0, 12).unwrap();
        assert_eq!(plan.episodes[0].end_block, 12);
        assert_eq!(plan.episodes[0].word_count, 1300);
        assert_eq!(plan.episodes[1].start_block, 13);
        assert_eq!(plan.episodes[1].word_count, 700);
        assert!(!plan.episodes[0].relaxed && !plan.episodes[1].relaxed);
        // Cannot empty the next episode.
        assert!(move_cut(&mut plan, &book, 0, 19).is_err());
        // Cannot cross into a different chapter.
        let two = make_book(vec![vec![100; 12], vec![100; 12]]);
        let mut p2 = plan_book(
            &two,
            SliceOptions {
                mode: SliceMode::Preset { target_words: 600 },
                include_front_back: false,
            },
        );
        // Find a cut before the chapter boundary and try to push it past it.
        if let Some(i) = p2
            .episodes
            .iter()
            .position(|e| e.chapter_index == 0 && e.end_block == 11)
        {
            assert!(move_cut(&mut p2, &two, i, 12).is_err());
        }
    }

    #[test]
    fn cut_options_offer_nearby_valid_breaks_only() {
        let book = make_book(vec![vec![50; 60]]);
        let mk = |n: u32, start: u32, end: u32| EpisodePlanItem {
            episode_number: n,
            title: format!("Ep {n}"),
            chapter_index: 0,
            start_block: start,
            end_block: end,
            word_count: (end - start + 1) as usize * 50,
            part: None,
            relaxed: false,
            excluded: false,
        };
        let mut plan = EpisodePlan {
            book_id: "edit-test".into(),
            title: "Edit Test".into(),
            target_words: Some(1000),
            episodes: vec![mk(1, 0, 19), mk(2, 20, 39), mk(3, 40, 59)],
            total_words: 3000,
        };
        let opts = cut_options(&book, &plan, 0);
        assert_eq!(
            opts.iter().map(|o| o.end_block).collect::<Vec<_>>(),
            vec![18, 19, 20],
            "nearest valid break each side plus current"
        );
        let cur = &opts[1];
        assert_eq!(cur.words_left, 1000);
        assert_eq!(cur.words_right, 1000);
        assert_eq!(cur.before.split_whitespace().count(), 35);
        assert_eq!(cur.after.split_whitespace().count(), 35);
        // Every offered option is accepted by move_cut.
        for o in &opts {
            let mut p = plan.clone();
            move_cut(&mut p, &book, 0, o.end_block).unwrap();
        }
        // Last episode / excluded / by-chapter → nothing to assist.
        assert!(cut_options(&book, &plan, 2).is_empty());
        plan.episodes[1].excluded = true;
        assert!(cut_options(&book, &plan, 0).is_empty());
        plan.episodes[1].excluded = false;
        plan.target_words = None;
        assert!(cut_options(&book, &plan, 0).is_empty());
        // Options never push an episode outside the 0.65–1.35× band:
        // with only 5 paragraphs (250 words) on the left of an off-centre
        // cut, no earlier break qualifies, only current (+ any valid right).
        plan.target_words = Some(1000);
        plan.episodes[0].end_block = 4;
        plan.episodes[0].word_count = 250;
        plan.episodes[1].start_block = 5;
        plan.episodes[1].word_count = 1750;
        let opts = cut_options(&book, &plan, 0);
        assert!(opts.iter().all(|o| o.end_block >= 4));
    }

    #[test]
    fn merge_and_split_round_trip() {
        let book = make_book(vec![vec![100; 20]]);
        let mut plan = plan3(&book);
        merge_episodes(&mut plan, &book, 0).unwrap();
        assert_eq!(plan.episodes.len(), 1);
        assert_eq!(plan.episodes[0].word_count, 2000);
        assert_eq!(plan.episodes[0].title, "Chapter 1");
        split_episode(&mut plan, &book, 0, 10).unwrap();
        assert_eq!(plan.episodes.len(), 2);
        assert_eq!(plan.episodes[0].title, "Chapter 1 (Part 1 of 2)");
        assert_eq!(plan.episodes[1].title, "Chapter 1 (Part 2 of 2)");
        assert_eq!(plan.episodes[1].start_block, 10);
        assert!(split_episode(&mut plan, &book, 0, 0).is_err());
    }

    #[test]
    fn rename_and_exclude() {
        let book = make_book(vec![vec![100; 20]]);
        let mut plan = plan3(&book);
        rename_episode(&mut plan, 1, "My Title").unwrap();
        assert_eq!(plan.episodes[1].title, "My Title");
        assert!(rename_episode(&mut plan, 1, "  ").is_err());
        set_excluded(&mut plan, 0, true).unwrap();
        assert!(plan.episodes[0].excluded);
        assert_eq!(plan.total_words, 1000, "excluded words leave the total");
        set_excluded(&mut plan, 0, false).unwrap();
        assert_eq!(plan.total_words, 2000);
    }
}
