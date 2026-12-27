//! Optional local Ollama intelligence (architecture §4.5, Sprint 6).
//!
//! Zero-dependency HTTP/1.1 client restricted to the local Ollama server
//! (§8.6: no network except local Ollama). Every entry point degrades
//! gracefully (`Option` / `Err`): offline, slow, error status, malformed or
//! off-spec JSON all mean "use the fallback", never a failed import/render.

use crate::model::CanonicalBook;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

pub const DEFAULT_BASE_URL: &str = "http://localhost:11434";
/// Connection check budget (§4.5: 500 ms).
pub const CHECK_TIMEOUT: Duration = Duration::from_millis(500);
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Cut-assist picks only among offered candidates with a short budget.
pub const CUT_TIMEOUT: Duration = Duration::from_secs(12);

/// Mood presets (§4.5). Must match the UI gradient map / cover art moods.
pub const MOODS: &[&str] = &[
    "neutral_warm",
    "horror_dark",
    "adventure_pulse",
    "scifi_synth",
    "mystery_noir",
    "study_lofi",
];

const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_HEADER: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct OllamaConfig {
    pub base_url: String,
    pub model: String,
    pub timeout: Duration,
}

impl OllamaConfig {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        OllamaConfig {
            base_url: base_url.into(),
            model: model.into(),
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

// --- localhost-only HTTP -------------------------------------------------------

struct Endpoint {
    host: String,
    port: u16,
    base_path: String,
    /// Host header value (authority as written).
    authority: String,
}

/// Parse and validate an Ollama base URL. Only `http://localhost`,
/// `127.0.0.1` and `[::1]` are allowed (hard rule: no non-local network).
fn parse_local_url(base_url: &str) -> Result<Endpoint, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| "Ollama URL must start with http:// (local only)".to_string())?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err("Ollama URL has no host".into());
    }
    let (host, port_str) = if let Some(inner) = authority.strip_prefix('[') {
        let end = inner
            .find(']')
            .ok_or_else(|| "invalid IPv6 host in Ollama URL".to_string())?;
        let after = &inner[end + 1..];
        (&inner[..end], after.strip_prefix(':').unwrap_or("11434"))
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, p)
    } else {
        (authority, "11434")
    };
    let host_lc = host.to_ascii_lowercase();
    if !matches!(host_lc.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return Err(format!(
            "Ollama URL must point at localhost (got '{base_url}'); only local Ollama is allowed"
        ));
    }
    let port: u16 = port_str
        .parse()
        .map_err(|_| format!("invalid port in Ollama URL '{base_url}'"))?;
    Ok(Endpoint {
        host: host_lc,
        port,
        base_path: path.to_string(),
        authority: authority.to_string(),
    })
}

pub fn validate_base_url(base_url: &str) -> Result<(), String> {
    parse_local_url(base_url).map(|_| ())
}

struct HttpResponse {
    status: u16,
    body: String,
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn remaining(deadline: Instant) -> Result<Duration, String> {
    let now = Instant::now();
    if now >= deadline {
        Err("Ollama request timed out".into())
    } else {
        Ok((deadline - now).max(Duration::from_millis(1)))
    }
}

fn read_more(
    stream: &mut TcpStream,
    tmp: &mut [u8],
    buf: &mut Vec<u8>,
    deadline: Instant,
) -> Result<usize, String> {
    loop {
        let rem = remaining(deadline)?;
        stream.set_read_timeout(Some(rem)).ok();
        match stream.read(tmp) {
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                return Ok(n);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                return Err("Ollama request timed out".into())
            }
            Err(e) => return Err(format!("read Ollama response: {e}")),
        }
    }
}

/// Decode an HTTP chunked body. `Ok(None)` = need more bytes.
fn decode_chunked(data: &[u8]) -> Result<Option<(Vec<u8>, usize)>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let Some(rel) = find_subslice(&data[pos..], b"\r\n") else {
            return Ok(None);
        };
        let line = std::str::from_utf8(&data[pos..pos + rel])
            .map_err(|_| "bad chunked encoding".to_string())?;
        let size_part = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_part, 16)
            .map_err(|_| "bad chunk size in Ollama response".to_string())?;
        pos += rel + 2;
        if size == 0 {
            if data.get(pos..pos + 2) == Some(b"\r\n") {
                return Ok(Some((out, pos + 2)));
            }
            if let Some(t) = find_subslice(&data[pos..], b"\r\n\r\n") {
                return Ok(Some((out, pos + t + 4)));
            }
            return Ok(None);
        }
        if out.len() + size > MAX_BODY {
            return Err("Ollama response too large".into());
        }
        if data.len() < pos + size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&data[pos..pos + size]);
        if &data[pos + size..pos + size + 2] != b"\r\n" {
            return Err("bad chunk terminator in Ollama response".into());
        }
        pos += size + 2;
    }
}

