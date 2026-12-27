//! Episode render pipeline (Sprint 2): blocks → sanitize → chunk →
//! synthesize (host header + narrator body) → speech.wav → FFmpeg mix →
//! tagged MP3. One episode per call; the Sprint 3 queue drives this.

use crate::engine::{Engine, EngineConfig, TtsError, Voice, DEFAULT_HOST, DEFAULT_NARRATOR};
use crate::mixer::{self, MixError, MixOptions};
use bookcast_core::model::{Block, CanonicalBook, EpisodePlanItem};
use bookcast_core::sanitize::{chunk_paragraph, sanitize_paragraph, SanitizeOptions};
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Debug)]
pub enum RenderError {
    Tts(TtsError),
    Mix(MixError),
    Io(String),
    Message(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::Tts(e) => write!(f, "{e}"),
            RenderError::Mix(e) => write!(f, "{e}"),
            RenderError::Io(m) => write!(f, "io error: {m}"),
            RenderError::Message(m) => write!(f, "{m}"),
        }
    }
}
impl std::error::Error for RenderError {}
impl From<TtsError> for RenderError {
    fn from(e: TtsError) -> Self {
        RenderError::Tts(e)
    }
}
impl From<MixError> for RenderError {
    fn from(e: MixError) -> Self {
        RenderError::Mix(e)
    }
}
impl From<std::io::Error> for RenderError {
    fn from(e: std::io::Error) -> Self {
        RenderError::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, RenderError>;

#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub engine: EngineConfig,
    pub narrator: Voice,
    /// Host voice for the episode-title header; `None` skips the header.
    pub host: Option<Voice>,
    pub ambience: Option<PathBuf>,
    pub ambience_volume: f64,
    pub cover: Option<PathBuf>,
    /// Generate a per-episode cover (Sprint 5) when `cover` is None.
    pub generate_cover: bool,
    /// ffmpeg binary name/path (default "ffmpeg" on PATH).
    pub ffmpeg: String,
    /// Staging dir for speech.wav (created if missing; wav removed after).
    pub work_dir: PathBuf,
    pub pronunciation: Vec<(String, String)>,
    pub strip_citations: bool,
    /// Spoken "Previously on..." recap prepended after the title (Sprint 6).
    pub recap: Option<String>,
}

impl RenderOptions {
    pub fn new(engine: EngineConfig, work_dir: impl Into<PathBuf>) -> Self {
        RenderOptions {
            engine,
            narrator: DEFAULT_NARRATOR,
            host: Some(DEFAULT_HOST),
            ambience: None,
            ambience_volume: 0.12,
            cover: None,
            generate_cover: false,
            ffmpeg: "ffmpeg".into(),
            work_dir: work_dir.into(),
            pronunciation: Vec::new(),
            strip_citations: true,
            recap: None,
        }
    }
}

/// Spoken host intro: episode title, then — when a recap exists — "Previously
/// on {book}. {recap}". With no recap the episode starts directly with its
/// title (architecture §4.5 fallback).
pub fn host_intro(title: &str, book_title: &str, recap: Option<&str>) -> String {
    let title = title.trim().trim_end_matches('.').trim_end();
    let title = if title.is_empty() { "Episode" } else { title };
    match recap.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => {
            let book = book_title.trim();
            let book = if book.is_empty() { "the story" } else { book };
            let r = r.trim_end_matches(|c: char| c.is_whitespace());
            let r = if r.ends_with(['.', '!', '?']) {
                r.to_string()
            } else {
                format!("{r}.")
            };
            format!("{title}. Previously on {book}. {r}")
        }
        None => format!("{title}."),
    }
}

#[derive(Debug, Clone)]
pub struct RenderReport {
    pub mp3_path: PathBuf,
    pub duration_s: f64,
    pub synth_s: f64,
    pub chunks: usize,
    pub words: usize,
    /// Words not found in the configured lexicons (informational in espeak
    /// mode; in lexicon-only mode these are dropped from audio — Sprint 0).
    pub oov_words: Vec<String>,
}

fn silence_ms(ms: u64, sample_rate: i32) -> usize {
    (sample_rate as u64 * ms / 1000) as usize
}

