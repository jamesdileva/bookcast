//! TTS sanitizer + sentence chunker (architecture §4.3, Sprint 2).
//!
//! Pure text transforms, applied per paragraph long before any audio:
//! pronunciation pairs → Roman numerals (after Chapter/Part/Book/Act) →
//! abbreviation expansion → citation stripping → sentence chunking (≤250
//! chars so Kokoro prosody prosody stays consistent, Trap 5).

/// Options for [`sanitize_paragraph`].
#[derive(Debug, Clone, Default)]
pub struct SanitizeOptions {
    /// Strip isolated bracketed citations (`[12]`, `(Smith et al., 2020)`), §6 default ON.
    pub strip_citations: bool,
    /// Per-book `find → say as` pairs (§4.3), matched case-insensitively.
    pub pronunciation: Vec<(String, String)>,
}

/// Maximum Kokoro chunk length in characters (§4.3 / Trap 5).
pub const MAX_CHUNK_CHARS: usize = 250;

const ROMAN_CONTEXTS: &[&str] = &["chapter", "part", "book", "act"];

/// Sanitize one paragraph's text for TTS. Input is parser-normalized text;
/// output is single-spaced text safe to sentence-split.
pub fn sanitize_paragraph(text: &str, opts: &SanitizeOptions) -> String {
    let mut s = text.to_string();
    for (find, say) in &opts.pronunciation {
        if !find.is_empty() {
            s = replace_case_insensitive(&s, find, say);
        }
    }
    s = expand_roman_numerals(&s);
    s = expand_abbreviations(&s);
    if opts.strip_citations {
        s = strip_citations(&s);
    }
    normalize_ws(&s)
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '\''
}

/// Case-insensitive replace requiring non-word boundaries around the match
/// (so `find="art"` doesn't rewrite "Arthur" or "partial").
fn replace_case_insensitive(haystack: &str, find: &str, say: &str) -> String {
    let hay_lc = haystack.to_lowercase();
    let find_lc = find.to_lowercase();
    let mut out = String::with_capacity(haystack.len());
    // Char-based scan keeps this correct for non-ASCII text.
    let hchars: Vec<char> = haystack.chars().collect();
    let find_chars: Vec<char> = find_lc.chars().collect();
    let lc_chars: Vec<char> = hay_lc.chars().collect();
    let mut i = 0usize;
    while i < hchars.len() {
        let hit = i + find_chars.len() <= lc_chars.len()
            && lc_chars[i..i + find_chars.len()] == find_chars[..]
            && (i == 0 || !is_word_char(hchars[i - 1]))
            && (i + find_chars.len() >= hchars.len()
                || !is_word_char(hchars[i + find_chars.len()]));
        if hit {
            out.push_str(say);
            i += find_chars.len();
        } else {
            out.push(hchars[i]);
            i += 1;
        }
    }
    out
}

fn parse_roman(s: &str) -> Option<u32> {
    if s.is_empty() || !s.chars().all(|c| "IVXLCDM".contains(c)) {
        return None;
    }
    // Canonical-form check via re-render guards against "IIII"/"VX" nonsense.
    let mut total: i32 = 0;
    let mut prev = 0i32;
    for c in s.chars().rev() {
        let v = match c {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            'L' => 50,
            'C' => 100,
            'D' => 500,
            'M' => 1000,
            _ => return None,
        };
        if v < prev {
            total -= v;
        } else {
            total += v;
            prev = v;
        }
    }
    if total <= 0 {
        return None;
    }
    let rendered = to_roman(total as u32);
    (rendered == s).then_some(total as u32)
}

