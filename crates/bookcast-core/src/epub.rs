//! EPUB → [`CanonicalBook`] parser (architecture §4.1, Sprint 1).
//!
//! Pipeline: `META-INF/container.xml` → root OPF (metadata, manifest, spine)
//! → TOC (EPUB3 nav preferred, NCX fallback) → spine XHTML walked in order
//! into sections/blocks. Deliberately avoids the GPL-licensed `epub` crate:
//! `zip` + `quick-xml` (well-formed XML parts) + `scraper` (sloppy XHTML).
//!
//! Heuristics to know about (see `docs/pitfalls-and-guide.md` Traps 10–12):
//! - Footnote/endnote asides and `<a epub:type="noteref">` markers are dropped.
//! - Tables and images are skipped (counted in [`ParseReport`]).
//! - The nav/toc document itself contributes no blocks.
//! - `kind`: everything before the first body chapter is `front`; from an
//!   Index/Bibliography/References/Glossary heading onward is `back`.

use crate::model::{Block, CanonicalBook, Section, SectionKind, SourceFormat};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::io::{self, Cursor, Read};
use std::path::Path;

/// Errors from EPUB parsing. Kept dependency-light (no thiserror in a spike-grade lib).
#[derive(Debug)]
pub enum EpubError {
    Io(io::Error),
    Zip(zip::result::ZipError),
    Xml(String),
    MissingEntry(String),
    Invalid(String),
}

impl fmt::Display for EpubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EpubError::Io(e) => write!(f, "io error: {e}"),
            EpubError::Zip(e) => write!(f, "zip error: {e}"),
            EpubError::Xml(m) => write!(f, "xml error: {m}"),
            EpubError::MissingEntry(n) => write!(f, "missing zip entry: {n}"),
            EpubError::Invalid(m) => write!(f, "invalid epub: {m}"),
        }
    }
}

impl std::error::Error for EpubError {}
impl From<io::Error> for EpubError {
    fn from(e: io::Error) -> Self {
        EpubError::Io(e)
    }
}
impl From<zip::result::ZipError> for EpubError {
    fn from(e: zip::result::ZipError) -> Self {
        EpubError::Zip(e)
    }
}

pub type Result<T> = std::result::Result<T, EpubError>;

/// Non-fatal observations made while parsing (surfaced in the CLI summary).
#[derive(Debug, Clone, Default)]
pub struct ParseReport {
    pub warnings: Vec<String>,
    pub spine_docs: usize,
    pub skipped_tables: usize,
    pub skipped_images: usize,
    pub dropped_footnotes: usize,
}

pub(crate) fn warn(report: &mut ParseReport, msg: impl Into<String>) {
    report.warnings.push(msg.into());
}

// ---------------------------------------------------------------------------
// Path helpers (EPUB hrefs are POSIX-style, relative to the OPF directory)
// ---------------------------------------------------------------------------

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Join `base_dir` (OPF directory, may be "") with a relative href and
/// normalize `.`/`..` segments. Returns a zip-entry-style path.
fn resolve_href(base_dir: &str, href: &str) -> String {
    let decoded = percent_decode(href);
    let mut parts: Vec<&str> = Vec::new();
    let joined = if base_dir.is_empty() {
        decoded.clone()
    } else {
        format!("{base_dir}/{decoded}")
    };
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn split_fragment(href: &str) -> (&str, Option<String>) {
    match href.split_once('#') {
        Some((file, frag)) => (file, Some(percent_decode(frag))),
        None => (href, None),
    }
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// quick-xml helpers (container.xml / OPF / NCX are well-formed XML)
// ---------------------------------------------------------------------------

fn local_name(n: &str) -> String {
    n.rsplit(':').next().unwrap_or(n).to_ascii_lowercase()
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        (local_name(a.key.0) == name).then(|| {
            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|c| c.into_owned())
                .unwrap_or_default()
        })
    })
}

struct Opf {
    title: Option<String>,
    author: Option<String>,
    /// manifest id → (href as written in OPF, media-type, properties)
    manifest: HashMap<String, (String, String, String)>,
    /// spine idrefs in order (linear only)
    spine: Vec<String>,
    toc_id: Option<String>,
}

fn parse_container(bytes: &[u8]) -> Result<String> {
    let mut reader = quick_xml::Reader::from_reader(Cursor::new(bytes));
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                if local_name(e.name().0) == "rootfile" {
                    if let Some(p) = attr(&e, "full-path") {
                        return Ok(p);
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(EpubError::Xml(format!("container.xml: {e}"))),
        }
        buf.clear();
    }
    Err(EpubError::Invalid(
        "no rootfile in META-INF/container.xml".into(),
    ))
}

