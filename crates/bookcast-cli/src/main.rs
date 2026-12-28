//! `bookcast` CLI — Sprint 1/2 entry point (AGENTS.md rule 2: pure library +
//! CLI, testable without the UI).
//!
//! ```text
//! bookcast parse <file.epub> [-o out.json]
//! bookcast plan  <file.epub|file.json> [--preset short|standard|long]
//!                [--minutes N] [--by-chapter] [--include-front-back] [--json]
//! bookcast render <file.epub|file.json> --episode N [--model-dir DIR]
//!                [--narrator af_bella] [--host am_adam|--no-host]
//!                [--ambience bed.ogg] [-o out.mp3]
//! ```

use bookcast_core::epub::{parse_epub_path, ParseReport};
use bookcast_core::model::{target_words_for_minutes, CanonicalBook, SectionKind};
use bookcast_core::pdf::parse_pdf_path;
use bookcast_core::slicer::{
    plan_book, SliceMode, SliceOptions, PRESET_LONG_WORDS, PRESET_SHORT_WORDS,
    PRESET_STANDARD_WORDS,
};
use bookcast_tts::engine::{voice_by_name, EngineConfig, DEFAULT_HOST, DEFAULT_NARRATOR};
use bookcast_tts::render::{render_episode, RenderOptions};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
Usage:
  bookcast parse <file.epub|file.pdf> [-o out.json] [--sections]
  bookcast plan  <file.epub|file.json> [--preset short|standard|long]
                 [--minutes N] [--by-chapter] [--include-front-back] [--json]
  bookcast render <file.epub|file.json> --episode N
                 [--preset short|standard|long] [--minutes N] [--by-chapter]
                 [--model-dir DIR] [--threads N]
                 [--narrator NAME] [--host NAME|--no-host]
                 [--ambience FILE] [--ambience-volume F] [--cover FILE]
                 [--ffmpeg PATH] [--pronounce FIND=SAY]... [-o OUT.mp3]
  Voices: af_bella (sid2, default narrator), am_adam (sid11, default host),
          af_kore, af_nicole, am_liam, am_michael, + 22 more (see --help voices).
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print!("{USAGE}");
        return if args.is_empty() {
            ExitCode::from(2)
        } else {
            ExitCode::SUCCESS
        };
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    match args[0].as_str() {
        "parse" => cmd_parse(&args[1..]),
        "plan" => cmd_plan(&args[1..]),
        "render" => cmd_render(&args[1..]),
        "voices" => {
            for v in bookcast_tts::ENGLISH_VOICES {
                println!("sid-{:02} {}", v.sid, v.name);
            }
            Ok(())
        }
        other => Err(format!("unknown command '{other}'\n{USAGE}")),
    }
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn cmd_parse(args: &[String]) -> Result<(), String> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut sections = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                let flag = args[i].clone();
                out = Some(PathBuf::from(take_value(args, &mut i, &flag)?));
            }
            "--sections" => sections = true,
            other if !other.starts_with('-') && input.is_none() => {
                input = Some(PathBuf::from(other));
            }
            other => return Err(format!("unexpected argument '{other}'\n{USAGE}")),
        }
        i += 1;
    }
    let input = input.ok_or_else(|| format!("parse needs an .epub or .pdf file\n{USAGE}"))?;
    let is_pdf = input
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    let (book, report) = if is_pdf {
        parse_pdf_path(&input).map_err(|e| e.to_string())?
    } else {
        parse_epub_path(&input).map_err(|e| e.to_string())?
    };
    print_parse_summary(&book, &report);
    if sections {
        print_section_list(&book);
    }
    let json = serde_json::to_string_pretty(&book).map_err(|e| e.to_string())?;
    match out {
        Some(path) => {
            std::fs::write(&path, json + "\n")
                .map_err(|e| format!("write {}: {e}", path.display()))?;
            eprintln!("wrote {}", path.display());
        }
        None => println!("{json}"),
    }
    Ok(())
}