fn to_roman(mut n: u32) -> String {
    const TABLE: &[(u32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for &(v, sym) in TABLE {
        while n >= v {
            out.push_str(sym);
            n -= v;
        }
    }
    out
}

/// `Chapter IV` → `Chapter 4` — only after Chapter/Part/Book/Act (§4.3).
fn expand_roman_numerals(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut prev_is_context = false;
    for tok in &tokens {
        let core = tok.trim_matches(|c: char| !c.is_alphanumeric());
        let suffix_len = tok.len() - tok.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
        let (stem, suffix) = tok.split_at(tok.len() - suffix_len);
        if prev_is_context {
            if let Some(n) = parse_roman(core) {
                let _ = stem;
                out.push(format!("{n}{suffix}"));
                prev_is_context = false;
                continue;
            }
        }
        out.push(tok.to_string());
        prev_is_context = ROMAN_CONTEXTS
            .iter()
            .any(|ctx| core.eq_ignore_ascii_case(ctx));
    }
    out.join(" ")
}

/// Abbreviations (§4.3), expanded before sentence splitting so their periods
/// can't create false sentence boundaries.
fn expand_abbreviations(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    for (idx, tok) in tokens.iter().enumerate() {
        // Split trailing sentence punctuation (keeping bracket closers).
        let trailing_len = tok
            .chars()
            .rev()
            .take_while(|c| matches!(c, ',' | ';' | ':' | ')' | ']' | '"' | '”'))
            .map(char::len_utf8)
            .sum::<usize>();
        let (core, trailing) = tok.split_at(tok.len() - trailing_len);
        let next_starts_upper = tokens
            .get(idx + 1)
            .and_then(|t| t.chars().next())
            .is_some_and(|c| c.is_uppercase());
        let expanded = match core {
            "Dr." if next_starts_upper => "Doctor",
            "Prof." => "Professor",
            "Fig." => "Figure",
            "Eq." => "Equation",
            "e.g." | "E.g." => "for example",
            "i.e." | "I.e." => "that is",
            "vs." => "versus",
            _ => core,
        };
        if expanded.len() != core.len() || expanded.as_ptr() != core.as_ptr() {
            out.push(format!("{expanded}{trailing}"));
        } else {
            out.push(tok.to_string());
        }
    }
    out.join(" ")
}

/// Strip isolated citations: `[12]`, `[12, 13]`, `(Smith et al., 2020)`.
/// Conservative: bracketed span ≤80 chars that looks citation-like.
fn strip_citations(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '[' || c == '(' {
            let close = if c == '[' { ']' } else { ')' };
            if let Some(rel_end) = chars[i..].iter().position(|&x| x == close) {
                let end = i + rel_end; // index of closer
                let inner: String = chars[i + 1..end].iter().collect();
                if is_citation_like(&inner, c) {
                    // drop span (and a preceding space already emitted is trimmed later)
                    i = end + 1;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }
    // Dropping a span can strand " ." — pull punctuation back to its word.
    let mut fixed = String::with_capacity(out.len());
    let mut chars = out.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' ' && matches!(chars.peek(), Some('.' | ',' | '!' | '?' | ';' | ':')) {
            continue;
        }
        fixed.push(c);
    }
    fixed
}

fn is_citation_like(inner: &str, opener: char) -> bool {
    let t = inner.trim();
    if t.is_empty() || t.chars().count() > 80 {
        return false;
    }
    let has_digit = t.chars().any(|c| c.is_ascii_digit());
    if opener == '[' {
        // numeric refs [12], ranges [3-5], lists [1, 4], or short [ch. 3]
        return has_digit
            && t.chars().all(|c| {
                c.is_ascii_digit()
                    || matches!(c, ',' | '-' | '–' | ';' | ' ' | '.' | 'a'..='z' | 'A'..='Z')
            });
    }
    // parenthesized: academic citation shape — "et al" or a 4-digit year
    let lower = t.to_lowercase();
    let has_year = t
        .split(|c: char| !c.is_ascii_digit())
        .any(|w| w.len() == 4 && w.parse::<u32>().is_ok_and(|y| (1500..=2099).contains(&y)));
    lower.contains("et al") || has_year
}

/// Split a paragraph into sentences (terminal punctuation followed by a
/// capitalized/quote opener or end-of-text, with closing quotes attached).
pub fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut sentences = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '.' | '!' | '?' | '…') {
            // attach closing quotes/brackets
            let mut j = i + 1;
            while j < chars.len() && matches!(chars[j], '"' | '”' | '\'' | ')' | ']') {
                j += 1;
            }
            // lookahead: end, or whitespace then uppercase/quote/digit
            let mut k = j;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            // Never split after a known abbreviation or a single capital
            // initial ("Dr. Smith", "J. R. R. Tolkien") even before a capital.
            let word_back: String = chars[start..i]
                .iter()
                .rev()
                .take_while(|c| c.is_alphabetic())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let no_split_after_abbrev = c == '.'
                && (word_back.len() == 1
                    && word_back.chars().next().is_some_and(|x| x.is_uppercase())
                    || matches!(
                        word_back.to_lowercase().as_str(),
                        "dr" | "mr" | "mrs" | "ms" | "prof" | "fig" | "eq" | "vs" | "st" | "approx"
                    ));
            let boundary = !no_split_after_abbrev
                && (k >= chars.len()
                    || (k > j
                        && (chars[k].is_uppercase()
                            || chars[k].is_ascii_digit()
                            || matches!(chars[k], '"' | '“' | '\''))));
            if boundary {
                let s: String = chars[start..j].iter().collect();
                let s = s.trim().to_string();
                if !s.is_empty() {
                    sentences.push(s);
                }
                start = k;
                i = k;
                continue;
            }
        }
        i += 1;
    }
    if start < chars.len() {
        let s: String = chars[start..].iter().collect::<String>().trim().to_string();
        if !s.is_empty() {
            sentences.push(s);
        }
    }
    sentences
}