/// Load first-token word set from sherpa lexicon files (for OOV reporting).
fn lexicon_words(model_dir: &Path, lexicons: &[String]) -> HashSet<String> {
    let mut set = HashSet::new();
    for f in lexicons {
        if let Ok(text) = std::fs::read_to_string(model_dir.join(f)) {
            for line in text.lines() {
                if let Some(word) = line.split_whitespace().next() {
                    set.insert(word.to_lowercase());
                }
            }
        }
    }
    set
}

fn word_key(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// Render one planned episode to a tagged MP3 at `out_mp3` (loads engine).
pub fn render_episode(
    book: &CanonicalBook,
    ep: &EpisodePlanItem,
    total_episodes: u32,
    opts: &RenderOptions,
    out_mp3: &Path,
) -> Result<RenderReport> {
    let engine = Engine::load(&opts.engine)?;
    render_episode_with_engine(&engine, book, ep, total_episodes, opts, out_mp3)
}

/// Render with a caller-owned engine (the Sprint 3 queue loads once and
/// reuses it across episodes; `opts.engine` is then only used for the
/// lexicon/OOV report paths).
pub fn render_episode_with_engine(
    engine: &Engine,
    book: &CanonicalBook,
    ep: &EpisodePlanItem,
    total_episodes: u32,
    opts: &RenderOptions,
    out_mp3: &Path,
) -> Result<RenderReport> {
    // --- collect + sanitize blocks -------------------------------------
    let sanitize_opts = SanitizeOptions {
        strip_citations: opts.strip_citations,
        pronunciation: opts.pronunciation.clone(),
    };
    // paragraphs: (is_new_paragraph_boundary, sanitized_text)
    let mut paragraphs: Vec<(bool, String)> = Vec::new();
    for sec in &book.sections {
        for b in &sec.blocks {
            if b.id() < ep.start_block || b.id() > ep.end_block {
                continue;
            }
            match b {
                Block::Paragraph { text, .. } | Block::Subheading { text, .. } => {
                    let clean = sanitize_paragraph(text, &sanitize_opts);
                    if !clean.is_empty() {
                        paragraphs.push((true, clean));
                    }
                }
                Block::SceneBreak { .. } => {
                    // boundary only: next paragraph gets the 750 ms gap (already its flag)
                }
            }
        }
    }
    if paragraphs.is_empty() {
        return Err(RenderError::Message(format!(
            "episode {} has no speakable blocks ({}..={})",
            ep.episode_number, ep.start_block, ep.end_block
        )));
    }

    // --- OOV report (informational) ------------------------------------
    let lexicon = lexicon_words(&opts.engine.model_dir, &opts.engine.lexicons);
    let mut oov: Vec<String> = Vec::new();
    if !lexicon.is_empty() {
        let mut seen = HashSet::new();
        for (_, text) in &paragraphs {
            for w in text.split_whitespace() {
                let k = word_key(w);
                if k.len() > 1 && !lexicon.contains(&k) && seen.insert(k.clone()) {
                    oov.push(k);
                }
            }
        }
    }

    // --- synthesize ------------------------------------------------------
    let sample_rate = engine.sample_rate();
    let start = Instant::now();
    let mut samples: Vec<f32> = Vec::new();
    let mut chunk_count = 0usize;

    let mut push_chunk = |samples: &mut Vec<f32>, text: &str, voice: Voice| -> Result<()> {
        let audio = engine.synthesize(text, voice)?;
        samples.extend_from_slice(&audio);
        chunk_count += 1;
        Ok(())
    };

    // Host header: episode title (dual-voice mode, §4.3).
    let mut prev_was_header = false;
    if let Some(host) = opts.host {
        let header = host_intro(&ep.title, &book.title, opts.recap.as_deref());
        for chunk in chunk_paragraph(&header) {
            if prev_was_header {
                samples.extend(std::iter::repeat_n(0.0f32, silence_ms(350, sample_rate)));
            }
            push_chunk(&mut samples, &chunk, host)?;
            prev_was_header = true;
        }
        if prev_was_header {
            samples.extend(std::iter::repeat_n(0.0f32, silence_ms(750, sample_rate)));
        }
    }

    for (para_idx, (_, text)) in paragraphs.iter().enumerate() {
        for (chunk_idx, chunk) in chunk_paragraph(text).iter().enumerate() {
            if para_idx == 0 && chunk_idx == 0 {
                // first body chunk: header gap already added (or none)
            } else if chunk_idx == 0 {
                samples.extend(std::iter::repeat_n(0.0f32, silence_ms(750, sample_rate)));
            } else {
                samples.extend(std::iter::repeat_n(0.0f32, silence_ms(350, sample_rate)));
            }
            push_chunk(&mut samples, chunk, opts.narrator)?;
        }
    }
    let synth_s = start.elapsed().as_secs_f64();
    let duration_s = samples.len() as f64 / sample_rate as f64;

    // --- speech.wav --------------------------------------------------------
    std::fs::create_dir_all(&opts.work_dir)?;
    let speech_wav = opts
        .work_dir
        .join(format!("speech-ep{:03}.wav", ep.episode_number));
    write_wav(&speech_wav, &samples, sample_rate)?;

    // --- mix ---------------------------------------------------------------
    if let Some(parent) = out_mp3.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let part_mp3 = {
        let name = out_mp3
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "episode.mp3".into());
        let stem = name.strip_suffix(".mp3").unwrap_or(&name).to_string();
        out_mp3.with_file_name(format!("{stem}.part.mp3"))
    };
    // Cover: explicit path wins; otherwise optionally generate per-episode art.
    let generated_cover: Option<PathBuf> = if opts.cover.is_none() && opts.generate_cover {
        let p = opts
            .work_dir
            .join(format!("cover-ep{:03}.png", ep.episode_number));
        let png = crate::cover::generate_cover_png(&crate::cover::CoverSpec {
            title: &ep.title,
            episode_number: ep.episode_number,
            total_episodes,
            mood: &book.detected_mood,
        });
        match std::fs::write(&p, &png) {
            Ok(()) => Some(p),
            Err(_) => None,
        }
    } else {
        None
    };
    let cover = opts.cover.clone().or_else(|| generated_cover.clone());

    let mix = MixOptions {
        speech_wav: speech_wav.clone(),
        ambience: opts.ambience.clone(),
        ambience_volume: opts.ambience_volume,
        cover,
        title: ep.title.clone(),
        album: book.title.clone(),
        track: format!("{}/{}", ep.episode_number, total_episodes),
        speech_duration_s: duration_s,
        fade_seconds: 3.0,
        out_mp3: part_mp3.clone(),
    };
    let mix_result = mixer::run_ffmpeg(&opts.ffmpeg, &mix);
    let _ = std::fs::remove_file(&speech_wav);
    if let Some(p) = &generated_cover {
        let _ = std::fs::remove_file(p);
    }
    mix_result?;

    std::fs::rename(&part_mp3, out_mp3).map_err(|e| {
        RenderError::Io(format!(
            "rename {} -> {}: {e}",
            part_mp3.display(),
            out_mp3.display()
        ))
    })?;

    Ok(RenderReport {
        mp3_path: out_mp3.to_path_buf(),
        duration_s,
        synth_s,
        chunks: chunk_count,
        words: ep.word_count,
        oov_words: oov,
    })
}

