//! PDF → [`CanonicalBook`] parser (architecture §4.1 + pitfalls Traps 1–3,
//! Sprint 4). Pure-Rust `lopdf`-based position-aware extraction (see
//! `docs/sprints/04-pdf.md` for the pdfium deviation rationale).
//!
//! Pipeline: pages in tree order → text fragments with (x, y, font size)
//! from the content stream → per-page column detection (Trap 1) → lines →
//! header/footer stripping → de-hyphenation against book vocabulary →
//! paragraph unwrapping → sections from outline/bookmarks (or Chapter
//! headings) → shared `kind` classification with the EPUB parser.

use crate::epub::{heading_is_chapter, warn, ParseReport};
use crate::model::{book_id_from_bytes, Block, CanonicalBook, Section, SectionKind, SourceFormat};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Cursor;
use std::path::Path;

#[derive(Debug)]
pub enum PdfError {
    Io(std::io::Error),
    Pdf(lopdf::Error),
    Invalid(String),
}

impl fmt::Display for PdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PdfError::Io(e) => write!(f, "io error: {e}"),
            PdfError::Pdf(e) => write!(f, "pdf error: {e}"),
            PdfError::Invalid(m) => write!(f, "invalid pdf: {m}"),
        }
    }
}
impl std::error::Error for PdfError {}
impl From<std::io::Error> for PdfError {
    fn from(e: std::io::Error) -> Self {
        PdfError::Io(e)
    }
}
impl From<lopdf::Error> for PdfError {
    fn from(e: lopdf::Error) -> Self {
        PdfError::Pdf(e)
    }
}

pub type Result<T> = std::result::Result<T, PdfError>;

// ---------------------------------------------------------------------------
// Object helpers
// ---------------------------------------------------------------------------

fn deref(doc: &lopdf::Document, obj: &lopdf::Object) -> Option<lopdf::Object> {
    match obj {
        lopdf::Object::Reference(id) => doc.get_object(*id).ok().cloned(),
        other => Some(other.clone()),
    }
}

fn dict_get(doc: &lopdf::Document, dict: &lopdf::Dictionary, key: &[u8]) -> Option<lopdf::Object> {
    dict.get(key).ok().and_then(|o| deref(doc, o))
}

fn as_f64(obj: &lopdf::Object) -> Option<f64> {
    match obj {
        lopdf::Object::Integer(i) => Some(*i as f64),
        lopdf::Object::Real(r) => Some(*r),
        _ => None,
    }
}

fn as_name(obj: &lopdf::Object) -> Option<String> {
    match obj {
        lopdf::Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

/// Decode a PDF text string (UTF-16BE with BOM, else WinAnsi-ish bytes).
fn decode_text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| ((c[0] as u16) << 8) | c[1] as u16)
            .collect();
        return String::from_utf16_lossy(&units);
    }
    bytes.iter().map(|&b| winansi_char(b)).collect()
}