/// Split one long sentence to ≤[`MAX_CHUNK_CHARS`] at commas/spaces.
fn split_long_sentence(sentence: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = sentence;
    while rest.chars().count() > MAX_CHUNK_CHARS {
        let head: String = rest.chars().take(MAX_CHUNK_CHARS).collect();
        let cut = head
            .rfind([',', ';', ' '])
            .map(|b| b + 1)
            .filter(|&b| b >= 40)
            .unwrap_or(MAX_CHUNK_CHARS);
        let (piece, tail) = rest.split_at(byte_index_for_char(rest, cut));
        out.push(piece.trim().to_string());
        rest = tail.trim_start();
    }
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

fn byte_index_for_char(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}

/// Chunk a sanitized paragraph into ≤250-char TTS chunks (§4.3).
/// Chunks never cross the input paragraph.
pub fn chunk_paragraph(text: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    for sentence in split_sentences(text) {
        for piece in split_long_sentence(&sentence) {
            if current.is_empty() {
                current = piece;
            } else if current.chars().count() + 1 + piece.chars().count() <= MAX_CHUNK_CHARS {
                current.push(' ');
                current.push_str(&piece);
            } else {
                chunks.push(std::mem::take(&mut current));
                current = piece;
            }
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> SanitizeOptions {
        SanitizeOptions {
            strip_citations: true,
            pronunciation: vec![],
        }
    }

    #[test]
    fn roman_only_after_context_words() {
        assert_eq!(
            sanitize_paragraph("Chapter IV begins. Part IX ends.", &opts()),
            "Chapter 4 begins. Part 9 ends."
        );
        assert_eq!(
            sanitize_paragraph("In World War IV fiction, IV stands.", &opts()),
            "In World War IV fiction, IV stands."
        );
        assert_eq!(
            sanitize_paragraph("Book XLII: The Sequel", &opts()),
            "Book 42: The Sequel"
        );
    }

    #[test]
    fn abbreviations_expand_before_splitting() {
        assert_eq!(
            sanitize_paragraph("Dr. Smith met Prof. Jones, e.g. at lunch.", &opts()),
            "Doctor Smith met Professor Jones, for example at lunch."
        );
        assert_eq!(
            sanitize_paragraph("Fig. 3 vs. Eq. 7, i.e. the result.", &opts()),
            "Figure 3 versus Equation 7, that is the result."
        );
        // Dr. not before a name stays (no false expansion)
        assert_eq!(
            sanitize_paragraph("The Dr. left.", &opts()),
            "The Dr. left."
        );
    }

    #[test]
    fn citations_stripped_only_when_citation_like() {
        assert_eq!(
            sanitize_paragraph("The claim [12] holds (Smith et al., 2020).", &opts()),
            "The claim holds."
        );
        assert_eq!(
            sanitize_paragraph("A [brief] aside (a normal parenthetical remark).", &opts()),
            "A [brief] aside (a normal parenthetical remark)."
        );
    }

    #[test]
    fn pronunciation_pairs_case_insensitive_with_boundaries() {
        let o = SanitizeOptions {
            strip_citations: false,
            pronunciation: vec![("Marta".into(), "Mar-tah".into())],
        };
        assert_eq!(
            sanitize_paragraph("marta left. MARTEN stayed.", &o),
            "Mar-tah left. MARTEN stayed."
        );
    }

    #[test]
    fn sentences_split_on_terminals_not_abbreviations() {
        let s = split_sentences("Dr. Smith arrived. He was tired! \"Really?\" she asked. Yes.");
        assert_eq!(s.len(), 4, "{s:?}");
        assert_eq!(s[0], "Dr. Smith arrived.");
        assert_eq!(s[2], "\"Really?\" she asked.");
        let s2 = split_sentences("It ended... then quiet. After that, dawn.");
        assert_eq!(s2[0], "It ended... then quiet.");
    }

    #[test]
    fn chunks_respect_250_and_preserve_words() {
        let long = format!(
            "{} and then more words follow here. {}",
            "word ".repeat(80),
            "Short end."
        );
        let chunks = chunk_paragraph(&long);
        assert!(chunks.len() >= 2);
        for c in &chunks {
            assert!(
                c.chars().count() <= MAX_CHUNK_CHARS,
                "chunk too long ({}): {c:.60}",
                c.chars().count()
            );
        }
        let joined_words: usize = chunks.iter().map(|c| c.split_whitespace().count()).sum();
        assert_eq!(joined_words, long.split_whitespace().count());
    }

    #[test]
    fn long_sentence_splits_at_comma() {
        let s = format!("{}, {}", "a ".repeat(90).trim(), "b ".repeat(90).trim());
        let pieces = split_long_sentence(&s);
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().all(|p| p.chars().count() <= MAX_CHUNK_CHARS));
    }
}