fn http_request(
    method: &str,
    base_url: &str,
    path: &str,
    body: Option<&str>,
    timeout: Duration,
) -> Result<HttpResponse, String> {
    let ep = parse_local_url(base_url)?;
    let deadline = Instant::now() + timeout;
    let addrs: Vec<_> = (ep.host.as_str(), ep.port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve Ollama host: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err("could not resolve Ollama host".into());
    }
    let mut stream = None;
    let mut last_err = String::new();
    for addr in addrs {
        let rem = remaining(deadline)?;
        match TcpStream::connect_timeout(&addr, rem.min(Duration::from_millis(800))) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let mut stream =
        stream.ok_or_else(|| format!("Ollama is not reachable at {base_url} ({last_err})"))?;
    stream.set_nodelay(true).ok();

    let mut req = format!(
        "{method} {}{path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n",
        ep.base_path, ep.authority
    );
    let payload = body.unwrap_or("");
    if method == "POST" {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!(
            "Content-Length: {}\r\n\r\n{payload}",
            payload.len()
        ));
    } else {
        req.push_str("\r\n");
    }
    stream.set_write_timeout(Some(remaining(deadline)?)).ok();
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("write Ollama request: {e}"))?;
    stream.flush().ok();

    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_HEADER {
            return Err("Ollama response headers too large".into());
        }
        let n = read_more(&mut stream, &mut tmp, &mut buf, deadline)?;
        if n == 0 {
            return Err("connection closed before Ollama response headers".into());
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "bad HTTP status line from Ollama".to_string())?;
    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if key == "content-length" {
            content_length = val.parse().ok();
        } else if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }

    let body_bytes: Vec<u8> = if chunked {
        loop {
            match decode_chunked(&buf[header_end..])? {
                Some((out, _used)) => break out,
                None => {
                    let n = read_more(&mut stream, &mut tmp, &mut buf, deadline)?;
                    if n == 0 {
                        return Err("truncated chunked response from Ollama".into());
                    }
                    if buf.len() - header_end > MAX_BODY + MAX_HEADER {
                        return Err("Ollama response too large".into());
                    }
                }
            }
        }
    } else if let Some(len) = content_length {
        if len > MAX_BODY {
            return Err("Ollama response too large".into());
        }
        while buf.len() - header_end < len {
            let n = read_more(&mut stream, &mut tmp, &mut buf, deadline)?;
            if n == 0 {
                return Err("truncated response from Ollama".into());
            }
        }
        buf[header_end..header_end + len].to_vec()
    } else {
        loop {
            if buf.len() - header_end > MAX_BODY {
                return Err("Ollama response too large".into());
            }
            let n = read_more(&mut stream, &mut tmp, &mut buf, deadline)?;
            if n == 0 {
                break;
            }
        }
        buf[header_end..].to_vec()
    };
    Ok(HttpResponse {
        status,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    })
}

fn snippet(s: &str, max: usize) -> String {
    let cut: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        format!("{cut}…")
    } else {
        cut
    }
}

// --- Ollama REST API -----------------------------------------------------------

#[derive(Deserialize)]
struct TagsResponse {
    #[serde(default)]
    models: Vec<TagModel>,
}

#[derive(Deserialize)]
struct TagModel {
    #[serde(default)]
    name: String,
    #[serde(default)]
    model: String,
}

/// `GET /api/tags` → installed model names. Used for the Settings dropdown
/// and the 500 ms online check.
pub fn list_models(base_url: &str, timeout: Duration) -> Result<Vec<String>, String> {
    let resp = http_request("GET", base_url, "/api/tags", None, timeout)?;
    if resp.status != 200 {
        return Err(format!(
            "Ollama /api/tags returned HTTP {}: {}",
            resp.status,
            snippet(&resp.body, 200)
        ));
    }
    let tags: TagsResponse = serde_json::from_str(&resp.body)
        .map_err(|e| format!("bad JSON from Ollama /api/tags: {e}"))?;
    Ok(tags
        .models
        .into_iter()
        .map(|m| if m.name.is_empty() { m.model } else { m.name })
        .filter(|n| !n.is_empty())
        .collect())
}