fn write_wav(path: &Path, samples: &[f32], sample_rate: i32) -> Result<()> {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: sample_rate as u32,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .map_err(|e| RenderError::Io(e.to_string()))?;
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        writer
            .write_sample(v)
            .map_err(|e| RenderError::Io(e.to_string()))?;
    }
    writer
        .finalize()
        .map_err(|e| RenderError::Io(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::voice_by_name;

    #[test]
    fn default_render_options_use_sprint0_picks() {
        let o = RenderOptions::new(EngineConfig::new("models"), "work");
        assert_eq!(o.narrator, voice_by_name("af_bella").unwrap());
        assert_eq!(o.host, voice_by_name("am_adam"));
        assert_eq!(o.ambience_volume, 0.12);
        assert!(o.strip_citations);
        assert!(o.recap.is_none());
    }

    #[test]
    fn host_intro_uses_recap_only_when_present() {
        assert_eq!(
            host_intro("The Hot Zone.", "The Hot Zone", None),
            "The Hot Zone."
        );
        let with = host_intro(
            "A Monkey's Fever",
            "The Hot Zone",
            Some("Charles Monet drove to a hospital with a headache."),
        );
        assert_eq!(
            with,
            "A Monkey's Fever. Previously on The Hot Zone. Charles Monet drove to a hospital with a headache."
        );
        // Empty/blank recap falls back to the plain title.
        assert_eq!(host_intro("Title", "Book", Some("   ")), "Title.");
        assert_eq!(
            host_intro("Title", "Book", Some("One sentence without a stop")),
            "Title. Previously on Book. One sentence without a stop."
        );
    }
}