fn string_bytes(obj: &lopdf::Object) -> Option<Vec<u8>> {
    match obj {
        // lopdf represents both literal and hex strings as Object::String
        lopdf::Object::String(b, _) => Some(b.clone()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Font decoding
// ---------------------------------------------------------------------------

fn winansi_char(b: u8) -> char {
    // Windows-1252 printable range for 0x80..=0x9F; Latin-1 elsewhere.
    const CP1252_HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match b {
        0x00..=0x1F => ' ',
        0x80..=0x9F => CP1252_HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

fn glyph_name_to_string(name: &str) -> String {
    match name {
        "space" => return " ".into(),
        "period" => return ".".into(),
        "comma" => return ",".into(),
        "hyphen" | "minus" => return "-".into(),
        "underscore" => return "_".into(),
        "quotesingle" | "quoteright" | "quoteleft" => return "'".into(),
        "quotedbl" | "quotedblleft" | "quotedblright" => return "\"".into(),
        "parenleft" => return "(".into(),
        "parenright" => return ")".into(),
        "bracketleft" => return "[".into(),
        "bracketright" => return "]".into(),
        "braceleft" => return "{".into(),
        "braceright" => return "}".into(),
        "slash" => return "/".into(),
        "backslash" => return "\\".into(),
        "colon" => return ":".into(),
        "semicolon" => return ";".into(),
        "question" => return "?".into(),
        "exclam" => return "!".into(),
        "at" => return "@".into(),
        "numbersign" => return "#".into(),
        "dollar" => return "$".into(),
        "percent" => return "%".into(),
        "ampersand" => return "&".into(),
        "asterisk" => return "*".into(),
        "plus" => return "+".into(),
        "equal" => return "=".into(),
        "less" => return "<".into(),
        "greater" => return ">".into(),
        "zero" => return "0".into(),
        "one" => return "1".into(),
        "two" => return "2".into(),
        "three" => return "3".into(),
        "four" => return "4".into(),
        "five" => return "5".into(),
        "six" => return "6".into(),
        "seven" => return "7".into(),
        "eight" => return "8".into(),
        "nine" => return "9".into(),
        "fi" => return "fi".into(),
        "fl" => return "fl".into(),
        "ffi" => return "ffi".into(),
        "ffl" => return "ffl".into(),
        "endash" => return "–".into(),
        "emdash" => return "—".into(),
        "bullet" => return "•".into(),
        "ellipsis" => return "…".into(),
        "ae" => return "æ".into(),
        "AE" => return "Æ".into(),
        "oe" => return "œ".into(),
        "OE" => return "Œ".into(),
        "ss" => return "ß".into(),
        _ => {}
    }
    if let Some(hex) = name.strip_prefix("uni").or_else(|| name.strip_prefix("u")) {
        if hex.len() >= 4 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            if let Ok(cp) = u32::from_str_radix(hex, 16) {
                if let Some(ch) = char::from_u32(cp) {
                    return ch.to_string();
                }
            }
        }
    }
    if name.len() == 1 {
        return name.to_string();
    }
    // Accented letters (Aacute, eacute, Uuml...): keep the base letter.
    let is_accent_suffix = |s: &str| {
        matches!(
            s,
            "acute" | "grave" | "circumflex" | "tilde" | "dieresis" | "ring" | "cedilla" | "macron"
        )
    };
    for cut in (1..name.len()).rev() {
        let (base, suffix) = name.split_at(cut);
        if base.len() == 1 && is_accent_suffix(suffix) {
            return base.to_string();
        }
    }
    String::new()
}

#[derive(Debug, Clone)]
struct FontInfo {
    cid: bool,
    /// Bytes per CID code (from the ToUnicode codespace; default 2).
    code_len: usize,
    /// simple-font byte -> text table (256 entries)
    simple: Vec<String>,
    /// CID code -> unicode text (ToUnicode)
    to_unicode: HashMap<u32, String>,
    /// Glyph widths in 1000-unit em, by byte code (simple) or CID code.
    /// Used for true advance/space detection on per-glyph streams.
    widths: HashMap<u32, f64>,
    /// Fallback width (CID /DW, else Courier 600 / generic 500).
    default_width: f64,
}

impl FontInfo {
    fn unit_width(&self, code: u32) -> f64 {
        self.widths
            .get(&code)
            .copied()
            .unwrap_or(self.default_width)
    }

    /// Total advance of `bytes` in text space (glyph space scaled by Tf):
    /// Σ(width/1000)·Tf. Used for cursor advance and line-join gap checks.
    fn advance(&self, bytes: &[u8], font_size: f64) -> f64 {
        let mut total = 0.0;
        if self.cid {
            let cl = self.code_len.max(1);
            for chunk in bytes.chunks(cl) {
                if chunk.len() < cl {
                    break;
                }
                let mut code: u32 = 0;
                for &b in chunk {
                    code = (code << 8) | b as u32;
                }
                total += self.unit_width(code);
            }
        } else {
            for &b in bytes {
                total += self.unit_width(b as u32);
            }
        }
        total / 1000.0 * font_size
    }
}

impl FontInfo {
    fn decode(&self, bytes: &[u8]) -> String {
        if self.cid {
            let mut out = String::new();
            let cl = self.code_len.max(1);
            for chunk in bytes.chunks(cl) {
                if chunk.len() < cl {
                    break;
                }
                let mut code: u32 = 0;
                for &b in chunk {
                    code = (code << 8) | b as u32;
                }
                if let Some(s) = self.to_unicode.get(&code) {
                    out.push_str(s);
                } else if let Some(ch) = char::from_u32(code) {
                    if !ch.is_control() {
                        out.push(ch);
                    }
                }
            }
            out
        } else {
            bytes
                .iter()
                .map(|&b| self.simple[b as usize].as_str())
                .collect()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum CmapTok {
    Hex(String),
    Word(String),
    LBracket,
    RBracket,
}

fn cmap_tokens(content: &str) -> Vec<CmapTok> {
    let bytes = content.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c == '<' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'<' {
                toks.push(CmapTok::Word("<<".into()));
                i += 2;
            } else if let Some(end) = content[i + 1..].find('>') {
                toks.push(CmapTok::Hex(content[i + 1..i + 1 + end].to_string()));
                i = i + 1 + end + 1;
            } else {
                break;
            }
        } else if c == '>' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
            toks.push(CmapTok::Word(">>".into()));
            i += 2;
        } else if c == '[' {
            toks.push(CmapTok::LBracket);
            i += 1;
        } else if c == ']' {
            toks.push(CmapTok::RBracket);
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else {
            let start = i;
            while i < bytes.len() {
                let ch = bytes[i] as char;
                if ch.is_whitespace() || matches!(ch, '<' | '>' | '[' | ']') {
                    break;
                }
                i += 1;
            }
            toks.push(CmapTok::Word(content[start..i].to_string()));
        }
    }
    toks
}

fn dst_units(hex: &str) -> Vec<u16> {
    if hex.len() >= 4 && hex.len().is_multiple_of(4) {
        (0..hex.len())
            .step_by(4)
            .filter_map(|i| u16::from_str_radix(&hex[i..i + 4], 16).ok())
            .collect()
    } else if let Ok(cp) = u32::from_str_radix(hex, 16) {
        vec![cp as u16]
    } else {
        Vec::new()
    }
}

fn dst_string(hex: &str) -> String {
    String::from_utf16_lossy(&dst_units(hex))
}

/// Parse a ToUnicode CMap: bfchar pairs and bfrange entries (both the
/// sequential `<lo> <hi> <dst>` form AND the array form
/// `<lo> <hi> [<d1> <d2> ...]`, which real-world subset fonts commonly use).
/// Returns (map, code_len_bytes).
fn parse_cmap(content: &str) -> (HashMap<u32, String>, usize) {
    let toks = cmap_tokens(content);
    let mut code_len = 2usize;
    // codespace: first hex after begincodespacerange determines code length
    for (i, t) in toks.iter().enumerate() {
        if *t == CmapTok::Word("begincodespacerange".into()) {
            if let Some(CmapTok::Hex(h)) = toks.get(i + 1) {
                code_len = h.len().div_ceil(2);
            }
            break;
        }
    }
    let mut map: HashMap<u32, String> = HashMap::new();
    let hex_code = |h: &str| u32::from_str_radix(h, 16).ok();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            CmapTok::Word(w) if w == "beginbfchar" => {
                i += 1;
                let mut pending: Option<String> = None;
                while i < toks.len() && toks[i] != CmapTok::Word("endbfchar".into()) {
                    if let CmapTok::Hex(h) = &toks[i] {
                        match pending.take() {
                            None => pending = Some(h.clone()),
                            Some(src) => {
                                if let Some(code) = hex_code(&src) {
                                    map.insert(code, dst_string(h));
                                }
                            }
                        }
                    }
                    i += 1;
                }
            }
            CmapTok::Word(w) if w == "beginbfrange" => {
                i += 1;
                while i < toks.len() && toks[i] != CmapTok::Word("endbfrange".into()) {
                    let lo = match toks.get(i) {
                        Some(CmapTok::Hex(h)) => hex_code(h),
                        _ => None,
                    };
                    let hi = match toks.get(i + 1) {
                        Some(CmapTok::Hex(h)) => hex_code(h),
                        _ => None,
                    };
                    let (Some(lo), Some(hi)) = (lo, hi) else {
                        i += 1;
                        continue;
                    };
                    i += 2;
                    match toks.get(i) {
                        Some(CmapTok::LBracket) => {
                            i += 1;
                            let mut code = lo;
                            while i < toks.len() && toks[i] != CmapTok::RBracket {
                                if let CmapTok::Hex(h) = &toks[i] {
                                    map.insert(code, dst_string(h));
                                    code += 1;
                                }
                                i += 1;
                            }
                            i += 1; // skip ]
                        }
                        Some(CmapTok::Hex(dst)) => {
                            let base_units = dst_units(dst);
                            if let Some(last) = base_units.last() {
                                for code in lo..=hi {
                                    let mut units = base_units.clone();
                                    let v = (*last as u32).checked_add(code - lo);
                                    if let Some(v) = v {
                                        if v <= 0xFFFF {
                                            *units.last_mut().unwrap() = v as u16;
                                            map.insert(code, String::from_utf16_lossy(&units));
                                        }
                                    }
                                }
                            }
                            i += 1;
                        }
                        _ => {
                            i += 1;
                        }
                    }
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    (map, code_len.max(1))
}

fn encoding_differences(
    doc: &lopdf::Document,
    font_dict: &lopdf::Dictionary,
) -> Option<Vec<lopdf::Object>> {
    let enc = dict_get(doc, font_dict, b"Encoding")?;
    let lopdf::Object::Dictionary(enc_dict) = &enc else {
        return None;
    };
    match dict_get(doc, enc_dict, b"Differences") {
        Some(lopdf::Object::Array(diffs)) => Some(diffs),
        _ => None,
    }
}

/// CID glyph widths: descendant /DW default + /W array entries
/// (`[c [w...]]` sequential and `[cfirst clast w]` range forms).
fn cid_widths(doc: &lopdf::Document, font_dict: &lopdf::Dictionary) -> (HashMap<u32, f64>, f64) {
    let mut widths: HashMap<u32, f64> = HashMap::new();
    let mut default_width = 1000.0f64;
    let descendant = dict_get(doc, font_dict, b"DescendantFonts")
        .and_then(|o| match o {
            lopdf::Object::Array(a) => a.first().and_then(|f| deref(doc, f)),
            other => Some(other),
        })
        .and_then(|o| match o {
            lopdf::Object::Dictionary(d) => Some(d),
            _ => None,
        });
    let Some(desc) = descendant else {
        return (widths, default_width);
    };
    if let Some(dw) = dict_get(doc, &desc, b"DW").and_then(|o| as_f64(&o)) {
        default_width = dw;
    }
    if let Some(lopdf::Object::Array(warr)) = dict_get(doc, &desc, b"W") {
        let nums: Vec<Option<f64>> = warr
            .iter()
            .map(|o| match o {
                lopdf::Object::Array(_) => None,
                _ => as_f64(o),
            })
            .collect();
        let mut i = 0;
        while i < warr.len() {
            let Some(c0) = nums.get(i).copied().flatten() else {
                i += 1;
                continue;
            };
            match warr.get(i + 1) {
                Some(lopdf::Object::Array(ws)) => {
                    for (k, wobj) in ws.iter().enumerate() {
                        if let Some(w) = as_f64(wobj) {
                            widths.insert(c0 as u32 + k as u32, w);
                        }
                    }
                    i += 2;
                }
                Some(next) => {
                    if let (Some(c1), Some(w)) = (as_f64(next), warr.get(i + 2).and_then(as_f64)) {
                        for code in c0 as u32..=c1 as u32 {
                            widths.insert(code, w);
                        }
                        i += 3;
                    } else {
                        i += 1;
                    }
                }
                None => break,
            }
        }
    }
    (widths, default_width)
}

/// Simple-font glyph widths: /FirstChar + /Widths; Courier's fixed 600
/// default otherwise 500 (standard-14 fonts without /Widths).
fn simple_widths(font_dict: &lopdf::Dictionary, base_font: &str) -> (HashMap<u32, f64>, f64) {
    let default_width = if base_font.contains("Courier") {
        600.0
    } else {
        500.0
    };
    let mut widths: HashMap<u32, f64> = HashMap::new();
    let first = font_dict
        .get(b"FirstChar")
        .ok()
        .and_then(|o| match o {
            lopdf::Object::Integer(n) => Some(*n as u32),
            _ => None,
        })
        .unwrap_or(0);
    if let Ok(lopdf::Object::Array(arr)) = font_dict.get(b"Widths") {
        for (i, o) in arr.iter().enumerate() {
            if let Some(w) = as_f64(o) {
                widths.insert(first + i as u32, w);
            }
        }
    }
    (widths, default_width)
}

fn build_font(doc: &lopdf::Document, font_dict: &lopdf::Dictionary) -> FontInfo {
    let subtype = dict_get(doc, font_dict, b"Subtype")
        .and_then(|o| as_name(&o))
        .unwrap_or_default();
    if subtype == "Type0" {
        let (to_unicode, code_len) = match dict_get(doc, font_dict, b"ToUnicode") {
            Some(lopdf::Object::Stream(s)) => {
                let text = s
                    .decompressed_content()
                    .map(|c| String::from_utf8_lossy(&c).into_owned())
                    .unwrap_or_default();
                parse_cmap(&text)
            }
            _ => (HashMap::new(), 2),
        };
        let (widths, default_width) = cid_widths(doc, font_dict);
        return FontInfo {
            cid: true,
            code_len,
            simple: Vec::new(),
            to_unicode,
            widths,
            default_width,
        };
    }
    // Simple font: WinAnsi default table, then Differences overrides.
    let mut table: Vec<String> = (0u8..=255).map(|b| winansi_char(b).to_string()).collect();
    if let Some(diffs) = encoding_differences(doc, font_dict) {
        let mut code: i32 = 0;
        for item in &diffs {
            match item {
                lopdf::Object::Integer(n) => code = *n as i32,
                lopdf::Object::Name(n) => {
                    if (0..256).contains(&code) {
                        table[code as usize] = glyph_name_to_string(&String::from_utf8_lossy(n));
                    }
                    code += 1;
                }
                _ => {}
            }
        }
    }
    let base_font = dict_get(doc, font_dict, b"BaseFont")
        .and_then(|o| as_name(&o))
        .unwrap_or_default();
    let (widths, default_width) = simple_widths(font_dict, &base_font);
    FontInfo {
        cid: false,
        code_len: 2,
        simple: table,
        to_unicode: HashMap::new(),
        widths,
        default_width,
    }
}

// ---------------------------------------------------------------------------
// Page extraction
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Frag {
    x: f64,
    y: f64,
    size: f64,
    /// Rendered width in user units (sum of glyph widths) — for gap checks.
    width: f64,
    text: String,
}

#[derive(Debug, Clone)]
struct Line {
    text: String,
    x: f64,
    col_left: f64,
    y: f64,
    size: f64,
    col: u8,
    page: usize,
}

fn inherited_object(
    doc: &lopdf::Document,
    page_dict: &lopdf::Dictionary,
    key: &[u8],
) -> Option<lopdf::Object> {
    let mut cur: Option<lopdf::Dictionary> = Some(page_dict.clone());
    let mut hops = 0;
    while let Some(dict) = cur {
        if let Ok(obj) = dict.get(key) {
            if let Some(o) = deref(doc, obj) {
                return Some(o);
            }
        }
        cur = dict
            .get(b"Parent")
            .ok()
            .and_then(|o| deref(doc, o))
            .and_then(|o| match o {
                lopdf::Object::Dictionary(d) => Some(d),
                _ => None,
            });
        hops += 1;
        if hops > 20 {
            break;
        }
    }
    None
}

fn stream_content(doc: &lopdf::Document, obj: &lopdf::Object) -> Vec<u8> {
    match obj {
        lopdf::Object::Stream(s) => s.decompressed_content().unwrap_or_default(),
        lopdf::Object::Array(arr) => {
            let mut out = Vec::new();
            for item in arr {
                if let Some(resolved) = deref(doc, item) {
                    out.extend(stream_content(doc, &resolved));
                    out.push(b'\n');
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn page_fonts(doc: &lopdf::Document, page_dict: &lopdf::Dictionary) -> HashMap<String, FontInfo> {
    let mut fonts: HashMap<String, FontInfo> = HashMap::new();
    let Some(resources) = inherited_object(doc, page_dict, b"Resources") else {
        return fonts;
    };
    let lopdf::Object::Dictionary(res) = &resources else {
        return fonts;
    };
    let Some(fonts_obj) = dict_get(doc, res, b"Font") else {
        return fonts;
    };
    let lopdf::Object::Dictionary(font_dict) = &fonts_obj else {
        return fonts;
    };
    for (name, fobj) in font_dict.iter() {
        if let Some(lopdf::Object::Dictionary(fd)) = deref(doc, fobj) {
            fonts.insert(
                String::from_utf8_lossy(name).into_owned(),
                build_font(doc, &fd),
            );
        }
    }
    fonts
}

fn extract_fragments(
    doc: &lopdf::Document,
    page_dict: &lopdf::Dictionary,
) -> (Vec<Frag>, (f64, f64)) {
    // MediaBox [x0 y0 x1 y1]
    let (mut width, mut _height) = (612.0f64, 792.0f64);
    if let Some(lopdf::Object::Array(mb)) = inherited_object(doc, page_dict, b"MediaBox") {
        let vals: Vec<f64> = mb.iter().filter_map(as_f64).collect();
        if vals.len() == 4 {
            width = (vals[2] - vals[0]).abs();
            _height = (vals[3] - vals[1]).abs();
        }
    }
    // Fonts
    let fonts: HashMap<String, FontInfo> = page_fonts(doc, page_dict);
    let default_font = FontInfo {
        cid: false,
        code_len: 2,
        simple: (0u8..=255).map(|b| winansi_char(b).to_string()).collect(),
        to_unicode: HashMap::new(),
        widths: HashMap::new(),
        default_width: 500.0,
    };

    let content_bytes = inherited_object(doc, page_dict, b"Contents")
        .map(|o| stream_content(doc, &o))
        .unwrap_or_default();
    let Ok(content) = lopdf::content::Content::decode(&content_bytes) else {
        return (Vec::new(), (width, _height));
    };

    let mut frags: Vec<Frag> = Vec::new();
    let (mut cur_font, mut cur_size) = (String::new(), 12.0f64);
    let (mut line_x, mut line_y) = (0.0f64, 0.0f64);
    let (mut cur_x, mut cur_y) = (0.0f64, 0.0f64);
    let mut leading = 14.0f64;
    // Tm may carry the font scale (a/d) with Tf size 1 — effective size and
    // Td/T* offsets must be scaled by it (textbook PDFs do this).
    let (mut tm_sx, mut tm_sy) = (1.0f64, 1.0f64);
    let eff_size = |cur_size: f64, sx: f64, sy: f64| cur_size * (sx.abs() + sy.abs()) / 2.0;
    // CTM [a b c d e f] + q/Q stack. Real-world PDFs wrap text in cm scale/
    // flip transforms (e.g. ".24 0 0 -.24 0 792 cm" then a nested 3.125
    // scale): positions/sizes are only meaningful in user space, so every
    // fragment is mapped through the CTM before heuristics see it.
    let mut ctm: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut ctm_stack: Vec<[f64; 6]> = Vec::new();
    let mat_mul = |m: [f64; 6], c: [f64; 6]| -> [f64; 6] {
        // PDF concatenation: result = m × c (apply m first, then c)
        [
            m[0] * c[0] + m[1] * c[2],
            m[0] * c[1] + m[1] * c[3],
            m[2] * c[0] + m[3] * c[2],
            m[2] * c[1] + m[3] * c[3],
            m[4] * c[0] + m[5] * c[2] + c[4],
            m[4] * c[1] + m[5] * c[3] + c[5],
        ]
    };
    let apply_ctm = |ctm: &[f64; 6], x: f64, y: f64| {
        (
            ctm[0] * x + ctm[2] * y + ctm[4],
            ctm[1] * x + ctm[3] * y + ctm[5],
        )
    };

    for op in &content.operations {
        match op.operator.as_str() {
            "cm" => {
                if op.operands.len() >= 6 {
                    let v: Vec<f64> = op.operands[..6].iter().filter_map(as_f64).collect();
                    if v.len() == 6 {
                        let m: [f64; 6] = [v[0], v[1], v[2], v[3], v[4], v[5]];
                        ctm = mat_mul(m, ctm);
                    }
                }
            }
            "q" => ctm_stack.push(ctm),
            "Q" => {
                if let Some(prev) = ctm_stack.pop() {
                    ctm = prev;
                }
            }
            "BT" => {
                line_x = 0.0;
                line_y = 0.0;
                cur_x = 0.0;
                cur_y = 0.0;
            }
            "Tf" => {
                if let Some(name) = op.operands.first().and_then(as_name) {
                    cur_font = name;
                }
                if let Some(s) = op.operands.get(1).and_then(as_f64) {
                    cur_size = s;
                }
            }
            "Tm" => {
                if op.operands.len() >= 6 {
                    if let Some(a) = op.operands[0].as_f64_opt() {
                        if a != 0.0 {
                            tm_sx = a;
                        }
                    }
                    if let Some(d) = op.operands[3].as_f64_opt() {
                        if d != 0.0 {
                            tm_sy = d;
                        }
                    }
                    if let (Some(e), Some(f)) =
                        (op.operands[4].as_f64_opt(), op.operands[5].as_f64_opt())
                    {
                        line_x = e;
                        line_y = f;
                        cur_x = e;
                        cur_y = f;
                    }
                }
            }
            "Td" | "TD" => {
                if op.operands.len() >= 2 {
                    if let (Some(tx), Some(ty)) =
                        (op.operands[0].as_f64_opt(), op.operands[1].as_f64_opt())
                    {
                        line_x += tx * tm_sx;
                        line_y += ty * tm_sy;
                        cur_x = line_x;
                        cur_y = line_y;
                    }
                }
            }
            "TL" => {
                if let Some(v) = op.operands.first().and_then(as_f64) {
                    leading = v;
                }
            }
            "T*" => {
                line_y -= leading * tm_sy;
                cur_x = line_x;
                cur_y = line_y;
            }
            "Tj" | "'" | "\"" => {
                if op.operator != "Tj" {
                    line_y -= leading * tm_sy;
                    cur_x = line_x;
                    cur_y = line_y;
                }
                if let Some(bytes) = op.operands.last().and_then(string_bytes) {
                    let font = fonts.get(&cur_font).unwrap_or(&default_font);
                    let text = font.decode(&bytes);
                    if !text.is_empty() {
                        let ctm_sx = (ctm[0] * ctm[0] + ctm[1] * ctm[1]).sqrt();
                        let ctm_sy = (ctm[2] * ctm[2] + ctm[3] * ctm[3]).sqrt();
                        let es = eff_size(cur_size, tm_sx, tm_sy) * (ctm_sx + ctm_sy) / 2.0;
                        let (ux, uy) = apply_ctm(&ctm, cur_x, cur_y);
                        let adv_text = font.advance(&bytes, cur_size);
                        let width_user = adv_text * tm_sx.abs() * ctm_sx;
                        frags.push(Frag {
                            x: ux,
                            y: uy,
                            size: es,
                            width: width_user,
                            text,
                        });
                        cur_x += adv_text * tm_sx;
                    }
                }
            }
            "TJ" => {
                if let Some(lopdf::Object::Array(parts)) = op.operands.first() {
                    let font = fonts.get(&cur_font).unwrap_or(&default_font);
                    let mut text = String::new();
                    let mut adv_text = 0.0f64;
                    for part in parts {
                        match part {
                            lopdf::Object::String(b, _) => {
                                text.push_str(&font.decode(b));
                                adv_text += font.advance(b, cur_size);
                            }
                            lopdf::Object::Integer(adj) => {
                                adv_text -= *adj as f64 / 1000.0 * cur_size;
                                if *adj < -200 {
                                    text.push(' ');
                                }
                            }
                            lopdf::Object::Real(adj) => {
                                adv_text -= *adj / 1000.0 * cur_size;
                                if *adj < -200.0 {
                                    text.push(' ');
                                }
                            }
                            _ => {}
                        }
                    }
                    if !text.is_empty() {
                        let ctm_sx = (ctm[0] * ctm[0] + ctm[1] * ctm[1]).sqrt();
                        let ctm_sy = (ctm[2] * ctm[2] + ctm[3] * ctm[3]).sqrt();
                        let es = eff_size(cur_size, tm_sx, tm_sy) * (ctm_sx + ctm_sy) / 2.0;
                        let (ux, uy) = apply_ctm(&ctm, cur_x, cur_y);
                        let width_user = adv_text * tm_sx.abs() * ctm_sx;
                        frags.push(Frag {
                            x: ux,
                            y: uy,
                            size: es,
                            width: width_user,
                            text: text.clone(),
                        });
                        cur_x += adv_text * tm_sx;
                    }
                }
            }
            _ => {}
        }
    }
    (frags, (width, _height))
}

trait AsF64Opt {
    fn as_f64_opt(&self) -> Option<f64>;
}
impl AsF64Opt for lopdf::Object {
    fn as_f64_opt(&self) -> Option<f64> {
        as_f64(self)
    }
}

/// Group fragments into lines with Trap-1 column ordering.
fn fragments_to_lines(frags: Vec<Frag>, width: f64, page_idx: usize) -> Vec<Line> {
    // NOTE: whitespace-only fragments are kept: per-glyph streams (e.g. the
    // Hot Zone PDF) encode word spaces as their own glyph fragments, and
    // trimming them here was deleting every word boundary.
    if frags.is_empty() {
        return Vec::new();
    }
    // Two-column detection via a genuine gutter: the widest empty vertical
    // band in the page's middle region that no fragment crosses. (Counting
    // frags left/right of midline false-positives on ordinary single-column
    // text, which spans both halves — the Hot Zone opener bug.)
    let gutter: Option<(f64, f64)> = {
        let mut intervals: Vec<(f64, f64)> = frags
            .iter()
            .map(|f| (f.x, f.x + f.width.max(0.0)))
            .collect();
        intervals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut best: Option<(f64, f64)> = None;
        let mut max_end = f64::MIN;
        for &(sx, ex) in &intervals {
            if sx > max_end && max_end != f64::MIN {
                let (g0, g1) = (max_end, sx);
                if g0 >= 0.25 * width
                    && g1 <= 0.78 * width
                    && (g1 - g0) >= (0.02 * width).max(12.0)
                    && best.is_none_or(|(bg0, bg1)| g1 - g0 > bg1 - bg0)
                {
                    best = Some((g0, g1));
                }
            }
            if ex > max_end {
                max_end = ex;
            }
        }
        best.filter(|(g0, g1)| {
            let total = frags.len();
            let left = frags.iter().filter(|f| f.x + f.width <= *g0 + 0.01).count();
            let right = frags.iter().filter(|f| f.x >= *g1 - 0.01).count();
            total >= 6
                && left >= 3
                && right >= 3
                && (left as f64) >= 0.15 * total as f64
                && (right as f64) >= 0.15 * total as f64
        })
    };

    let col_of = |f: &Frag| -> u8 {
        match gutter {
            Some((_, g1)) if f.x >= g1 - 0.01 => 1,
            _ => 0,
        }
    };
    let col_left: [f64; 2] = {
        let mut v = [f64::INFINITY, f64::INFINITY];
        for f in &frags {
            let c = col_of(f) as usize;
            if f.x < v[c] {
                v[c] = f.x;
            }
        }
        v
    };

    let mut sorted = frags;
    sorted.sort_by(|a, b| {
        col_of(a)
            .cmp(&col_of(b))
            .then(b.y.partial_cmp(&a.y).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });

    // Partition sorted frags into line groups, then render each group.
    // A new group starts on column change, baseline jump, OR a large
    // horizontal gap (side-by-side blocks sharing a baseline must not
    // interleave into one line).
    let mut groups: Vec<(u8, f64, Vec<Frag>)> = Vec::new();
    for f in sorted {
        let c = col_of(&f);
        // Whitespace-only glyphs attach to the previous group (same column)
        // only when they sit on that group's baseline: the same PDF also
        // emits stray space glyphs at other y positions, and attaching those
        // steals spaces into the middle of words ("permis s ion.").
        if f.text.trim().is_empty() {
            if let Some(last) = groups.last_mut() {
                let group_size = last.2.iter().map(|g| g.size).fold(0.0f64, f64::max);
                if last.0 == c && (f.y - last.1).abs() <= (group_size.max(f.size) * 0.35).max(2.0) {
                    last.2.push(f);
                    continue;
                }
            }
        }
        let same_line = groups.last().is_some_and(|(gc, gy, gfrags)| {
            if *gc != c || (f.y - gy).abs() > (f.size * 0.35).max(2.0) {
                return false;
            }
            match gfrags.last() {
                Some(last_f) => {
                    let prev_end =
                        last_f.x + last_f.text.chars().count() as f64 * last_f.size * 0.5;
                    f.x - prev_end <= f.size * 2.2
                }
                None => true,
            }
        });
        if same_line {
            groups.last_mut().expect("group exists").2.push(f);
        } else {
            groups.push((c, f.y, vec![f]));
        }
    }

    let mut lines: Vec<Line> = Vec::new();
    for (col, gy, mut group) in groups {
        group.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
        let size = group.iter().map(|f| f.size).fold(0.0f64, f64::max);
        // Joining uses each fragment's true rendered width (from font
        // metrics): a word space is a gap beyond the previous glyph's real
        // advance. Space glyphs (per-glyph streams) also force a boundary.
        let mut text = String::new();
        let mut prev_end = f64::MIN;
        let mut pending_space = false;
        for f in group.iter() {
            let trimmed = f.text.trim();
            if trimmed.is_empty() {
                // space glyph (or whitespace-only fragment): word boundary
                pending_space = true;
                continue;
            }
            if !text.is_empty() {
                let need_space = pending_space
                    || f.text.starts_with(char::is_whitespace)
                    || (f.x - prev_end) > size * 0.18;
                if need_space {
                    text.push(' ');
                }
            }
            text.push_str(trimmed);
            pending_space = f.text.ends_with(char::is_whitespace);
            prev_end = f.x + f.width;
        }
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            lines.push(Line {
                x: group.first().map(|f| f.x).unwrap_or(0.0),
                col_left: col_left[col as usize],
                y: gy,
                size,
                col,
                text,
                page: page_idx,
            });
        }
    }
    lines
}

// ---------------------------------------------------------------------------
// Cleanup heuristics
// ---------------------------------------------------------------------------

fn normalize_for_match(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect::<Vec<_>>()
        .into_iter()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Typographic punctuation that appears in ordinary prose and must not count
/// as equation symbols (curly quotes/apostrophes on dialogue lines used to
/// push short all-caps speech over the old 30% threshold).
fn is_prose_punctuation(c: char) -> bool {
    matches!(
        c,
        '"' | '\''
            | '“'
            | '”'
            | '‘'
            | '’'
            | '.'
            | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '—'
            | '–'
            | '-'
            | '…'
            | '•'
            | '·'
            | '&'
            | '/'
            | '\\'
    )
}

fn symbol_heavy(text: &str) -> bool {
    let nonspace: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if nonspace.len() < 3 {
        return false;
    }
    let math = nonspace
        .iter()
        .filter(|c| !c.is_alphanumeric() && !is_prose_punctuation(**c))
        .count();
    math >= 2 && math as f64 / nonspace.len() as f64 > 0.30
}

/// A line made only of scene-break ornaments (`* * *`, `• • •`, `---`).
fn is_scene_break(text: &str) -> bool {
    let markers: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    markers.len() >= 3
        && markers
            .iter()
            .all(|c| matches!(c, '*' | '•' | '·' | '~' | '#' | '-'))
}

fn numeric_heavy(text: &str) -> bool {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return false;
    }
    let num = chars.iter().filter(|c| c.is_ascii_digit()).count();
    num as f64 / chars.len() as f64 > 0.70
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

fn ends_terminal(s: &str) -> bool {
    s.trim_end().ends_with(['.', '!', '?', '…', '”', '"', ')'])
}

// ---------------------------------------------------------------------------
// Book assembly
// ---------------------------------------------------------------------------

enum RawBlock {
    Para(String),
    Sub(String),
    Break,
}

pub fn parse_pdf_path(path: &Path) -> Result<(CanonicalBook, ParseReport)> {
    let bytes = std::fs::read(path)?;
    parse_pdf_bytes(&bytes)
}

pub fn parse_pdf_bytes(bytes: &[u8]) -> Result<(CanonicalBook, ParseReport)> {
    let mut report = ParseReport::default();
    let doc = lopdf::Document::load_from(Cursor::new(bytes)).map_err(|e| {
        let msg = e.to_string().to_lowercase();
        if msg.contains("password") || msg.contains("encrypt") {
            PdfError::Invalid(
                "PDF is encrypted/password-protected; encrypted PDFs are not supported".into(),
            )
        } else {
            PdfError::Pdf(e)
        }
    })?;
    if doc.trailer.get(b"Encrypt").is_ok() {
        return Err(PdfError::Invalid(
            "PDF is encrypted/password-protected; encrypted PDFs are not supported".into(),
        ));
    }

    let pages_map = doc.get_pages(); // 1-based page number → ObjectId
    let page_numbers: Vec<u32> = pages_map.keys().copied().collect();
    if page_numbers.is_empty() {
        return Err(PdfError::Invalid("PDF has no pages".into()));
    }

    // Metadata title (Info dict).
    let meta_title = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| deref(&doc, o))
        .and_then(|o| match o {
            lopdf::Object::Dictionary(d) => d.get(b"Title").ok().and_then(|t| deref(&doc, t)),
            _ => None,
        })
        .and_then(|t| string_bytes(&t))
        .map(|b| decode_text_string(&b))
        .filter(|s| !s.trim().is_empty());

    // Outline (bookmarks) via lopdf's toc support.
    let (outline, toc_total): (Vec<(usize, String)>, usize) = match doc.get_toc() {
        Ok(toc) if !toc.toc.is_empty() => {
            let total = toc.toc.len();
            let min_level = toc.toc.iter().map(|t| t.level).min().unwrap_or(1);
            let mut v: Vec<(usize, String)> = toc
                .toc
                .iter()
                .filter(|t| t.level == min_level && t.page >= 1)
                .map(|t| (t.page - 1, t.title.trim().to_string()))
                .filter(|(_, title)| !title.is_empty())
                .collect();
            v.sort_by_key(|(p, _)| *p);
            v.dedup_by_key(|(p, _)| *p);
            (v, total)
        }
        _ => (Vec::new(), 0),
    };

    // Per-page lines.
    let mut pages_lines: Vec<Vec<Line>> = Vec::with_capacity(page_numbers.len());
    for (idx, pageno) in page_numbers.iter().enumerate() {
        let page_id = pages_map[pageno];
        let page_dict = match doc.get_object(page_id) {
            Ok(lopdf::Object::Dictionary(d)) => d.clone(),
            _ => {
                pages_lines.push(Vec::new());
                continue;
            }
        };
        let (frags, (width, _)) = extract_fragments(&doc, &page_dict);
        pages_lines.push(fragments_to_lines(frags, width, idx));
    }

    // Scanned-image detection (Trap 3).
    let total_chars: usize = pages_lines
        .iter()
        .flat_map(|p| p.iter())
        .map(|l| l.text.chars().count())
        .sum();
    let n_pages = pages_lines.len().max(1);
    if total_chars / n_pages < 50 {
        warn(
            &mut report,
            format!(
                "This PDF appears to be a scanned image without selectable text ({} chars/page).",
                total_chars / n_pages
            ),
        );
        let title = meta_title.unwrap_or_else(|| "Untitled".into());
        return Ok((
            CanonicalBook {
                book_id: book_id_from_bytes(bytes),
                title,
                author: None,
                source_format: SourceFormat::Pdf,
                detected_mood: "neutral_warm".into(),
                sections: Vec::new(),
            },
            report,
        ));
    }

    // Skip >70%-numeric pages (tables/equations dumps, §4.1 noise filtering).
    let mut skipped_pages: HashSet<usize> = HashSet::new();
    for (i, lines) in pages_lines.iter().enumerate() {
        let joined: String = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if lines.len() >= 5 && numeric_heavy(&joined) {
            skipped_pages.insert(i);
        }
    }
    if !skipped_pages.is_empty() {
        warn(
            &mut report,
            format!("skipped {} mostly-numeric page(s)", skipped_pages.len()),
        );
    }

    // Header/footer stripping: zone-normalized repeats on >60% of pages.
    {
        let active: Vec<usize> = (0..pages_lines.len())
            .filter(|i| !skipped_pages.contains(i))
            .collect();
        let n = active.len();
        if n >= 3 {
            let mut counts: HashMap<String, usize> = HashMap::new();
            for &pi in &active {
                let lines = &pages_lines[pi];
                let mut zones: Vec<String> = Vec::new();
                if !lines.is_empty() {
                    zones.push(lines[0].text.clone());
                }
                if lines.len() > 1 {
                    zones.push(lines[1].text.clone());
                }
                if lines.len() > 2 {
                    zones.push(lines[lines.len() - 1].text.clone());
                }
                if lines.len() > 3 {
                    zones.push(lines[lines.len() - 2].text.clone());
                }
                let uniq: HashSet<String> = zones.iter().map(|z| normalize_for_match(z)).collect();
                for z in uniq {
                    *counts.entry(z).or_insert(0) += 1;
                }
            }
            let strip: HashSet<String> = counts
                .into_iter()
                .filter(|(_, c)| *c as f64 > 0.6 * n as f64)
                .map(|(k, _)| k)
                .collect();
            if !strip.is_empty() {
                for &pi in &active {
                    let lines = &mut pages_lines[pi];
                    let len = lines.len();
                    let mut drop_idx: HashSet<usize> = HashSet::new();
                    for zi in [0usize, 1, len.saturating_sub(1), len.saturating_sub(2)] {
                        if zi < len && strip.contains(&normalize_for_match(&lines[zi].text)) {
                            drop_idx.insert(zi);
                        }
                    }
                    let mut kept: Vec<Line> = Vec::with_capacity(len);
                    for (i, l) in lines.drain(..).enumerate() {
                        if !drop_idx.contains(&i) {
                            kept.push(l);
                        }
                    }
                    *lines = kept;
                }
            }
        }
    }

    // Word-accounting baseline for the post-assembly integrity check.
    let clean_words: usize = pages_lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !skipped_pages.contains(i))
        .flat_map(|(_, lines)| lines.iter())
        .map(|l| l.text.split_whitespace().count())
        .sum();

    // Vocabulary for de-hyphenation (words appearing whole, elsewhere).
    let vocab: HashSet<String> = pages_lines
        .iter()
        .flat_map(|p| p.iter())
        .flat_map(|l| {
            l.text
                .to_lowercase()
                .split(|c: char| !c.is_alphabetic())
                .filter(|w| w.len() >= 3)
                .map(|w| w.to_string())
                .collect::<Vec<_>>()
        })
        .collect();

    let all_lines: Vec<&Line> = pages_lines.iter().flat_map(|p| p.iter()).collect();
    let median_size = median(all_lines.iter().map(|l| l.size).collect());
    let median_len = median(
        all_lines
            .iter()
            .map(|l| l.text.chars().count() as f64)
            .collect(),
    );

    // Chapter starts: outline/bookmarks always win; when the outline only
    // covers broad parts (sparse TOC, e.g. Part One..Four with no chapter
    // bookmarks), also detect large-font chapter headings in the body.
    let outline_at_page: HashMap<usize, String> = outline
        .iter()
        .filter(|(p, _)| *p < pages_lines.len())
        .cloned()
        .collect();
    let pages_n = pages_lines.len().max(1);
    let sparse_outline = !outline.is_empty() && (toc_total as f64) / (pages_n as f64) < 0.12;
    // Body anchor = first chapter-like outline entry that actually points at
    // a page with text. Guards against front-matter display type and bogus
    // outline destinations on empty pages.
    let body_anchor: Option<usize> = if sparse_outline {
        outline
            .iter()
            .find(|(p, title)| {
                heading_is_chapter(title) && pages_lines.get(*p).is_some_and(|ls| !ls.is_empty())
            })
            .map(|(p, _)| *p)
    } else {
        None
    };
    let hybrid_font_headings = !outline.is_empty() && body_anchor.is_some();
    let scan_font_headings = outline.is_empty() || hybrid_font_headings;

    // (page, line_idx) -> (heading, lines to consume as the heading)
    let mut font_starts: HashMap<(usize, usize), (String, usize)> = HashMap::new();
    if scan_font_headings {
        let big_threshold = median_size * 1.35;
        let short_title = |t: &str| {
            let n = t.trim().chars().count();
            (2..=90).contains(&n) && !t.trim_end().ends_with('.')
        };
        for (pi, lines) in pages_lines.iter().enumerate() {
            if skipped_pages.contains(&pi) || lines.is_empty() {
                continue;
            }
            if hybrid_font_headings
                && (pi < body_anchor.unwrap() || outline_at_page.contains_key(&pi))
            {
                continue;
            }
            let mut li = 0usize;
            while li < lines.len() {
                if hybrid_font_headings && li > 0 {
                    break; // chapters start at the top of a page
                }
                let line = &lines[li];
                let big = median_size > 0.0 && line.size >= big_threshold;
                let is_candidate = if hybrid_font_headings {
                    big && short_title(&line.text)
                } else {
                    (big && short_title(&line.text))
                        || (heading_is_chapter(&line.text) && line.text.chars().count() <= 90)
                };
                if !is_candidate {
                    li += 1;
                    continue;
                }
                // Multi-line display headings ("SOMETHING" / "IN THE FOREST")
                // are one chapter title: merge adjacent same-size large lines.
                let mut heading = line.text.trim().to_string();
                let mut consume = 1usize;
                if big {
                    let mut prev_y = line.y;
                    let mut prev_size = line.size;
                    while li + consume < lines.len() {
                        let next = &lines[li + consume];
                        let next_big = median_size > 0.0 && next.size >= big_threshold;
                        let close = (prev_y - next.y).abs() <= prev_size.max(next.size) * 1.7;
                        let same_size = (next.size - prev_size).abs() <= prev_size.max(1.0) * 0.2;
                        if next_big && close && same_size && short_title(&next.text) {
                            heading.push(' ');
                            heading.push_str(next.text.trim());
                            consume += 1;
                            prev_y = next.y;
                            prev_size = next.size;
                        } else {
                            break;
                        }
                    }
                }
                font_starts.insert((pi, li), (heading, consume));
                li += consume;
            }
        }
    }
    if outline.is_empty() && font_starts.is_empty() {
        warn(
            &mut report,
            "no bookmarks or chapter headings found; treating the book as one section",
        );
    }

    // Assembly.
    let mut raw_sections: Vec<(String, Vec<RawBlock>)> = Vec::new();
    let mut para = String::new();
    let mut prev_line: Option<Line> = None;
    let mut heading_words = 0usize;
    let mut break_words = 0usize;
    let mut equation_delta = 0isize;
    let mut hyphen_merges = 0usize;

    // helper closures can't borrow easily; inline flush via macro-like blocks
    macro_rules! flush_para {
        () => {
            if !para.trim().is_empty() {
                ensure_section(&mut raw_sections, "");
                raw_sections
                    .last_mut()
                    .unwrap()
                    .1
                    .push(RawBlock::Para(std::mem::take(&mut para)));
            }
        };
    }

    for (pi, lines) in pages_lines.iter().enumerate() {
        if skipped_pages.contains(&pi) {
            continue;
        }
        let outline_heading = outline_at_page.get(&pi);
        if let Some(heading) = outline_heading {
            flush_para!();
            raw_sections.push((heading.clone(), Vec::new()));
            prev_line = None;
        }
        let mut li = 0usize;
        while li < lines.len() {
            let line = &lines[li];
            if li == 0 {
                if let Some(heading) = outline_heading {
                    if same_heading_text(&line.text, heading) {
                        heading_words += line.text.split_whitespace().count();
                        prev_line = None;
                        li += 1;
                        continue;
                    }
                }
            }
            if let Some((heading, consume)) = font_starts.get(&(pi, li)) {
                flush_para!();
                raw_sections.push((heading.clone(), Vec::new()));
                prev_line = None;
                for k in 0..*consume {
                    heading_words += lines[li + k].text.split_whitespace().count();
                }
                li += *consume;
                continue;
            }
            if raw_sections.is_empty() {
                raw_sections.push((String::new(), Vec::new()));
            }

            // Subheading style mid-section (large font, short line).
            let is_sub = median_size > 0.0
                && line.size >= median_size * 1.25
                && line.text.chars().count() <= 90
                && !line.text.ends_with('.');
            if is_sub && li != 0 {
                flush_para!();
                raw_sections
                    .last_mut()
                    .unwrap()
                    .1
                    .push(RawBlock::Sub(line.text.clone()));
                prev_line = Some(line.clone());
                li += 1;
                continue;
            }

            if is_scene_break(&line.text) {
                flush_para!();
                break_words += line.text.split_whitespace().count();
                let blocks = &mut raw_sections.last_mut().unwrap().1;
                if !matches!(blocks.last(), Some(RawBlock::Break)) {
                    blocks.push(RawBlock::Break);
                }
                prev_line = None;
                li += 1;
                continue;
            }

            if symbol_heavy(&line.text) {
                flush_para!();
                equation_delta += line.text.split_whitespace().count() as isize - 2;
                raw_sections
                    .last_mut()
                    .unwrap()
                    .1
                    .push(RawBlock::Para("Equation omitted.".into()));
                prev_line = None;
                li += 1;
                continue;
            }

            match &prev_line {
                None => {
                    para = line.text.clone();
                }
                Some(prev) => {
                    let gap = prev.y - line.y;
                    let same_page = prev.page == line.page && prev.col == line.col;
                    let gap_break = same_page && gap > prev.size.max(line.size) * 1.9;
                    let indent_break = same_page
                        && ends_terminal(&prev.text)
                        && line.x > line.col_left + line.size * 0.75;
                    let short_break = same_page
                        && ends_terminal(&prev.text)
                        && (prev.text.chars().count() as f64) < 0.45 * median_len.max(1.0)
                        && gap > prev.size * 1.3;
                    let page_break = prev.page != line.page
                        && ends_terminal(&prev.text)
                        && line.x > line.col_left + line.size * 0.75;
                    if gap_break || indent_break || short_break || page_break {
                        flush_para!();
                        para = line.text.clone();
                    } else if let Some(joined) = join_hyphen(&para, &line.text, &vocab) {
                        hyphen_merges += 1;
                        para = joined;
                    } else {
                        para.push(' ');
                        para.push_str(&line.text);
                    }
                }
            }
            prev_line = Some(line.clone());
            li += 1;
        }
    }
    flush_para!();

    if raw_sections.is_empty() {
        raw_sections.push((meta_title.clone().unwrap_or_default(), Vec::new()));
    }

    // Assign ids, build sections.
    let mut sections: Vec<Section> = Vec::new();
    let mut next_id: u32 = 0;
    for (heading, blocks) in &raw_sections {
        let mut out_blocks = Vec::with_capacity(blocks.len());
        for rb in blocks {
            let id = next_id;
            next_id += 1;
            out_blocks.push(match rb {
                RawBlock::Para(t) => Block::Paragraph {
                    id,
                    text: t.clone(),
                },
                RawBlock::Sub(t) => Block::Subheading {
                    id,
                    text: t.clone(),
                },
                RawBlock::Break => Block::SceneBreak { id },
            });
        }
        sections.push(Section {
            index: sections.len(),
            heading: heading.clone(),
            kind: SectionKind::Body,
            blocks: out_blocks,
        });
    }
    if sections.len() > 1 {
        if let Some(first) = sections.first() {
            if first.blocks.is_empty() && first.heading.is_empty() {
                sections.remove(0);
                for (i, s) in sections.iter_mut().enumerate() {
                    s.index = i;
                }
            }
        }
    }
    crate::epub::classify_kinds(&mut sections);

    let title = meta_title
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            sections
                .iter()
                .find(|s| !s.heading.trim().is_empty())
                .map(|s| s.heading.clone())
        })
        .unwrap_or_else(|| "Untitled".into());

    // Mood keyword fallback (§4.5 offline column).
    let mood = detect_mood(&sections);

    let book = CanonicalBook {
        book_id: book_id_from_bytes(bytes),
        title,
        author: None,
        source_format: SourceFormat::Pdf,
        detected_mood: mood,
        sections,
    };

    let final_words = book.total_words();
    let accounted = final_words as isize
        + heading_words as isize
        + break_words as isize
        + equation_delta
        + hyphen_merges as isize;
    if accounted != clean_words as isize {
        warn(
            &mut report,
            format!(
                "extraction check mismatch: {final_words} words in sections vs {clean_words} extracted (unaccounted difference: {})",
                clean_words as isize - accounted
            ),
        );
    }

    Ok((book, report))
}

fn ensure_section(raw: &mut Vec<(String, Vec<RawBlock>)>, heading: &str) {
    if raw.is_empty() {
        raw.push((heading.to_string(), Vec::new()));
    }
}

fn same_heading_text(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn join_hyphen(para: &str, line: &str, vocab: &HashSet<String>) -> Option<String> {
    if !para.ends_with('-') {
        return None;
    }
    let last_word = para
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_end_matches('-')
        .to_lowercase();
    let first_word = line
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if last_word.is_empty() || first_word.is_empty() {
        return None;
    }
    let joined_word = format!("{last_word}{first_word}");
    let mut out = para.to_string();
    if vocab.contains(&joined_word) {
        out.pop(); // drop hyphen
    }
    // else keep hyphen ("well-" + "known" -> "well-known")
    out.push_str(line);
    Some(out)
}

fn detect_mood(sections: &[Section]) -> String {
    let mut text = String::new();
    for s in sections.iter().take(4) {
        text.push_str(&s.heading);
        text.push(' ');
        for b in &s.blocks {
            if let Some(t) = b.text() {
                text.push_str(t);
                text.push(' ');
            }
            if text.len() > 6000 {
                break;
            }
        }
        if text.len() > 6000 {
            break;
        }
    }
    let t = text.to_lowercase();
    let count = |words: &[&str]| words.iter().filter(|w| t.contains(**w)).count();
    if count(&["murder", "blood", "ghost", "haunted", "corpse"]) >= 1
        && count(&["algorithm", "theorem", "equation", "lecture"]) == 0
    {
        return "mystery_noir".into();
    }
    if count(&["algorithm", "theorem", "equation", "lecture", "chapter"]) >= 2 {
        return "study_lofi".into();
    }
    "neutral_warm".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Object, Stream};

    fn text_op(x: f64, y: f64, size: f64, text: &str) -> String {
        let esc = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        format!("BT /F1 {size} Tf 1 0 0 1 {x} {y} Tm ({esc}) Tj ET\n")
    }

    fn make_stream(doc: &mut lopdf::Document, content: &str) -> lopdf::ObjectId {
        doc.add_object(Stream::new(
            dictionary! { "Length" => content.len() as i64 },
            content.as_bytes().to_vec(),
        ))
    }

    /// 3-page fixture: running header (digit-varied), hyphenation with vocab,
    /// 2-column page emitted right-first, outline → pages 1/2/3 (Index last).
    fn fixture_pdf() -> Vec<u8> {
        let mut doc = lopdf::Document::with_version("1.5");
        let font_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Font".to_vec()),
            "Subtype" => Object::Name(b"Type1".to_vec()),
            "BaseFont" => Object::Name(b"Helvetica".to_vec()),
            "Encoding" => Object::Name(b"WinAnsiEncoding".to_vec()),
        });
        let pages_id = doc.new_object_id();
        let mk = |doc: &mut lopdf::Document, content: String| {
            let content_id = make_stream(doc, &content);
            let fonts = dictionary! { "F1" => font_id };
            doc.add_object(dictionary! {
                "Type" => Object::Name(b"Page".to_vec()),
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => fonts },
                "Contents" => content_id,
            })
        };

        let c1 = format!(
            "{}{}{}{}{}",
            text_op(50.0, 750.0, 10.0, "RUNNING HEAD 12"),
            text_op(50.0, 700.0, 12.0, "Chapter 1 Start"),
            text_op(
                50.0,
                680.0,
                11.0,
                "The algorithm is fundamental to this study."
            ),
            text_op(50.0, 660.0, 11.0, "It uses an algo-"),
            text_op(50.0, 640.0, 11.0, "rithm for sorting and searching data."),
        );
        let p1 = mk(&mut doc, c1);

        // Page 2: two columns, RIGHT column emitted first in the stream.
        let c2 = format!(
            "{}{}{}{}{}",
            text_op(50.0, 750.0, 10.0, "RUNNING HEAD 13"),
            text_op(340.0, 700.0, 11.0, "Right column first line here."),
            text_op(340.0, 680.0, 11.0, "Right column second line here."),
            text_op(50.0, 700.0, 11.0, "Left column first line here."),
            text_op(50.0, 680.0, 11.0, "Left column second line here."),
        );
        let p2 = mk(&mut doc, c2);

        let c3 = format!(
            "{}{}{}",
            text_op(50.0, 750.0, 10.0, "RUNNING HEAD 12"),
            text_op(50.0, 700.0, 12.0, "Index"),
            text_op(50.0, 680.0, 11.0, "Apple, 12. Banana, 45."),
        );
        let p3 = mk(&mut doc, c3);

        let kids: Vec<Object> = vec![p1.into(), p2.into(), p3.into()];
        doc.set_object(
            pages_id,
            dictionary! {
                "Type" => Object::Name(b"Pages".to_vec()),
                "Kids" => kids,
                "Count" => 3i64,
            },
        );

        // Outline: Chapter 1 Start -> p1, Chapter 2 Columns -> p2, Index -> p3
        let bm1 = doc.add_bookmark(
            lopdf::Bookmark::new("Chapter 1 Start".into(), [0.0, 0.0, 0.0], 0, p1),
            None,
        );
        let bm2 = doc.add_bookmark(
            lopdf::Bookmark::new("Chapter 2 Columns".into(), [0.0, 0.0, 0.0], 0, p2),
            None,
        );
        let _ = doc.add_bookmark(
            lopdf::Bookmark::new("Index".into(), [0.0, 0.0, 0.0], 0, p3),
            None,
        );
        let _ = (bm1, bm2);
        let outlines_id = doc.build_outline().expect("outline builds");

        let info_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal(b"Fixture PDF Book"),
        });
        let catalog_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Catalog".to_vec()),
            "Pages" => pages_id,
            "Outlines" => outlines_id,
        });
        doc.trailer.set("Root", catalog_id);
        doc.trailer.set("Info", info_id);

        let mut buf = Cursor::new(Vec::new());
        doc.save_to(&mut buf).unwrap();
        buf.into_inner()
    }

    #[test]
    fn fixture_parses_columns_headers_hyphenation() {
        let (book, _report) = parse_pdf_bytes(&fixture_pdf()).expect("fixture parses");
        assert_eq!(book.source_format, SourceFormat::Pdf);

        let all_para_text: Vec<String> = book
            .sections
            .iter()
            .flat_map(|s| &s.blocks)
            .filter_map(|b| b.text().map(str::to_string))
            .collect();
        let joined = all_para_text.join("\n");

        // running header stripped on all 3 pages (digit-normalized match)
        assert!(!joined.contains("RUNNING HEAD"), "header leaked: {joined}");

        // de-hyphenated against vocab ("algorithm" appears whole on page 1)
        assert!(
            joined.contains("algorithm for sorting"),
            "hyphen join failed: {joined}"
        );
        assert!(
            !joined.contains("algo- rithm") && !joined.contains("algo-\n"),
            "raw hyphen left: {joined}"
        );

        // column order: left column before right column despite stream order
        let left_pos = joined.find("Left column first").expect("left col present");
        let right_pos = joined
            .find("Right column first")
            .expect("right col present");
        assert!(left_pos < right_pos, "columns out of order:\n{joined}");

        // outline sections + Index classified back
        let headings: Vec<&str> = book.sections.iter().map(|s| s.heading.as_str()).collect();
        assert!(
            headings.contains(&"Chapter 1 Start") && headings.contains(&"Chapter 2 Columns"),
            "headings: {headings:?}"
        );
        let index_sec = book.sections.iter().find(|s| s.heading == "Index");
        assert!(index_sec.is_some(), "Index section missing: {headings:?}");
        assert_eq!(index_sec.unwrap().kind, SectionKind::Back);
    }

    /// Minimal PDF: one Helvetica page per content string, optional outline
    /// bookmarks as (title, 0-based page index).
    fn simple_pdf(pages: &[String], bookmarks: &[(&str, usize)]) -> Vec<u8> {
        let mut doc = lopdf::Document::with_version("1.5");
        let font_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Font".to_vec()),
            "Subtype" => Object::Name(b"Type1".to_vec()),
            "BaseFont" => Object::Name(b"Helvetica".to_vec()),
            "Encoding" => Object::Name(b"WinAnsiEncoding".to_vec()),
        });
        let pages_id = doc.new_object_id();
        let mut page_ids = Vec::new();
        for content in pages {
            let content_id = make_stream(&mut doc, content);
            let fonts = dictionary! { "F1" => font_id };
            let pid = doc.add_object(dictionary! {
                "Type" => Object::Name(b"Page".to_vec()),
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => fonts },
                "Contents" => content_id,
            });
            page_ids.push(pid);
        }
        let kids: Vec<Object> = page_ids.iter().map(|id| (*id).into()).collect();
        doc.set_object(
            pages_id,
            dictionary! {
                "Type" => Object::Name(b"Pages".to_vec()),
                "Kids" => kids,
                "Count" => pages.len() as i64,
            },
        );
        for (title, page_idx) in bookmarks {
            doc.add_bookmark(
                lopdf::Bookmark::new((*title).into(), [0.0, 0.0, 0.0], 0, page_ids[*page_idx]),
                None,
            );
        }
        let catalog = dictionary! {
            "Type" => Object::Name(b"Catalog".to_vec()),
            "Pages" => pages_id,
        };
        let catalog = if bookmarks.is_empty() {
            doc.add_object(catalog)
        } else {
            let outlines_id = doc.build_outline().expect("outline builds");
            doc.add_object(dictionary! {
                "Type" => Object::Name(b"Catalog".to_vec()),
                "Pages" => pages_id,
                "Outlines" => outlines_id,
            })
        };
        doc.trailer.set("Root", catalog);
        let mut buf = Cursor::new(Vec::new());
        doc.save_to(&mut buf).unwrap();
        buf.into_inner()
    }

    #[test]
    fn scanned_pdf_warns() {
        // Any real scanned-like PDF: reuse fixture but strip text via tiny content.
        // Simpler: assert warning helper path by parsing an empty-content PDF.
        let mut doc = lopdf::Document::with_version("1.5");
        let font_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Font".to_vec()),
            "Subtype" => Object::Name(b"Type1".to_vec()),
            "BaseFont" => Object::Name(b"Helvetica".to_vec()),
            "Encoding" => Object::Name(b"WinAnsiEncoding".to_vec()),
        });
        let pages_id = doc.new_object_id();
        let content_id = make_stream(&mut doc, "");
        let fonts = dictionary! { "F1" => font_id };
        let pid = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Page".to_vec()),
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => fonts },
            "Contents" => content_id,
        });
        doc.set_object(
            pages_id,
            dictionary! {
                "Type" => Object::Name(b"Pages".to_vec()),
                "Kids" => vec![Object::Reference(pid)],
                "Count" => 1i64,
            },
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Catalog".to_vec()),
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        let mut buf = Cursor::new(Vec::new());
        doc.save_to(&mut buf).unwrap();
        let (_book, report) = parse_pdf_bytes(&buf.into_inner()).expect("empty pdf parses");
        assert!(
            report.warnings.iter().any(|w| w.contains("scanned")),
            "expected scanned warning: {:?}",
            report.warnings
        );
    }

    #[test]
    fn cmap_array_form_bfrange_maps_codes() {
        // Regression (Sprint 4 real-book diagnosis): subset fonts commonly
        // ship bfrange in array form; skipping it decoded glyph ids as text.
        let cmap = "1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
                    1 beginbfrange\n<0001> <0005> [<0045> <0076> <0065> <0072> <0079>]\nendbfrange\n\
                    1 beginbfchar\n<0006> <0020>\nendbfchar\n";
        let (map, code_len) = parse_cmap(cmap);
        assert_eq!(code_len, 2);
        assert_eq!(map.get(&1).map(|s| s.as_str()), Some("E"));
        assert_eq!(map.get(&3).map(|s| s.as_str()), Some("e"));
        assert_eq!(map.get(&5).map(|s| s.as_str()), Some("y"));
        assert_eq!(map.get(&6).map(|s| s.as_str()), Some(" "));
        // sequential form still works
        let cmap2 = "1 beginbfrange\n<0010> <0012> <0041>\nendbfrange\n";
        let (map2, _) = parse_cmap(cmap2);
        assert_eq!(map2.get(&0x10).map(|s| s.as_str()), Some("A"));
        assert_eq!(map2.get(&0x12).map(|s| s.as_str()), Some("C"));
    }

    #[test]
    fn spelled_out_part_headings_are_chapters() {
        // Regression (Hot Zone diagnosis): "Part One" must classify as a
        // chapter boundary or all front matter becomes body.
        assert!(crate::epub::heading_is_chapter("Part One"));
        assert!(crate::epub::heading_is_chapter("Part IV: Laws"));
        assert!(crate::epub::heading_is_chapter("Chapter Twelve"));
        assert!(!crate::epub::heading_is_chapter(
            "Other Books by This Author"
        ));
        assert!(!crate::epub::heading_is_chapter("Part of the Journey"));
    }

    #[test]
    fn ctm_transform_maps_fragments_to_user_space() {
        // Regression (Hot Zone diagnosis): content wrapped in cm scale/
        // translate must yield user-space positions/sizes, or column and
        // gap heuristics break (words glued/split).
        let mut doc = lopdf::Document::with_version("1.5");
        let font_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Font".to_vec()),
            "Subtype" => Object::Name(b"Type1".to_vec()),
            "BaseFont" => Object::Name(b"Helvetica".to_vec()),
            "Encoding" => Object::Name(b"WinAnsiEncoding".to_vec()),
        });
        let pages_id = doc.new_object_id();
        let content = "0.5 0 0 0.5 0 400 cm\nBT /F1 20 Tf 1 0 0 1 100 600 Tm (Hello) Tj 60 0 Td (world) Tj ET\n";
        let content_id = make_stream(&mut doc, content);
        let fonts = dictionary! { "F1" => font_id };
        let pid = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Page".to_vec()),
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => fonts },
            "Contents" => content_id,
        });
        let page_dict = match doc.get_object(pid).unwrap() {
            Object::Dictionary(d) => d.clone(),
            _ => panic!("page dict"),
        };
        let (frags, (width, _)) = extract_fragments(&doc, &page_dict);
        assert_eq!(width, 612.0);
        assert_eq!(frags.len(), 2, "frags: {frags:?}");
        // user space: x = 0.5*100 = 50, y = 0.5*600 + 400 = 700, size = 20*1*0.5 = 10
        assert!((frags[0].x - 50.0).abs() < 0.01, "x0={}", frags[0].x);
        assert!((frags[0].y - 700.0).abs() < 0.01, "y0={}", frags[0].y);
        assert!(
            (frags[0].size - 10.0).abs() < 0.01,
            "size={}",
            frags[0].size
        );
        // Td 60 in text space -> +30 user units
        assert!((frags[1].x - 80.0).abs() < 0.01, "x1={}", frags[1].x);
        assert_eq!(frags[0].text, "Hello");
        assert_eq!(frags[1].text, "world");
    }

    #[test]
    fn per_glyph_stream_keeps_word_spaces() {
        // Regression (Hot Zone diagnosis): generators that emit one glyph
        // per Tj (space = its own glyph) lost every word boundary when
        // fragments were trimmed, and gained fake ones from width estimates.
        let mut doc = lopdf::Document::with_version("1.5");
        let font_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Font".to_vec()),
            "Subtype" => Object::Name(b"Type1".to_vec()),
            "BaseFont" => Object::Name(b"Helvetica".to_vec()),
            "Encoding" => Object::Name(b"WinAnsiEncoding".to_vec()),
        });
        let pages_id = doc.new_object_id();
        let glyphs = ["H", "e", "l", "l", "o", " ", "w", "o", "r", "l", "d"];
        let mut content = String::from("BT /F1 12 Tf 1 0 0 1 50 700 Tm");
        for (i, g) in glyphs.iter().enumerate() {
            if i > 0 {
                // 4pt advances are tighter than the glyph widths (6pt), so
                // the gap heuristic alone cannot recover the word boundary.
                content.push_str(" 4 0 Td");
            }
            content.push_str(&format!(" ({g}) Tj"));
        }
        content.push_str(" ET\nBT /F1 12 Tf 1 0 0 1 50 680 Tm (This second line gives the page enough text to not look scanned at all.) Tj ET\n");
        let content_id = make_stream(&mut doc, &content);
        let fonts = dictionary! { "F1" => font_id };
        let pid = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Page".to_vec()),
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => fonts },
            "Contents" => content_id,
        });
        doc.set_object(
            pages_id,
            dictionary! {
                "Type" => Object::Name(b"Pages".to_vec()),
                "Kids" => vec![Object::Reference(pid)],
                "Count" => 1i64,
            },
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => Object::Name(b"Catalog".to_vec()),
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        let mut buf = Cursor::new(Vec::new());
        doc.save_to(&mut buf).unwrap();
        let (book, _report) = parse_pdf_bytes(&buf.into_inner()).expect("per-glyph pdf parses");
        let text: Vec<String> = book
            .sections
            .iter()
            .flat_map(|s| &s.blocks)
            .filter_map(|b| b.text().map(str::to_string))
            .collect();
        assert!(
            text.iter().any(|t| t.starts_with("Hello world")),
            "expected clean joining, got: {text:?}"
        );
        assert!(
            !text
                .iter()
                .any(|t| t.contains("H e l l o") || t.contains("Helloworld")),
            "glyphs spaced or glued: {text:?}"
        );
    }

    #[test]
    fn symbol_heavy_and_numeric_helpers() {
        assert!(symbol_heavy("∑x = a+b+c+d+e+f"));
        assert!(symbol_heavy("a + b = c + d"));
        assert!(!symbol_heavy("Normal sentence here."));
        assert!(!symbol_heavy("“Naw!” C. J. replied. “YEAH.”"));
        assert!(!symbol_heavy(
            "“EBOLA ZAIRE BOTH TIMES. I’VE GOT THE RESULTS RIGHT HERE. I CAN PASS THEM TO YOU. TAKE A LOOK.”"
        ));
        assert!(!symbol_heavy("“I DON’T KNOW!”"));
        assert!(is_scene_break("• • •"));
        assert!(is_scene_break("* * *"));
        assert!(!is_scene_break("..."));
        assert!(!is_scene_break("“Naw!” C. J. replied."));
        assert!(numeric_heavy("12 34 56 78 90 11 22 33"));
        assert!(!numeric_heavy("Chapter 12 begins now"));
    }

    #[test]
    fn scene_breaks_and_dialog_stay_text() {
        let page = format!(
            "{}{}{}{}{}",
            text_op(50.0, 700.0, 11.0, "The first paragraph sets the scene."),
            text_op(50.0, 680.0, 11.0, "* * *"),
            text_op(50.0, 660.0, 11.0, "\"Naw!\" C. J. replied. \"YEAH.\""),
            text_op(50.0, 640.0, 11.0, "\"I DON'T KNOW!\""),
            text_op(
                50.0,
                620.0,
                11.0,
                "This closing line gives this page plenty of text for the scanner check."
            ),
        );
        let (book, _report) =
            parse_pdf_bytes(&simple_pdf(&[page], &[])).expect("scene fixture parses");
        let blocks = &book.sections[0].blocks;
        assert!(
            blocks.iter().any(|b| matches!(b, Block::SceneBreak { .. })),
            "expected a scene break: {blocks:?}"
        );
        let text: Vec<&str> = blocks.iter().filter_map(|b| b.text()).collect();
        assert!(
            text.iter()
                .any(|t| t.contains("\"Naw!\" C. J. replied. \"YEAH.\"")),
            "dialog was replaced: {text:?}"
        );
        assert!(
            text.iter().any(|t| t.contains("\"I DON'T KNOW!\"")),
            "caps dialog was replaced: {text:?}"
        );
        assert!(text.iter().all(|t| *t != "Equation omitted."));
    }

    #[test]
    fn one_em_indent_starts_a_new_paragraph() {
        let page = format!(
            "{}{}{}{}",
            text_op(50.0, 700.0, 10.0, "First paragraph line one ends here."),
            text_op(50.0, 685.0, 10.0, "Second line still belongs to it."),
            text_op(60.0, 670.0, 10.0, "Indented line begins a fresh paragraph."),
            text_op(50.0, 655.0, 10.0, "Another line continues the second one."),
        );
        let (book, _report) =
            parse_pdf_bytes(&simple_pdf(&[page], &[])).expect("indent fixture parses");
        let blocks = &book.sections[0].blocks;
        assert_eq!(blocks.len(), 2, "blocks: {blocks:?}");
        let first = blocks[0].text().unwrap_or("");
        let second = blocks[1].text().unwrap_or("");
        assert!(
            first.contains("Second line still belongs to it."),
            "{first}"
        );
        assert!(
            second.starts_with("Indented line begins a fresh paragraph."),
            "{second}"
        );
        assert!(second.contains("Another line continues"), "{second}");
    }

    #[test]
    fn sparse_outline_adds_font_chapter_headings() {
        let mut pages = Vec::new();
        let mut p0 = text_op(50.0, 700.0, 20.0, "Part One");
        p0.push_str(&text_op(50.0, 660.0, 12.0, "The Shadow of Mount Elgon"));
        pages.push(p0);
        let mut p1 = text_op(50.0, 700.0, 16.0, "SOMETHING");
        p1.push_str(&text_op(50.0, 684.0, 16.0, "IN THE FOREST"));
        p1.push_str(&text_op(
            50.0,
            640.0,
            11.0,
            "Body text of the first chapter starts here and runs on.",
        ));
        pages.push(p1);
        let continuation = [
            "Continuation body on page two describes the morning arrival of the team.",
            "A different page continues the story with a separate set of words.",
            "Meanwhile the scientist checks the samples in the laboratory again.",
            "Later that evening the telephone rings in the quiet kitchen.",
            "The next morning brings fresh snow across the wide valley.",
            "Everyone gathers near the window to watch the distant lights.",
            "An old friend calls from the city with unexpected news.",
            "The children run outside before the storm reaches the house.",
            "By noon the wind has shifted and the sky turns clear blue.",
            "Finally the last chapter closes with a quiet conversation.",
        ];
        for text in continuation {
            pages.push(text_op(50.0, 700.0, 11.0, text));
        }
        let bytes = simple_pdf(&pages, &[("Part One", 0)]);
        let (book, _report) = parse_pdf_bytes(&bytes).expect("sparse outline parses");
        let headings: Vec<&str> = book.sections.iter().map(|s| s.heading.as_str()).collect();
        assert!(
            headings.contains(&"Part One") && headings.contains(&"SOMETHING IN THE FOREST"),
            "headings: {headings:?}"
        );
        let chapter = book
            .sections
            .iter()
            .find(|s| s.heading == "SOMETHING IN THE FOREST")
            .expect("chapter section");
        let text: String = chapter
            .blocks
            .iter()
            .filter_map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Body text of the first chapter"));
        assert!(!text.contains("SOMETHING"));
    }

    #[test]
    fn outline_heading_on_textless_page_is_kept() {
        let p0 = String::new();
        let p1 = text_op(
            50.0,
            700.0,
            11.0,
            "This body page follows an image-only cover page and carries the actual text of the book, with enough words to pass the scanned-page character threshold used by the PDF parser.",
        );
        let bytes = simple_pdf(&[p0, p1], &[("Cover", 0)]);
        let (book, _report) = parse_pdf_bytes(&bytes).expect("textless outline page parses");
        assert_eq!(book.sections[0].heading, "Cover");
        let text: String = book
            .sections
            .iter()
            .flat_map(|s| s.blocks.iter())
            .filter_map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("This body page follows"));
    }

    #[test]
    fn stray_space_glyph_on_other_baseline_ignored() {
        let mut frags = Vec::new();
        for (i, ch) in "Hello".chars().enumerate() {
            frags.push(Frag {
                x: 50.0 + i as f64 * 4.0,
                y: 700.0,
                size: 12.0,
                width: 6.0,
                text: ch.to_string(),
            });
        }
        // Stray space glyph from a different baseline sits inside the word's x range.
        frags.push(Frag {
            x: 60.0,
            y: 694.0,
            size: 12.0,
            width: 1.5,
            text: " ".into(),
        });
        let lines = fragments_to_lines(frags, 612.0, 0);
        assert_eq!(lines.len(), 1, "lines: {lines:?}");
        assert_eq!(lines[0].text, "Hello");
    }
}