pub fn is_online(base_url: &str) -> bool {
    list_models(base_url, CHECK_TIMEOUT).is_ok()
}

#[derive(Serialize)]
struct GenerateRequest<'a> {
    model: &'a str,
    prompt: &'a str,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'a str>,
    options: GenerateOptions,
}

#[derive(Serialize)]
struct GenerateOptions {
    temperature: f32,
}

#[derive(Deserialize)]
struct GenerateResponse {
    #[serde(default)]
    response: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// `POST /api/generate` (non-streaming). Returns the raw text response.
pub fn generate(
    base_url: &str,
    model: &str,
    prompt: &str,
    format_json: bool,
    timeout: Duration,
) -> Result<String, String> {
    if model.trim().is_empty() {
        return Err("no Ollama model selected".into());
    }
    let req = GenerateRequest {
        model,
        prompt,
        stream: false,
        format: format_json.then_some("json"),
        options: GenerateOptions { temperature: 0.2 },
    };
    let payload = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    let resp = http_request("POST", base_url, "/api/generate", Some(&payload), timeout)?;
    if resp.status != 200 {
        return Err(format!(
            "Ollama /api/generate returned HTTP {}: {}",
            resp.status,
            snippet(&resp.body, 200)
        ));
    }
    let parsed: GenerateResponse = serde_json::from_str(&resp.body)
        .map_err(|e| format!("bad JSON from Ollama /api/generate: {e}"))?;
    if let Some(err) = parsed.error {
        return Err(format!("Ollama error: {err}"));
    }
    parsed
        .response
        .ok_or_else(|| "Ollama response had no 'response' field".into())
}

// --- shared text helpers -------------------------------------------------------

/// First `max_words` words of the book's readable blocks, space-joined.
pub fn book_sample_text(book: &CanonicalBook, max_words: usize) -> String {
    let mut words: Vec<&str> = Vec::new();
    'outer: for sec in &book.sections {
        for b in &sec.blocks {
            if let Some(text) = b.text() {
                for w in text.split_whitespace() {
                    words.push(w);
                    if words.len() >= max_words {
                        break 'outer;
                    }
                }
            }
        }
    }
    words.join(" ")
}