fn print_parse_summary(book: &CanonicalBook, report: &ParseReport) {
    let (mut front, mut body, mut back) = (0usize, 0usize, 0usize);
    for s in &book.sections {
        match s.kind {
            SectionKind::Front => front += 1,
            SectionKind::Body => body += 1,
            SectionKind::Back => back += 1,
        }
    }
    eprintln!(
        "title: {}\nauthor: {}\nsections: {} (front {front}, body {body}, back {back})\nblocks: {}\nwords: {} (~{:.1} min)\nspine docs: {}, tables skipped: {}, images skipped: {}, footnotes dropped: {}",
        book.title,
        book.author.as_deref().unwrap_or("(unknown)"),
        book.sections.len(),
        book.total_blocks(),
        book.total_words(),
        book.total_words() as f64 / 155.0,
        report.spine_docs,
        report.skipped_tables,
        report.skipped_images,
        report.dropped_footnotes,
    );
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
}

fn print_section_list(book: &CanonicalBook) {
    eprintln!("  #  kind   words  heading | first words ... last words");
    for s in &book.sections {
        let (first, last) = section_edge_words(s, 8, 6);
        eprintln!(
            "{:>3}  {:<5} {:>7}w  {} | {} ... {}",
            s.index,
            match s.kind {
                SectionKind::Front => "front",
                SectionKind::Body => "body",
                SectionKind::Back => "back",
            },
            s.word_count(),
            if s.heading.trim().is_empty() {
                "(no heading)"
            } else {
                s.heading.trim()
            },
            first,
            last
        );
    }
}

fn section_edge_words(
    section: &bookcast_core::model::Section,
    first_n: usize,
    last_n: usize,
) -> (String, String) {
    let words: Vec<&str> = section
        .blocks
        .iter()
        .filter_map(|b| b.text())
        .flat_map(|t| t.split_whitespace())
        .collect();
    let first = words
        .iter()
        .take(first_n)
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let start = words.len().saturating_sub(last_n);
    let last = words[start..].join(" ");
    (first, last)
}

fn load_book(path: &Path) -> Result<CanonicalBook, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "epub" | "pdf" => {
            let (book, report) = if ext == "epub" {
                parse_epub_path(path).map_err(|e| e.to_string())?
            } else {
                parse_pdf_path(path).map_err(|e| e.to_string())?
            };
            print_parse_summary(&book, &report);
            Ok(book)
        }
        "json" => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
        }
        _ => Err(format!(
            "unsupported input '{}' (expected .epub, .pdf, or .json)",
            path.display()
        )),
    }
}

fn cmd_plan(args: &[String]) -> Result<(), String> {
    let mut input: Option<PathBuf> = None;
    let mut options = SliceOptions::default();
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--preset" => {
                let v = take_value(args, &mut i, "--preset")?;
                let target = match v.as_str() {
                    "short" => PRESET_SHORT_WORDS,
                    "standard" => PRESET_STANDARD_WORDS,
                    "long" => PRESET_LONG_WORDS,
                    other => return Err(format!("unknown preset '{other}' (short|standard|long)")),
                };
                options.mode = SliceMode::Preset {
                    target_words: target,
                };
            }
            "--minutes" => {
                let v: f64 = take_value(args, &mut i, "--minutes")?
                    .parse()
                    .map_err(|_| "--minutes needs a number".to_string())?;
                if v.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                    return Err("--minutes must be positive".into());
                }
                options.mode = SliceMode::Preset {
                    target_words: target_words_for_minutes(v),
                };
            }
            "--by-chapter" => options.mode = SliceMode::ByChapter,
            "--include-front-back" => options.include_front_back = true,
            "--json" => json = true,
            other if !other.starts_with('-') && input.is_none() => {
                input = Some(PathBuf::from(other));
            }
            other => return Err(format!("unexpected argument '{other}'\n{USAGE}")),
        }
        i += 1;
    }
    let input = input.ok_or_else(|| format!("plan needs an .epub or .json file\n{USAGE}"))?;
    let book = load_book(&input)?;
    let plan = plan_book(&book, options);

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    println!(
        "{}\n{} episodes · {} words · ~{:.1} min total{}",
        plan.title,
        plan.episodes.len(),
        plan.total_words,
        plan.total_minutes(),
        plan.target_words.map_or_else(
            || " · by chapter".to_string(),
            |t| format!(" · target ~{} words/episode", t)
        )
    );
    println!(
        "{:>4}  {:<52} {:>6} {:>7} {:>10}",
        "Ep", "Title", "Ch", "Words", "~Min"
    );
    for ep in &plan.episodes {
        let flag = if ep.relaxed { " *" } else { "" };
        println!(
            "{:>4}  {:<52} {:>6} {:>7} {:>10.1}{flag}",
            ep.episode_number,
            truncate(&ep.title, 52),
            ep.chapter_index + 1,
            ep.word_count,
            ep.minutes()
        );
    }
    if plan.episodes.iter().any(|e| e.relaxed) {
        println!(" * relaxed: outside 0.65–1.35x target (flagged for preview)");
    }
    Ok(())
}