fn parse_opf(bytes: &[u8]) -> Result<Opf> {
    let mut opf = Opf {
        title: None,
        author: None,
        manifest: HashMap::new(),
        spine: Vec::new(),
        toc_id: None,
    };
    let mut reader = quick_xml::Reader::from_reader(Cursor::new(bytes));
    let mut buf = Vec::new();
    let mut in_metadata = false;
    let mut in_spine = false;
    let mut pending_text: Option<String> = None; // "title" | "creator" currently being read
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Start(e)) => {
                let name = local_name(e.name().0);
                match name.as_str() {
                    "metadata" => in_metadata = true,
                    "spine" => {
                        in_spine = true;
                        opf.toc_id = attr(&e, "toc");
                    }
                    "item" => {
                        let id = attr(&e, "id").unwrap_or_default();
                        let href = attr(&e, "href").unwrap_or_default();
                        let mt = attr(&e, "media-type").unwrap_or_default();
                        let props = attr(&e, "properties").unwrap_or_default();
                        if !id.is_empty() {
                            opf.manifest.insert(id, (href, mt, props));
                        }
                    }
                    "title" if in_metadata => pending_text = Some("title".into()),
                    "creator"
                        if in_metadata
                            && (attr(&e, "role").as_deref() == Some("aut")
                                || opf.author.is_none()) =>
                    {
                        pending_text = Some("creator".into());
                    }
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::Text(t)) => {
                if let Some(which) = &pending_text {
                    {
                        let s = t.xml10_content().into_owned();
                        let s = s.trim().to_string();
                        if !s.is_empty() {
                            match which.as_str() {
                                "title" if opf.title.is_none() => opf.title = Some(s),
                                "creator" if opf.author.is_none() => opf.author = Some(s),
                                _ => {}
                            }
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                let name = local_name(e.name().0);
                match name.as_str() {
                    "metadata" => in_metadata = false,
                    "spine" => in_spine = false,
                    "itemref" if in_spine => {
                        // handled at Empty below; Start form is rare, ignore
                    }
                    "title" | "creator" => pending_text = None,
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::Empty(e)) => {
                let name = local_name(e.name().0);
                if name == "item" {
                    let id = attr(&e, "id").unwrap_or_default();
                    let href = attr(&e, "href").unwrap_or_default();
                    let mt = attr(&e, "media-type").unwrap_or_default();
                    let props = attr(&e, "properties").unwrap_or_default();
                    if !id.is_empty() {
                        opf.manifest.insert(id, (href, mt, props));
                    }
                } else if name == "itemref" && in_spine {
                    let linear = attr(&e, "linear");
                    if linear.as_deref() != Some("no") {
                        if let Some(idref) = attr(&e, "idref") {
                            opf.spine.push(idref);
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(EpubError::Xml(format!("content.opf: {e}"))),
        }
        buf.clear();
    }
    Ok(opf)
}

#[derive(Debug, Clone)]
struct TocEntry {
    label: String,
    /// resolved zip path of the target document
    file: String,
    fragment: Option<String>,
    #[allow(dead_code)]
    depth: usize,
}

fn parse_ncx(bytes: &[u8], opf_dir: &str) -> Result<Vec<TocEntry>> {
    let mut entries = Vec::new();
    let mut reader = quick_xml::Reader::from_reader(Cursor::new(bytes));
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let mut cur_label: Option<String> = None;
    let mut cur_src: Option<String> = None;
    let mut in_label = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Start(e)) => {
                if local_name(e.name().0) == "navpoint" {
                    depth += 1;
                    cur_label = None;
                    cur_src = None;
                } else if local_name(e.name().0) == "text" {
                    in_label = true;
                }
            }
            Ok(quick_xml::events::Event::Text(t)) => {
                if in_label {
                    {
                        let s = t.xml10_content().into_owned();
                        cur_label = Some(normalize_ws(&s));
                    }
                }
            }
            Ok(quick_xml::events::Event::Empty(e)) => {
                if local_name(e.name().0) == "content" {
                    cur_src = attr(&e, "src");
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                let name = local_name(e.name().0);
                if name == "text" {
                    in_label = false;
                } else if name == "navpoint" {
                    if let (Some(label), Some(src)) = (cur_label.take(), cur_src.take()) {
                        let (file, frag) = split_fragment(&src);
                        let file = resolve_href(opf_dir, file);
                        if !file.is_empty() {
                            entries.push(TocEntry {
                                label,
                                file,
                                fragment: frag,
                                depth: depth.saturating_sub(1),
                            });
                        }
                    }
                    depth = depth.saturating_sub(1);
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(EpubError::Xml(format!("ncx: {e}"))),
        }
        buf.clear();
    }
    Ok(entries)
}

// ---------------------------------------------------------------------------
// scraper-based XHTML walking
// ---------------------------------------------------------------------------

use scraper::{Html, Node};

fn tag_of(el: &scraper::node::Element) -> String {
    el.name.local.to_string()
}

fn elem_name(node: &scraper::node::Node) -> Option<String> {
    match node {
        Node::Element(e) => Some(tag_of(e)),
        _ => None,
    }
}

/// Attribute value by local name (prefix ignored) - matches id/href/class etc.
fn scraper_attr(el: &scraper::node::Element, local: &str) -> Option<String> {
    el.attrs
        .iter()
        .find(|(k, _)| k.local.to_string() == local)
        .map(|(_, v)| v.to_string())
}

/// `epub:type` attribute value. Empirically (Sprint 1 fixture test): in HTML
/// mode html5ever keeps the literal local name "epub:type"; in foreign-content
/// contexts it may instead appear as prefix "epub"/idpf-namespace + "type".
/// Match all forms.
fn epub_type(el: &scraper::node::Element) -> String {
    for (k, v) in &el.attrs {
        let prefix = k.prefix.as_ref().map(|p| p.to_string());
        let ns = k.ns.to_string();
        if k.local.to_string() == "epub:type"
            || (k.local.to_string() == "type"
                && (prefix.as_deref() == Some("epub") || ns.contains("idpf")))
        {
            return v.to_string();
        }
    }
    String::new()
}

fn elem_id(el: &scraper::node::Element) -> Option<String> {
    scraper_attr(el, "id").or_else(|| scraper_attr(el, "name"))
}

fn is_toc_document(html: &Html) -> bool {
    // A nav document has <nav epub:type="toc">; spine docs that are purely
    // the nav contribute no blocks (they are the contents listing).
    for node in html.tree.root().descendants() {
        if let Node::Element(el) = node.value() {
            if tag_of(el) == "nav" && epub_type(el).split_whitespace().any(|t| t == "toc") {
                return true;
            }
        }
    }
    false
}

fn collect_nav_toc(html: &Html, opf_dir: &str, nav_file: &str) -> Vec<TocEntry> {
    let mut entries = Vec::new();
    // Find the toc nav (fallback: first nav).
    let mut chosen = None;
    let mut first_nav = None;
    for node in html.tree.root().descendants() {
        if let Node::Element(el) = node.value() {
            if tag_of(el) == "nav" {
                if first_nav.is_none() {
                    first_nav = Some(node);
                }
                if epub_type(el).split_whitespace().any(|t| t == "toc") {
                    chosen = Some(node);
                    break;
                }
            }
        }
    }
    let Some(start) = chosen.or(first_nav) else {
        return entries;
    };

    fn walk(
        node: ego_tree::NodeRef<'_, Node>,
        depth: usize,
        opf_dir: &str,
        nav_file: &str,
        out: &mut Vec<TocEntry>,
    ) {
        if let Node::Element(el) = node.value() {
            if tag_of(el) == "a" {
                if let Some(href) = scraper_attr(el, "href") {
                    let label = normalize_ws(
                        &node
                            .descendants()
                            .filter_map(|n| match n.value() {
                                Node::Text(t) => Some(t.text.to_string()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join(" "),
                    );
                    let (file, frag) = split_fragment(&href);
                    let file = if file.is_empty() {
                        nav_file.to_string()
                    } else {
                        resolve_href(opf_dir, file)
                    };
                    if !label.is_empty() && (!file.is_empty() || frag.is_some()) {
                        out.push(TocEntry {
                            label,
                            file,
                            fragment: frag,
                            depth,
                        });
                    }
                    return; // don't double-count nested anchors
                }
            }
            let child_depth = if matches!(tag_of(el).as_str(), "ol" | "ul") {
                depth + 1
            } else {
                depth
            };
            for child in node.children() {
                walk(child, child_depth, opf_dir, nav_file, out);
            }
        } else {
            for child in node.children() {
                walk(child, depth, opf_dir, nav_file, out);
            }
        }
    }
    walk(start, 0, opf_dir, nav_file, &mut entries);
    entries
}

const SKIP_TAGS: &[&str] = &[
    "script", "style", "head", "noscript", "svg", "form", "button",
];

fn is_scene_break_text(text: &str) -> bool {
    let nonspace: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if nonspace.len() < 3 {
        return false;
    }
    let first = nonspace[0];
    matches!(first, '*' | '-' | '•' | '·' | '…') && nonspace.iter().all(|&c| c == first)
}

/// A section under construction (ids are assigned after the whole walk).
#[derive(Default)]
struct SectionBuilder {
    heading: String,
    blocks: Vec<RawBlock>,
}

enum RawBlock {
    Paragraph(String),
    Subheading(String),
    SceneBreak,
}

struct Walker<'a> {
    report: &'a mut ParseReport,
    /// TOC section-breaks for the current document: fragment id → heading.
    breaks: HashMap<String, String>,
    doc_start_heading: Option<String>,
    sections: Vec<SectionBuilder>,
    pending: String,
}

impl<'a> Walker<'a> {
    fn new(report: &'a mut ParseReport) -> Self {
        Walker {
            report,
            breaks: HashMap::new(),
            doc_start_heading: None,
            sections: Vec::new(),
            pending: String::new(),
        }
    }

    fn warn(&mut self, msg: impl Into<String>) {
        self.report.warnings.push(msg.into());
    }

    fn ensure_section(&mut self) {
        if self.sections.is_empty() {
            self.sections.push(SectionBuilder {
                heading: String::new(),
                blocks: Vec::new(),
            });
        }
    }

    fn start_section(&mut self, heading: String) {
        self.flush_pending();
        self.sections.push(SectionBuilder {
            heading,
            blocks: Vec::new(),
        });
    }

    fn current(&mut self) -> &mut SectionBuilder {
        self.ensure_section();
        self.sections.last_mut().expect("section exists")
    }

    fn flush_pending(&mut self) {
        let text = normalize_ws(&self.pending);
        self.pending.clear();
        if text.is_empty() {
            return;
        }
        self.ensure_section();
        if is_scene_break_text(&text) {
            self.current().blocks.push(RawBlock::SceneBreak);
        } else {
            self.current().blocks.push(RawBlock::Paragraph(text));
        }
    }

    /// Collect inline text of a subtree, skipping noteref anchors/footnotes/tables.
    fn collect_text(&mut self, node: ego_tree::NodeRef<'_, Node>) -> String {
        let mut out = String::new();
        self.collect_into(node, &mut out);
        out
    }

    fn collect_into(&mut self, node: ego_tree::NodeRef<'_, Node>, out: &mut String) {
        match node.value() {
            Node::Text(t) => out.push_str(&t.text),
            Node::Element(el) => {
                let et = epub_type(el);
                let tokens: Vec<&str> = et.split_whitespace().collect();
                if tokens.contains(&"noteref") {
                    return;
                }
                if tokens.contains(&"footnote") || tokens.contains(&"endnote") {
                    self.report.dropped_footnotes += 1;
                    return;
                }
                if matches!(tag_of(el).as_str(), "table" | "img" | "image") {
                    return;
                }
                if tag_of(el) == "br" {
                    out.push(' ');
                    return;
                }
                for child in node.children() {
                    self.collect_into(child, out);
                }
            }
            _ => {
                for child in node.children() {
                    self.collect_into(child, out);
                }
            }
        }
    }

    fn visit(&mut self, node: ego_tree::NodeRef<'_, Node>) {
        match node.value() {
            Node::Text(t) => {
                self.pending.push_str(&t.text);
            }
            Node::Element(el) => {
                let name = tag_of(el);
                if SKIP_TAGS.contains(&name.as_str()) {
                    return;
                }
                let et = epub_type(el);
                let etokens: Vec<&str> = et.split_whitespace().collect();
                if etokens.iter().any(|t| *t == "footnote" || *t == "endnote") {
                    self.report.dropped_footnotes += 1;
                    return;
                }
                if name == "table" {
                    self.flush_pending();
                    self.report.skipped_tables += 1;
                    return;
                }
                if name == "img" || name == "image" {
                    self.report.skipped_images += 1;
                    return;
                }
                // TOC anchor break?
                if let Some(id) = elem_id(el) {
                    if let Some(heading) = self.breaks.remove(&id) {
                        self.start_section(heading);
                        // fall through: element itself may be a heading etc.
                    }
                }
                match name.as_str() {
                    "h1" => {
                        self.flush_pending();
                        let text = normalize_ws(&self.collect_text(node));
                        self.ensure_section();
                        let cur = self.sections.last_mut().expect("section");
                        if cur.blocks.is_empty() && cur.heading.is_empty() {
                            cur.heading = text;
                        } else if cur.blocks.is_empty() && cur.heading.eq_ignore_ascii_case(&text) {
                            // TOC already named this section after its h1; don't duplicate it as a block.
                        } else if !text.is_empty() {
                            cur.blocks.push(RawBlock::Subheading(text));
                        }
                    }
                    "h2" | "h3" | "h4" | "h5" | "h6" => {
                        self.flush_pending();
                        let text = normalize_ws(&self.collect_text(node));
                        if !text.is_empty() {
                            self.current().blocks.push(RawBlock::Subheading(text));
                        }
                    }
                    "hr" => {
                        self.flush_pending();
                        self.current().blocks.push(RawBlock::SceneBreak);
                    }
                    "p" | "li" | "dt" | "dd" | "pre" | "figcaption" | "caption" => {
                        self.flush_pending();
                        let text = normalize_ws(&self.collect_text(node));
                        if !text.is_empty() {
                            if is_scene_break_text(&text) {
                                self.current().blocks.push(RawBlock::SceneBreak);
                            } else {
                                self.current().blocks.push(RawBlock::Paragraph(text));
                            }
                        }
                    }
                    "div" | "section" | "article" | "main" | "header" | "footer" | "blockquote"
                    | "ul" | "ol" | "dl" | "figure" | "body" | "html" | "aside" | "nav" => {
                        // nav handled doc-level; a stray nav inside content: skip its lists
                        if name == "nav" {
                            return;
                        }
                        self.flush_pending();
                        for child in node.children() {
                            self.visit(child);
                        }
                        self.flush_pending();
                    }
                    "br" => {
                        self.pending.push(' ');
                    }
                    _ => {
                        // inline or unknown: fold children (text accrues to pending)
                        for child in node.children() {
                            // noteref anchors contribute no text
                            if let Node::Element(cel) = child.value() {
                                let cet = epub_type(cel);
                                if cet.split_whitespace().any(|t| t == "noteref") {
                                    continue;
                                }
                            }
                            self.visit(child);
                        }
                    }
                }
            }
            _ => {
                for child in node.children() {
                    self.visit(child);
                }
            }
        }
    }
}

// Heading classification helpers -------------------------------------------------

fn heading_starts_back(heading: &str) -> bool {
    let h = heading.trim().to_ascii_lowercase();
    [
        "index",
        "bibliography",
        "references",
        "glossary",
        "about the author",
    ]
    .iter()
    .any(|k| h == *k || h.starts_with(&format!("{k} ")))
}

fn heading_is_front_matter(heading: &str) -> bool {
    let h = heading.trim().to_ascii_lowercase();
    [
        "title page",
        "copyright",
        "contents",
        "table of contents",
        "dedication",
        "epigraph",
        "cover",
        "praise for",
        "half title",
    ]
    .iter()
    .any(|k| h.starts_with(k))
}

pub(crate) fn heading_is_chapter(heading: &str) -> bool {
    let h = heading.trim().to_ascii_lowercase();
    for kw in ["chapter", "part", "book"] {
        if let Some(rest) = h.strip_prefix(kw) {
            let rest = rest.trim_start();
            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                return true;
            }
            // roman numerals / spelled-out numbers common in headings
            let first = rest
                .split(|c: char| !c.is_ascii_alphabetic())
                .next()
                .unwrap_or("");
            if !first.is_empty() && first.chars().all(|c| "ivxlcdm".contains(c)) {
                return true;
            }
            // Spelled-out numbers ("Part One", "Chapter Twelve") count too.
            const SPELLED: &[&str] = &[
                "one",
                "two",
                "three",
                "four",
                "five",
                "six",
                "seven",
                "eight",
                "nine",
                "ten",
                "eleven",
                "twelve",
                "thirteen",
                "fourteen",
                "fifteen",
                "sixteen",
                "seventeen",
                "eighteen",
                "nineteen",
                "twenty",
            ];
            if SPELLED.contains(&first) {
                return true;
            }
            if !first.is_empty() && first.len() > 1 && kw == "chapter" {
                return true;
            }
        }
    }
    false
}

pub(crate) fn classify_kinds(sections: &mut [Section]) {
    if sections.is_empty() {
        return;
    }
    // Body start: first chapter-pattern heading if any; else the first
    // section that is neither front-matter-keyword nor headingless.
    let chapter_idxs: Vec<usize> = sections
        .iter()
        .enumerate()
        .filter(|(_, s)| heading_is_chapter(&s.heading))
        .map(|(i, _)| i)
        .collect();
    let body_start = chapter_idxs.first().copied().unwrap_or_else(|| {
        sections
            .iter()
            .position(|s| !heading_is_front_matter(&s.heading) && !s.heading.is_empty())
            .unwrap_or(0)
    });
    // Back matter: first index/bibliography-style heading AFTER body start
    // with no chapter-pattern heading following it. (A back-keyword in front
    // matter — e.g. an "About the Author" page before Chapter 1 — must not
    // flip the whole book to back matter; textbook PDFs do this.)
    let last_chapter = chapter_idxs.last().copied();
    let mut back_start: Option<usize> = None;
    for (i, s) in sections.iter().enumerate().skip(body_start + 1) {
        if heading_starts_back(&s.heading) && last_chapter.is_none_or(|lc| i > lc) {
            back_start = Some(i);
            break;
        }
    }
    for (i, s) in sections.iter_mut().enumerate() {
        s.kind = match back_start {
            Some(b) if i >= b => SectionKind::Back,
            _ if i < body_start => SectionKind::Front,
            _ => SectionKind::Body,
        };
    }
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// Parse an EPUB file from disk.
pub fn parse_epub_path(path: &Path) -> Result<(CanonicalBook, ParseReport)> {
    let bytes = std::fs::read(path)?;
    parse_epub_bytes(&bytes)
}

/// Parse an EPUB from memory.
pub fn parse_epub_bytes(bytes: &[u8]) -> Result<(CanonicalBook, ParseReport)> {
    let mut report = ParseReport::default();
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;

    // name → index map for O(1) entry access (names can repeat in theory;
    // first occurrence wins)
    let mut index: HashMap<String, usize> = HashMap::new();
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        if let Ok(name) = file.name() {
            index.entry(name.into_owned()).or_insert(i);
        }
    }
    let read_entry =
        |archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str| -> Result<Vec<u8>> {
            let idx = *index
                .get(name)
                .ok_or_else(|| EpubError::MissingEntry(name.to_string()))?;
            let mut file = archive.by_index(idx)?;
            let mut buf = Vec::with_capacity(file.size() as usize);
            file.read_to_end(&mut buf)?;
            Ok(buf)
        };

    let container = read_entry(&mut archive, "META-INF/container.xml")?;
    let opf_path = parse_container(&container)?;
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    let opf_bytes = read_entry(&mut archive, &opf_path)?;
    let opf = parse_opf(&opf_bytes)?;

    if opf.spine.is_empty() {
        return Err(EpubError::Invalid("spine is empty".into()));
    }

    // Resolve TOC: EPUB3 nav property first, then NCX via spine toc attr.
    let mut toc: Vec<TocEntry> = Vec::new();
    let nav_item = opf
        .manifest
        .iter()
        .find(|(_, (_, _, props))| props.split_whitespace().any(|p| p == "nav"))
        .map(|(id, v)| (id.clone(), v.clone()));
    if let Some((_, (href, _, _))) = &nav_item {
        let nav_file = resolve_href(&opf_dir, href);
        if let Ok(nav_bytes) = read_entry(&mut archive, &nav_file) {
            let html = Html::parse_document(&String::from_utf8_lossy(&nav_bytes));
            toc = collect_nav_toc(&html, &opf_dir, &nav_file);
        }
    }
    if toc.is_empty() {
        if let Some(ncx_id) = &opf.toc_id {
            if let Some((href, _, _)) = opf.manifest.get(ncx_id) {
                let ncx_file = resolve_href(&opf_dir, href);
                if let Ok(ncx_bytes) = read_entry(&mut archive, &ncx_file) {
                    toc = parse_ncx(&ncx_bytes, &opf_dir)?;
                }
            }
        }
    }
    if toc.is_empty() {
        warn(
            &mut report,
            "no usable table of contents found; sections derived from headings",
        );
    }

    // Group TOC breaks by file (document order preserved as listed).
    let mut breaks_by_file: HashMap<String, Vec<TocEntry>> = HashMap::new();
    for e in &toc {
        breaks_by_file
            .entry(e.file.clone())
            .or_default()
            .push(e.clone());
    }

    // Walk spine documents in order. The walker mutably borrows `report`
    // for the whole walk; it is scoped so sections can be taken out after.
    let built_sections: Vec<SectionBuilder> = {
        let mut walker = Walker::new(&mut report);
        for idref in &opf.spine {
            let Some((href, media_type, _)) = opf.manifest.get(idref) else {
                walker.warn(format!("spine itemref {idref} not in manifest"));
                continue;
            };
            if !media_type.contains("html") && !media_type.contains("xml") {
                continue;
            }
            let file = resolve_href(&opf_dir, href);
            let Ok(doc_bytes) = read_entry(&mut archive, &file) else {
                walker.warn(format!("spine document missing from archive: {file}"));
                continue;
            };
            walker.report.spine_docs += 1;
            let html_text = String::from_utf8_lossy(&doc_bytes);
            let html = Html::parse_document(&html_text);
            if is_toc_document(&html) {
                continue; // the contents listing contributes no blocks
            }

            // Per-document TOC breaks.
            let doc_breaks = breaks_by_file.remove(&file).unwrap_or_default();
            walker.breaks.clear();
            walker.doc_start_heading = None;
            for (i, e) in doc_breaks.iter().enumerate() {
                match &e.fragment {
                    Some(frag) => {
                        walker.breaks.insert(frag.clone(), e.label.clone());
                    }
                    None => {
                        if i == 0 {
                            walker.doc_start_heading = Some(e.label.clone());
                        } else {
                            // Subsequent fragment-less entries for the same file
                            // cannot be located; keep the first as doc start.
                            walker.warn(format!("toc entry without anchor in {file}: {}", e.label));
                        }
                    }
                }
            }
            if let Some(heading) = &walker.doc_start_heading {
                walker.start_section(heading.clone());
            } else if walker.sections.is_empty() {
                walker.start_section(String::new());
            }

            // Find <body> if present, else walk the whole tree.
            let body_root = html
                .tree
                .root()
                .descendants()
                .find(|n| elem_name(n.value()).as_deref() == Some("body"))
                .map(|n| n.id());
            match body_root {
                Some(id) => {
                    if let Some(node) = html.tree.get(id) {
                        walker.visit(node);
                    }
                }
                None => {
                    walker.visit(html.tree.root().first_child().expect("html root"));
                }
            }
            walker.flush_pending();
        }
        std::mem::take(&mut walker.sections)
    };

    // Leftover TOC files not in spine: worth a warning (chapter list drift).
    for f in breaks_by_file.keys() {
        warn(
            &mut report,
            format!("toc entries reference non-spine document: {f}"),
        );
    }
    if report.spine_docs == 0 {
        return Err(EpubError::Invalid("no readable spine documents".into()));
    }

    // Assemble sections, assign stable block ids in document order.
    let mut sections: Vec<Section> = Vec::new();
    let mut next_id: u32 = 0;
    for sb in &built_sections {
        let mut blocks = Vec::with_capacity(sb.blocks.len());
        for rb in &sb.blocks {
            let id = next_id;
            next_id += 1;
            blocks.push(match rb {
                RawBlock::Paragraph(t) => Block::Paragraph {
                    id,
                    text: t.clone(),
                },
                RawBlock::Subheading(t) => Block::Subheading {
                    id,
                    text: t.clone(),
                },
                RawBlock::SceneBreak => Block::SceneBreak { id },
            });
        }
        sections.push(Section {
            index: sections.len(),
            heading: sb.heading.clone(),
            kind: SectionKind::Body, // provisional; classify_kinds fixes it
            blocks,
        });
    }
    // Drop wholly empty sections except keep at least book structure honest:
    // heading-only sections stay (TOC fidelity), block-less leading section goes.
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

    classify_kinds(&mut sections);

    let title = opf
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            sections
                .iter()
                .find(|s| !s.heading.trim().is_empty())
                .map(|s| s.heading.clone())
        })
        .unwrap_or_else(|| "Untitled".to_string());

    // Stable book_id from content (same file → same id; Sprint 3 file_hash reuses this).
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let book_id = format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    );

    Ok((
        CanonicalBook {
            book_id,
            title,
            author: opf.author,
            source_format: SourceFormat::Epub,
            detected_mood: "neutral_warm".to_string(),
            sections,
        },
        report,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SectionKind;
    use std::io::Write;

    /// Build a minimal self-made EPUB in memory (stored entries, no compression).
    fn fixture_epub() -> Vec<u8> {
        fn add(w: &mut zip::ZipWriter<Cursor<Vec<u8>>>, name: &str, content: &str) {
            w.start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            w.write_all(content.as_bytes()).unwrap();
        }
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        add(&mut w, "mimetype", "application/epub+zip");
        add(
            &mut w,
            "META-INF/container.xml",
            r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
        );
        add(
            &mut w,
            "OEBPS/content.opf",
            r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="id" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">fixture-1</dc:identifier>
    <dc:title>Fixture Book</dc:title>
    <dc:creator>Fixture Author</dc:creator>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"#,
        );
        add(
            &mut w,
            "OEBPS/nav.xhtml",
            r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Contents</title></head><body>
<nav epub:type="toc"><ol>
<li><a href="ch1.xhtml#copyright">Copyright Page</a></li>
<li><a href="ch1.xhtml#chap1">Chapter 1: Beginnings</a></li>
<li><a href="ch1.xhtml#mid">Chapter 2: Middles</a></li>
<li><a href="ch2.xhtml">Chapter 3: Ends</a></li>
<li><a href="ch2.xhtml#index">Index</a></li>
</ol></nav>
</body></html>"#,
        );
        add(
            &mut w,
            "OEBPS/ch1.xhtml",
            r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Ch1</title></head><body>
<h1 id="copyright">Copyright Page</h1>
<p>Copyright fixture words here.</p>
<h1 id="chap1">Chapter 1: Beginnings</h1>
<p>First para text.<a epub:type="noteref" href="ch1.xhtml#fn1">1</a> Continues here after the marker.</p>
<p>***</p>
<h2>Interlude Heading</h2>
<p id="mid">Mid chapter opening paragraph.</p>
<aside epub:type="footnote"><p>Footnote body should be dropped entirely.</p></aside>
<table><tr><td>table cell text</td></tr></table>
<div><img src="pic.jpg" alt="a picture"/></div>
<p>After the table paragraph.</p>
</body></html>"#,
        );
        add(
            &mut w,
            "OEBPS/ch2.xhtml",
            r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>Ch2</title></head><body>
<h1>Chapter 3: Ends</h1>
<p>Closing paragraph one.</p>
<p>Closing paragraph two.</p>
<h1 id="index">Index</h1>
<p>Index entry apple.</p>
</body></html>"#,
        );
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn parses_fixture_into_sections_and_blocks() {
        let (book, report) = parse_epub_bytes(&fixture_epub()).expect("fixture parses");
        assert_eq!(book.title, "Fixture Book");
        assert_eq!(book.author.as_deref(), Some("Fixture Author"));
        assert_eq!(book.source_format, SourceFormat::Epub);

        let headings: Vec<&str> = book.sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(
            headings,
            vec![
                "Copyright Page",
                "Chapter 1: Beginnings",
                "Chapter 2: Middles",
                "Chapter 3: Ends",
                "Index"
            ]
        );
        let kinds: Vec<SectionKind> = book.sections.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            vec![
                SectionKind::Front,
                SectionKind::Body,
                SectionKind::Body,
                SectionKind::Body,
                SectionKind::Back
            ]
        );

        // Block ids unique, sequential, in document order.
        let mut ids: Vec<u32> = Vec::new();
        for sec in &book.sections {
            for b in &sec.blocks {
                ids.push(b.id());
            }
        }
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted, "ids in document order");
        assert_eq!(
            ids.windows(2).filter(|w| w[0] == w[1]).count(),
            0,
            "no duplicate ids"
        );

        // noteref marker dropped, sentence rejoined
        let all_text: Vec<String> = book
            .sections
            .iter()
            .flat_map(|s| s.blocks.iter())
            .filter_map(|b| b.text().map(str::to_string))
            .collect();
        assert!(
            all_text
                .iter()
                .any(|t| t == "First para text. Continues here after the marker."),
            "paragraphs: {all_text:?}"
        );
        assert!(
            !all_text.iter().any(|t| t.contains("Footnote body")),
            "footnote dropped"
        );
        assert!(
            !all_text.iter().any(|t| t.contains("table cell")),
            "table dropped"
        );
        assert!(report.dropped_footnotes >= 1, "report: {report:?}");
        assert_eq!(report.skipped_tables, 1);
        assert_eq!(report.skipped_images, 1);

        // scene break + subheading present in chapter 1
        let ch1 = &book.sections[1];
        assert!(
            ch1.blocks.iter().any(|b| b.is_scene_break()),
            "scene break in ch1"
        );
        assert!(
            ch1.blocks
                .iter()
                .any(|b| b.is_subheading() && b.text() == Some("Interlude Heading")),
            "subheading in ch1"
        );
    }

    #[test]
    fn paragraph_level_scene_break_pattern() {
        for (text, want) in [
            ("***", true),
            ("---", true),
            ("* * *", true),
            ("A normal sentence.", false),
            ("**", false),
            ("Wait — really?", false),
        ] {
            assert_eq!(is_scene_break_text(text), want, "{text:?}");
        }
    }

    #[test]
    fn href_resolution_handles_dot_segments() {
        assert_eq!(
            resolve_href("OEBPS", "Text/ch1.xhtml"),
            "OEBPS/Text/ch1.xhtml"
        );
        assert_eq!(resolve_href("OEBPS/sub", "../ch1.xhtml"), "OEBPS/ch1.xhtml");
        // resolve_href does not strip fragments (callers split_fragment first)
        assert_eq!(resolve_href("", "ch1.xhtml#frag"), "ch1.xhtml#frag");
        assert_eq!(percent_decode("a%20b"), "a b");
    }
}