/// Section headings joined as a compact table of contents.
pub fn book_toc(book: &CanonicalBook, max_headings: usize) -> String {
    book.sections
        .iter()
        .filter(|s| !s.heading.trim().is_empty())
        .take(max_headings)
        .map(|s| s.heading.trim().to_string())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn first_words(text: &str, max_words: usize) -> String {
    text.split_whitespace()
        .take(max_words)
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// --- mood detection (§4.5) -----------------------------------------------------

/// Prompt: first 1,200 words + TOC, JSON `{"mood": "...", "palette": "..."}`.
pub fn mood_prompt(book: &CanonicalBook) -> String {
    format!(
        "You classify the mood of a book for background ambience and cover art.\n\
         Choose exactly one mood preset from this list: {}.\n\
         Return ONLY JSON like {{\"mood\":\"study_lofi\",\"palette\":\"#1e293b\"}} with no other text.\n\n\
         TITLE: {}\nAUTHOR: {}\nTABLE OF CONTENTS: {}\n\nFIRST 1200 WORDS:\n{}",
        MOODS.join(", "),
        book.title,
        book.author.as_deref().unwrap_or(""),
        book_toc(book, 40),
        book_sample_text(book, 1200)
    )
}

/// Validate the model's answer against the mood presets. Tolerates fenced
/// JSON or a plain mood word; anything else → `None`.
pub fn parse_mood(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let plain = trimmed
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '_')
        .to_ascii_lowercase();
    if MOODS.contains(&plain.as_str()) {
        return Some(plain);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end < start {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&trimmed[start..=end]).ok()?;
    let mood = v.get("mood")?.as_str()?.trim().to_ascii_lowercase();
    MOODS.contains(&mood.as_str()).then_some(mood)
}

const HEURISTIC_KEYWORDS: &[(&str, &[&str])] = &[
    (
        "mystery_noir",
        &[
            "murder",
            "detective",
            "mystery",
            "crime",
            "blood",
            "killer",
            "investigat",
            "corpse",
            "noir",
            "police",
        ],
    ),
    (
        "horror_dark",
        &[
            "horror",
            "haunted",
            "demon",
            "exorcis",
            "vampire",
            "zombie",
            "nightmare",
            "ghost",
            "possessed",
            "monster",
            "curse",
        ],
    ),
    (
        "scifi_synth",
        &[
            "spaceship",
            "alien",
            "android",
            "robot",
            "artificial intelligence",
            "colony",
            "galaxy",
            "cyberpunk",
            "orbit",
            "space station",
            "time travel",
            "clone",
        ],
    ),
    (
        "adventure_pulse",
        &[
            "adventure",
            "journey",
            "quest",
            "treasure",
            "survival",
            "expedition",
            "dragon",
            "kingdom",
            "sword",
            "battle",
        ],
    ),
    (
        "study_lofi",
        &[
            "algorithm",
            "equation",
            "theorem",
            "textbook",
            "calculus",
            "physics",
            "chemistry",
            "biology",
            "economics",
            "mathematics",
            "exercise",
            "chapter",
            "definition",
            "figure",
        ],
    ),
];

/// Keyword fallback (§4.5): title/author + first words; default
/// `neutral_warm`. Highest keyword count wins, ties resolve in table order.
pub fn mood_heuristic(title: &str, author: Option<&str>, sample: &str) -> String {
    let haystack = format!("{} {} {}", title, author.unwrap_or(""), sample).to_lowercase();
    let word_count = haystack.split_whitespace().count().max(1) as f64;
    let mut best: Option<(&str, f64)> = None;
    for (mood, keywords) in HEURISTIC_KEYWORDS {
        let mut hits = 0usize;
        for kw in *keywords {
            hits += haystack.matches(kw).count();
        }
        // Density matters: a single "blood" in 1,200 words shouldn't beat
        // a text that is clearly about physics. Score = hits per 100 words,
        // with a small floor so one title keyword still counts.
        let score = (hits as f64) / word_count.sqrt();
        if hits > 0 && best.is_none_or(|(_, b)| score > b) {
            best = Some((mood, score));
        }
    }
    best.map(|(m, _)| m.to_string())
        .unwrap_or_else(|| "neutral_warm".to_string())
}

/// Ask Ollama for the mood; `Some(mood)` only when the reply validates.
pub fn detect_mood(cfg: &OllamaConfig, book: &CanonicalBook) -> Option<String> {
    let reply = generate(
        &cfg.base_url,
        &cfg.model,
        &mood_prompt(book),
        true,
        cfg.timeout,
    )
    .ok()?;
    parse_mood(&reply)
}

// --- punchy episode titles (§4.5) ----------------------------------------------

pub fn title_prompt(episode_text: &str) -> String {
    format!(
        "You write short podcast episode titles. Read the episode text below and write ONE \
         punchy, spoiler-light episode title of 4 to 6 words. No episode number, no quotes, \
         no trailing punctuation, no explanation. Output only the title.\n\nEPISODE TEXT:\n{}",
        first_words(episode_text, 1200)
    )
}

/// Sanitize/validate a model-proposed title. Anything off-spec → `None`
/// (the slicer title stays).
pub fn clean_title(raw: &str) -> Option<String> {
    let mut line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let lower = line.to_ascii_lowercase();
    for prefix in ["episode title:", "title:"] {
        if lower.starts_with(prefix) {
            line = line[prefix.len()..].trim();
            break;
        }
    }
    let title = line
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '“' | '”' | '‘' | '’' | '*' | '_' | '#' | '`'
                )
        })
        .trim_end_matches(['.', '!', '?', ':', ';', ','])
        .trim();
    if title.is_empty() || title.chars().count() > 80 {
        return None;
    }
    if !title.chars().any(|c| c.is_alphanumeric()) {
        return None;
    }
    let words = title.split_whitespace().count();
    if !(2..=10).contains(&words) {
        return None;
    }
    Some(title.to_string())
}

pub fn generate_title(cfg: &OllamaConfig, episode_text: &str) -> Option<String> {
    let reply = generate(
        &cfg.base_url,
        &cfg.model,
        &title_prompt(episode_text),
        false,
        cfg.timeout,
    )
    .ok()?;
    clean_title(&reply)
}

// --- "Previously on..." recap (Trap 13) ----------------------------------------

/// Prompt built ONLY from the previous episode's text (Trap 13).
pub fn recap_prompt(previous_episode_text: &str) -> String {
    format!(
        "You write short \"previously on\" recaps for an audiobook podcast. Using ONLY the \
         episode text below, without inventing anything that is not in it, write a spoiler-light \
         recap in exactly two short spoken sentences, at most 40 words total. Do not start with \
         \"Previously on\". Do not use quotes, lists or headings. Output only the two sentences.\n\n\
         EPISODE TEXT:\n{}",
        first_words(previous_episode_text, 3000)
    )
}