const MODEL_HINT: &str = "download kokoro-multi-lang-v1_0 (fp32) from \
https://github.com/k2-fsa/sherpa-onnx/releases/tag/tts-models \
(kokoro-multi-lang-v1_0.tar.bz2, sha256 60703707bc05ccd48d60e1eb723f38b07d6e474795a0b6a588d7220400e0f7a4), \
extract it, and pass --model-dir <extracted dir> (or set BOOKCAST_MODEL_DIR)";

fn cmd_render(args: &[String]) -> Result<(), String> {
    let mut input: Option<PathBuf> = None;
    let mut options = SliceOptions::default();
    let mut episode_no: Option<u32> = None;
    let mut model_dir: Option<PathBuf> = std::env::var_os("BOOKCAST_MODEL_DIR").map(PathBuf::from);
    let mut threads: i32 = 6;
    let mut narrator = DEFAULT_NARRATOR;
    let mut host = Some(DEFAULT_HOST);
    let mut ambience: Option<PathBuf> = None;
    let mut ambience_volume: f64 = 0.12;
    let mut cover: Option<PathBuf> = None;
    let mut ffmpeg = "ffmpeg".to_string();
    let mut out: Option<PathBuf> = None;
    let mut generate_cover = false;
    let mut pronunciation: Vec<(String, String)> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--episode" => {
                episode_no = Some(
                    take_value(args, &mut i, "--episode")?
                        .parse()
                        .map_err(|_| "--episode needs a number".to_string())?,
                );
            }
            "--preset" => {
                let v = take_value(args, &mut i, "--preset")?;
                let target = match v.as_str() {
                    "short" => PRESET_SHORT_WORDS,
                    "standard" => PRESET_STANDARD_WORDS,
                    "long" => PRESET_LONG_WORDS,
                    other => return Err(format!("unknown preset '{other}' (short|standard|long)")),
                };
                options.mode = SliceMode::Preset {
                    target_words: target,
                };
            }
            "--minutes" => {
                let v: f64 = take_value(args, &mut i, "--minutes")?
                    .parse()
                    .map_err(|_| "--minutes needs a number".to_string())?;
                if v.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                    return Err("--minutes must be positive".into());
                }
                options.mode = SliceMode::Preset {
                    target_words: target_words_for_minutes(v),
                };
            }
            "--by-chapter" => options.mode = SliceMode::ByChapter,
            "--include-front-back" => options.include_front_back = true,
            "--model-dir" => {
                model_dir = Some(PathBuf::from(take_value(args, &mut i, "--model-dir")?))
            }
            "--threads" => {
                threads = take_value(args, &mut i, "--threads")?
                    .parse()
                    .map_err(|_| "--threads needs a number".to_string())?;
            }
            "--narrator" => {
                let name = take_value(args, &mut i, "--narrator")?;
                narrator = voice_by_name(&name).ok_or_else(|| {
                    format!("unknown narrator voice '{name}' (try: bookcast voices)")
                })?;
            }
            "--host" => {
                let name = take_value(args, &mut i, "--host")?;
                host = Some(voice_by_name(&name).ok_or_else(|| {
                    format!("unknown host voice '{name}' (try: bookcast voices)")
                })?);
            }
            "--no-host" => host = None,
            "--ambience" => ambience = Some(PathBuf::from(take_value(args, &mut i, "--ambience")?)),
            "--ambience-volume" => {
                ambience_volume = take_value(args, &mut i, "--ambience-volume")?
                    .parse()
                    .map_err(|_| "--ambience-volume needs a number".to_string())?;
            }
            "--cover" => cover = Some(PathBuf::from(take_value(args, &mut i, "--cover")?)),
            "--generate-cover" => generate_cover = true,
            "--ffmpeg" => ffmpeg = take_value(args, &mut i, "--ffmpeg")?,
            "--pronounce" => {
                let pair = take_value(args, &mut i, "--pronounce")?;
                let (find, say) = pair
                    .split_once('=')
                    .ok_or_else(|| format!("--pronounce expects FIND=SAY, got '{pair}'"))?;
                pronunciation.push((find.to_string(), say.to_string()));
            }
            "-o" | "--out" => out = Some(PathBuf::from(take_value(args, &mut i, "--out")?)),
            other if !other.starts_with('-') && input.is_none() => {
                input = Some(PathBuf::from(other));
            }
            other => return Err(format!("unexpected argument '{other}'\n{USAGE}")),
        }
        i += 1;
    }

    let input = input.ok_or_else(|| format!("render needs an .epub or .json file\n{USAGE}"))?;
    let episode_no = episode_no.ok_or_else(|| format!("render needs --episode N\n{USAGE}"))?;
    let model_dir = model_dir.ok_or_else(|| {
        format!("no model dir (pass --model-dir or set BOOKCAST_MODEL_DIR); {MODEL_HINT}")
    })?;
    for f in ["model.onnx", "voices.bin", "tokens.txt", "espeak-ng-data"] {
        if !model_dir.join(f).exists() {
            return Err(format!(
                "model dir {} is missing {f}; {MODEL_HINT}",
                model_dir.display()
            ));
        }
    }

    let book = load_book(&input)?;
    let plan = plan_book(&book, options);
    let ep = plan
        .episodes
        .iter()
        .find(|e| e.episode_number == episode_no)
        .ok_or_else(|| {
            format!(
                "episode {episode_no} not in plan (1..={})",
                plan.episodes.len()
            )
        })?
        .clone();
    let total = plan.episodes.len() as u32;

    let out_path = out.unwrap_or_else(|| {
        let stem = input
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "book".into());
        PathBuf::from(format!("out/{stem}-ep{episode_no:03}.mp3"))
    });

    // One English lexicon (the other's duplicates only spam sherpa warnings);
    // the espeak fallback covers OOV either way (Sprint 2 experiment).
    let gb_selected = narrator.sid >= 20 || host.is_some_and(|h| h.sid >= 20);
    let lexicons: Vec<String> = if gb_selected {
        vec!["lexicon-gb-en.txt".into(), "lexicon-zh.txt".into()]
    } else {
        vec!["lexicon-us-en.txt".into(), "lexicon-zh.txt".into()]
    };
    let mut engine_cfg = EngineConfig::new(&model_dir);
    engine_cfg.threads = threads;
    engine_cfg.lexicons = lexicons;

    let work_dir = std::env::temp_dir().join("bookcast-render");
    let mut render_opts = RenderOptions::new(engine_cfg, &work_dir);
    render_opts.narrator = narrator;
    render_opts.host = host;
    render_opts.ambience = ambience;
    render_opts.ambience_volume = ambience_volume;
    render_opts.cover = cover;
    render_opts.generate_cover = generate_cover;
    render_opts.ffmpeg = ffmpeg;
    render_opts.pronunciation = pronunciation;

    eprintln!(
        "rendering episode {episode_no}/{total} '{}' ({} words) narrator={} host={}…",
        ep.title,
        ep.word_count,
        narrator.name,
        host.map_or("(none)".to_string(), |h| h.name.to_string())
    );
    let report =
        render_episode(&book, &ep, total, &render_opts, &out_path).map_err(|e| e.to_string())?;
    println!(
        "wrote {} · {:.1}s audio · synth {:.1}s (RTF {:.2}) · {} chunks · {} words",
        report.mp3_path.display(),
        report.duration_s,
        report.synth_s,
        report.synth_s / report.duration_s.max(f64::MIN_POSITIVE),
        report.chunks,
        report.words
    );
    if !report.oov_words.is_empty() {
        let shown: Vec<&str> = report
            .oov_words
            .iter()
            .take(20)
            .map(|s| s.as_str())
            .collect();
        eprintln!(
            "note: {} word(s) not in lexicon (spoken via espeak phonemizer): {}",
            report.oov_words.len(),
            shown.join(", ")
        );
    }
    Ok(())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
