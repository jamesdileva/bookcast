//! `bookcast` CLI — Sprint 1 entry point (AGENTS.md rule 2: pure library +
//! CLI, testable without the UI).
//!
//! ```text
//! bookcast parse <file.epub> [-o out.json]
//! bookcast plan  <file.epub|file.json> [--preset short|standard|long]
//!                [--minutes N] [--by-chapter] [--include-front-back] [--json]
//! ```

use bookcast_core::epub::{parse_epub_path, ParseReport};
use bookcast_core::model::{target_words_for_minutes, CanonicalBook, SectionKind};
use bookcast_core::slicer::{
    plan_book, SliceMode, SliceOptions, PRESET_LONG_WORDS, PRESET_SHORT_WORDS,
    PRESET_STANDARD_WORDS,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
Usage:
  bookcast parse <file.epub> [-o out.json]
  bookcast plan  <file.epub|file.json> [--preset short|standard|long]
                 [--minutes N] [--by-chapter] [--include-front-back] [--json]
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
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                let flag = args[i].clone();
                out = Some(PathBuf::from(take_value(args, &mut i, &flag)?));
            }
            other if !other.starts_with('-') && input.is_none() => {
                input = Some(PathBuf::from(other));
            }
            other => return Err(format!("unexpected argument '{other}'\n{USAGE}")),
        }
        i += 1;
    }
    let input = input.ok_or_else(|| format!("parse needs an .epub file\n{USAGE}"))?;
    let (book, report) = parse_epub_path(&input).map_err(|e| e.to_string())?;
    print_parse_summary(&book, &report);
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

fn load_book(path: &Path) -> Result<CanonicalBook, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "epub" => {
            let (book, report) = parse_epub_path(path).map_err(|e| e.to_string())?;
            print_parse_summary(&book, &report);
            Ok(book)
        }
        "json" => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
        }
        _ => Err(format!(
            "unsupported input '{}' (expected .epub or .json)",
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

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