/// Split into sentences for recap validation (terminators followed by
/// whitespace/end, keeping closing quotes attached).
fn split_sentences_for_recap(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        cur.push(c);
        if matches!(c, '.' | '!' | '?') {
            let mut j = i + 1;
            while j < chars.len() && matches!(chars[j], '"' | '\'' | '”' | '’' | ')') {
                cur.push(chars[j]);
                j += 1;
            }
            let boundary = j >= chars.len() || chars[j].is_whitespace();
            if boundary {
                let s = cur.trim();
                if !s.is_empty() {
                    out.push(s.to_string());
                }
                cur.clear();
            }
            i = j;
            continue;
        }
        i += 1;
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// Strip a leading "Previously on …" phrase (the host already says it),
/// cap at two sentences and 45 words. Off-spec → `None` (skip the recap).
pub fn clean_recap(raw: &str) -> Option<String> {
    let mut cleaned = normalize_ws(raw);
    cleaned = cleaned
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”' | '‘' | '’'))
        .trim()
        .to_string();
    if cleaned.to_ascii_lowercase().starts_with("previously on") {
        let idx = cleaned.find([',', ':', '.', '!', '?', '—'])?;
        cleaned = cleaned[idx + 1..]
            .trim_start_matches([',', ':', ' ', '—', '-'])
            .to_string();
        if cleaned.is_empty() {
            return None;
        }
    }
    let sentences = split_sentences_for_recap(&cleaned);
    if sentences.is_empty() {
        return None;
    }
    let recap = sentences
        .iter()
        .take(2)
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let words = recap.split_whitespace().count();
    if !(5..=45).contains(&words) {
        return None;
    }
    Some(recap)
}

pub fn generate_recap(cfg: &OllamaConfig, previous_episode_text: &str) -> Option<String> {
    let reply = generate(
        &cfg.base_url,
        &cfg.model,
        &recap_prompt(previous_episode_text),
        false,
        cfg.timeout,
    )
    .ok()?;
    clean_recap(&reply)
}

// --- cut-point assist (§4.2) ---------------------------------------------------

/// One candidate break offered to the model. Positions come from the
/// slicer; the model only picks an index (it never invents block ids).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CutCandidate {
    pub end_block: u32,
    pub words_left: usize,
    pub words_right: usize,
    pub before: String,
    pub after: String,
}

pub fn cut_prompt(candidates: &[CutCandidate]) -> String {
    let mut s = String::from(
        "You are choosing the most natural episode break in an audiobook narration. For each \
         option you see the words just BEFORE and just AFTER the break. Pick the option that \
         gives the cleanest, most natural pause (end of a scene or thought, not mid-conversation \
         or mid-argument). Reply with ONLY the option number.\n\n",
    );
    for (i, c) in candidates.iter().enumerate() {
        s.push_str(&format!(
            "OPTION {}:\n... {} [BREAK] {} ...\n\n",
            i + 1,
            c.before,
            c.after
        ));
    }
    s.push_str("Best option number:");
    s
}

/// First integer in the reply, accepted only if it is `1..=options`.
pub fn parse_cut_choice(raw: &str, options: usize) -> Option<usize> {
    if options == 0 {
        return None;
    }
    let bytes = raw.as_bytes();
    let start = bytes.iter().position(u8::is_ascii_digit)?;
    let end = bytes[start..]
        .iter()
        .position(|b| !b.is_ascii_digit())
        .map_or(bytes.len(), |i| start + i);
    let num: usize = std::str::from_utf8(&bytes[start..end]).ok()?.parse().ok()?;
    if (1..=options).contains(&num) {
        Some(num - 1)
    } else {
        None
    }
}

/// Pick one of `candidates` (2+ options) via Ollama. The result is always
/// a valid index into `candidates` or `None`.
pub fn choose_cut(cfg: &OllamaConfig, candidates: &[CutCandidate]) -> Option<usize> {
    if candidates.len() < 2 {
        return None;
    }
    let reply = generate(
        &cfg.base_url,
        &cfg.model,
        &cut_prompt(candidates),
        false,
        cfg.timeout.min(CUT_TIMEOUT),
    )
    .ok()?;
    parse_cut_choice(&reply, candidates.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Section, SectionKind, SourceFormat};
    use std::net::TcpListener;
    use std::thread;

    fn mock_server(response: String) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).ok();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    break pos + 4;
                }
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break buf.len();
                }
                buf.extend_from_slice(&tmp[..n]);
            };
            let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
            let content_length: usize = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("Content-Length: ")
                        .or_else(|| l.strip_prefix("content-length: "))
                })
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            while buf.len() < header_end + content_length {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            s.write_all(response.as_bytes()).unwrap();
            s.flush().ok();
            String::from_utf8_lossy(&buf).into_owned()
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    fn http_ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    }

    fn generate_reply(text: &str) -> String {
        let body = serde_json::json!({ "response": text, "done": true }).to_string();
        http_ok(&body)
    }

    fn make_book() -> CanonicalBook {
        CanonicalBook {
            book_id: "b".into(),
            title: "The Hot Zone".into(),
            author: Some("Richard Preston".into()),
            source_format: SourceFormat::Pdf,
            detected_mood: "neutral_warm".into(),
            sections: vec![Section {
                index: 0,
                heading: "Part One".into(),
                kind: SectionKind::Body,
                blocks: vec![Block::Paragraph {
                    id: 0,
                    text: "Charles Monet was a loner.".into(),
                }],
            }],
        }
    }

    #[test]
    fn url_is_restricted_to_localhost() {
        assert!(validate_base_url("http://localhost:11434").is_ok());
        assert!(validate_base_url("http://127.0.0.1:11434/").is_ok());
        assert!(validate_base_url("http://[::1]:11434").is_ok());
        assert!(validate_base_url("http://example.com:11434").is_err());
        assert!(validate_base_url("https://localhost:11434").is_err());
        assert!(validate_base_url("http://localhost.evil.com:11434").is_err());
        assert!(validate_base_url("http://192.168.1.10:11434").is_err());
    }

    #[test]
    fn list_models_parses_tags_response() {
        let body = r#"{"models":[{"name":"qwen2.5:7b-instruct"},{"model":"llama3.1:8b"}]}"#;
        let (url, handle) = mock_server(http_ok(body));
        let models = list_models(&url, Duration::from_secs(2)).unwrap();
        assert_eq!(models, vec!["qwen2.5:7b-instruct", "llama3.1:8b"]);
        let req = handle.join().unwrap();
        assert!(req.starts_with("GET /api/tags HTTP/1.1"), "{req}");
    }

    #[test]
    fn generate_posts_json_and_reads_response() {
        let (url, handle) = mock_server(generate_reply("A Lonely Man"));
        let out = generate(&url, "m1", "Write a title", false, Duration::from_secs(2)).unwrap();
        assert_eq!(out, "A Lonely Man");
        let req = handle.join().unwrap();
        assert!(req.starts_with("POST /api/generate HTTP/1.1"), "{req}");
        assert!(req.contains("\"model\":\"m1\""), "{req}");
        assert!(req.contains("\"stream\":false"), "{req}");
        assert!(req.contains("\"prompt\":\"Write a title\""), "{req}");
        assert!(
            !req.contains("\"format\""),
            "no format for plain text: {req}"
        );
    }

    #[test]
    fn generate_json_format_flag() {
        let (url, handle) = mock_server(generate_reply("{\"mood\":\"study_lofi\"}"));
        let out = generate(&url, "m1", "p", true, Duration::from_secs(2)).unwrap();
        assert!(out.contains("study_lofi"));
        let req = handle.join().unwrap();
        assert!(req.contains("\"format\":\"json\""), "{req}");
    }

    #[test]
    fn chunked_response_is_decoded() {
        let body = r#"{"models":[{"name":"m"}]}"#;
        let mid = body.len() / 2;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            mid,
            &body[..mid],
            body.len() - mid,
            &body[mid..]
        );
        let (url, handle) = mock_server(resp);
        let models = list_models(&url, Duration::from_secs(2)).unwrap();
        assert_eq!(models, vec!["m"]);
        let _ = handle.join();
    }

    #[test]
    fn bad_json_and_error_status_are_errors() {
        let (url, h1) = mock_server(http_ok("not json"));
        assert!(list_models(&url, Duration::from_secs(2)).is_err());
        let _ = h1.join();

        let (url2, h2) = mock_server(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\nConnection: close\r\n\r\nboom"
                .to_string(),
        );
        let err = generate(&url2, "m", "p", false, Duration::from_secs(2)).unwrap_err();
        assert!(err.contains("500"), "{err}");
        let _ = h2.join();

        let (url3, h3) = mock_server(http_ok(r#"{"error":"model not found"}"#));
        let err = generate(&url3, "m", "p", false, Duration::from_secs(2)).unwrap_err();
        assert!(err.contains("model not found"), "{err}");
        let _ = h3.join();
    }

    #[test]
    fn offline_server_is_an_error_not_a_panic() {
        // Bind then drop to get a port with no listener.
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let url = format!("http://127.0.0.1:{port}");
        let err = list_models(&url, Duration::from_millis(300)).unwrap_err();
        assert!(!err.is_empty());
        assert!(generate(&url, "m", "p", false, Duration::from_millis(300)).is_err());
    }

    #[test]
    fn mood_heuristic_matches_architecture_examples() {
        assert_eq!(
            mood_heuristic("Physics", None, "an algorithm and a chapter"),
            "study_lofi"
        );
        assert_eq!(
            mood_heuristic("Night", None, "a murder covered in blood"),
            "mystery_noir"
        );
        assert_eq!(
            mood_heuristic("Quiet", None, "a calm day by the sea"),
            "neutral_warm"
        );
        assert_eq!(
            mood_heuristic("Dune", None, "the spaceship left orbit"),
            "scifi_synth"
        );
        assert_eq!(
            mood_heuristic("Dracula", None, "the vampire curse"),
            "horror_dark"
        );
        assert_eq!(
            mood_heuristic("Quest", None, "the dragon guarded the treasure"),
            "adventure_pulse"
        );
    }

    #[test]
    fn mood_prompt_and_parse_validate_presets() {
        let book = make_book();
        let p = mood_prompt(&book);
        assert!(
            p.contains("neutral_warm") && p.contains("study_lofi"),
            "{p}"
        );
        assert!(p.contains("The Hot Zone") && p.contains("Part One"), "{p}");
        assert!(p.contains("Charles Monet"), "{p}");
        assert_eq!(
            parse_mood(r##"{"mood":"scifi_synth","palette":"#1e293b"}"##).as_deref(),
            Some("scifi_synth")
        );
        assert_eq!(
            parse_mood("```json\n{\"mood\":\"mystery_noir\"}\n```").as_deref(),
            Some("mystery_noir")
        );
        assert_eq!(parse_mood("horror_dark").as_deref(), Some("horror_dark"));
        assert_eq!(parse_mood(r#"{"mood":"romance_pop"}"#), None);
        assert_eq!(parse_mood("I think it is a mystery"), None);
    }

    #[test]
    fn detect_mood_round_trip_and_bad_json_is_none() {
        let (url, h) = mock_server(generate_reply(r#"{"mood":"study_lofi"}"#));
        let cfg = OllamaConfig::new(url, "m");
        assert_eq!(
            detect_mood(&cfg, &make_book()).as_deref(),
            Some("study_lofi")
        );
        let _ = h.join();

        let (url2, h2) = mock_server(generate_reply("not json at all"));
        let cfg2 = OllamaConfig::new(url2, "m");
        assert_eq!(detect_mood(&cfg2, &make_book()), None);
        let _ = h2.join();
    }

    #[test]
    fn title_cleaning_enforces_quality_bar() {
        assert_eq!(
            clean_title("  \"A Lonely Man\"  ").as_deref(),
            Some("A Lonely Man")
        );
        assert_eq!(
            clean_title("Title: The Monkey Dies.").as_deref(),
            Some("The Monkey Dies")
        );
        assert_eq!(
            clean_title("**Out of the Forest**").as_deref(),
            Some("Out of the Forest")
        );
        assert_eq!(clean_title("One"), None, "too short");
        assert_eq!(
            clean_title("Word ".repeat(12).trim()),
            None,
            "too many words"
        );
        assert_eq!(clean_title("   "), None);
        assert_eq!(clean_title("!!!"), None);
        assert_eq!(clean_title("x".repeat(100).as_str()), None);
    }

    #[test]
    fn title_generation_round_trip() {
        let (url, h) = mock_server(generate_reply("Out of the Forest"));
        let cfg = OllamaConfig::new(url, "m");
        assert_eq!(
            generate_title(&cfg, "Charles Monet was a loner who lived by himself.").as_deref(),
            Some("Out of the Forest")
        );
        let req = h.join().unwrap();
        assert!(req.contains("4 to 6 words"), "{req}");
        assert!(req.contains("Charles Monet"), "{req}");
    }

    #[test]
    fn recap_cleaning_caps_and_strips_prefix() {
        let r = clean_recap("  Previously on The Hot Zone, Charles Monet drove to the hospital. He had a headache and felt sick.  ");
        assert_eq!(
            r.as_deref(),
            Some("Charles Monet drove to the hospital. He had a headache and felt sick.")
        );
        // Planner text capped at two sentences.
        let r = clean_recap(
            "One thing happened here. A second thing happened. A third thing happened.",
        );
        assert_eq!(
            r.as_deref(),
            Some("One thing happened here. A second thing happened.")
        );
        // Too long (>45 words) → skip.
        let long = "word ".repeat(23) + ". " + &"more ".repeat(23) + ".";
        assert_eq!(clean_recap(&long), None);
        assert_eq!(clean_recap(""), None);
        assert_eq!(clean_recap("Previously on, ."), None);
        assert_eq!(clean_recap("Too short."), None, "needs at least 5 words");
    }

    #[test]
    fn recap_prompt_uses_only_the_previous_text() {
        let p = recap_prompt("PREVIOUS EPISODE MARKER: Monet flew home. He collapsed.");
        assert!(p.contains("only",) || p.contains("ONLY"), "{p}");
        assert!(p.contains("PREVIOUS EPISODE MARKER"), "{p}");
        assert!(p.contains("two short spoken sentences"), "{p}");
        assert!(p.contains("40 words"), "{p}");
    }

    #[test]
    fn recap_generation_round_trip() {
        let (url, h) = mock_server(generate_reply(
            "Charles Monet was a loner in western Kenya. He drove a sick friend to hospital.",
        ));
        let cfg = OllamaConfig::new(url, "m");
        let recap = generate_recap(&cfg, "some previous text").unwrap();
        assert!(recap.starts_with("Charles Monet"), "{recap}");
        let _ = h.join();

        let (url2, h2) = mock_server(http_ok(r#"{"response": 42}"#));
        let cfg2 = OllamaConfig::new(url2, "m");
        assert_eq!(generate_recap(&cfg2, "x"), None);
        let _ = h2.join();
    }

    #[test]
    fn cut_choice_parses_only_valid_numbers() {
        assert_eq!(parse_cut_choice("2", 3), Some(1));
        assert_eq!(parse_cut_choice("Option 3.", 3), Some(2));
        assert_eq!(parse_cut_choice("1", 3), Some(0));
        assert_eq!(parse_cut_choice("5", 3), None);
        assert_eq!(parse_cut_choice("0", 3), None);
        assert_eq!(parse_cut_choice("none of these", 3), None);
        assert_eq!(parse_cut_choice("2", 0), None);
    }

    #[test]
    fn cut_prompt_lists_options_and_choice_round_trips() {
        let candidates = vec![
            CutCandidate {
                end_block: 5,
                words_left: 900,
                words_right: 1000,
                before: "the end of a quiet scene".into(),
                after: "A new morning began".into(),
            },
            CutCandidate {
                end_block: 7,
                words_left: 1100,
                words_right: 800,
                before: "\"But wait,\" she said".into(),
                after: "\"comes the twist\"".into(),
            },
        ];
        let (url, h) = mock_server(generate_reply("2"));
        let cfg = OllamaConfig::new(url, "m");
        assert_eq!(choose_cut(&cfg, &candidates), Some(1));
        let req = h.join().unwrap();
        assert!(req.contains("OPTION 1:"), "{req}");
        assert!(req.contains("OPTION 2:"), "{req}");
        assert!(req.contains("[BREAK]"), "{req}");
        assert!(req.contains("the end of a quiet scene"), "{req}");
        // Single candidate: no LLM call needed.
        assert_eq!(choose_cut(&cfg, &candidates[..1]), None);
    }

    #[test]
    fn choose_cut_rejects_out_of_range_answer() {
        let candidates = vec![
            CutCandidate {
                end_block: 1,
                words_left: 1,
                words_right: 1,
                before: "a".into(),
                after: "b".into(),
            },
            CutCandidate {
                end_block: 2,
                words_left: 1,
                words_right: 1,
                before: "c".into(),
                after: "d".into(),
            },
        ];
        let (url, h) = mock_server(generate_reply("9"));
        let cfg = OllamaConfig::new(url, "m");
        assert_eq!(choose_cut(&cfg, &candidates), None);
        let _ = h.join();
    }
}
