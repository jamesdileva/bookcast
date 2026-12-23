//! Sprint 0 spike: Kokoro TTS via sherpa-onnx — benchmark + voice samples.
//!
//! Usage (single benchmark render):
//!   sprint0-tts --model-dir <dir> --model-file model.int8.onnx \
//!       --lexicon lexicon-us-en.txt[,lexicon-zh.txt] \
//!       --sid 0 --threads 4 --out out.wav
//!
//! Voice-sample mode (one short wav per speaker id, for the [HUMAN] pick):
//!   sprint0-tts --model-dir <dir> ... --samples-dir out/samples
//!
//! Text is chunked into <=250-char sentence groups (architecture §4.3),
//! chunks joined with 350 ms silence. Timing excludes model load; load time
//! is printed separately. Output line is key=value pairs for easy logging.

use sherpa_onnx::{
    GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsKokoroModelConfig,
    OfflineTtsModelConfig,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const MAX_CHUNK_CHARS: usize = 250;
const SILENCE_BETWEEN_SENTENCES_MS: u64 = 350;

/// Fixed benchmark prose (~330 words, self-written, no copyright concerns).
/// Same text for every run so int8/fp32/thread numbers are comparable.
const BENCH_TEXT: &str = "\
The old lighthouse stood at the edge of the harbour town, where the road \
gave up and became a path of wet stones. Every evening, as the light grew \
thin over the water, Marta climbed the hundred iron steps with a lantern \
in one hand and a basket of bread in the other. The keeper had been gone \
for three winters, but the town still paid her to keep the lamp burning, \
and she still climbed as if he might return at any moment. \
\
Below her, the boats knocked softly against the pier. Gulls settled on the \
railings and argued about nothing at all. In the narrow streets behind the \
harbour, shopkeepers shuttered their windows, neighbours traded the news \
of the day over fences, and the smell of salt and woodsmoke settled over \
everything. It was an ordinary town, doing ordinary things, and Marta loved \
it with a fierceness that surprised even herself. \
\
On the last night of October, a storm came in fast from the open sea. The \
wind tore at the shutters and threw rain sideways through the streets. \
Marta lit the lamp earlier than usual and watched the waves break white \
against the rocks below. Somewhere out there, beyond the reach of the \
light, a small fishing boat was fighting its way home, and everyone in the \
town knew whose boat it was. They stood in doorways with hands raised to \
shield their eyes, willing the little craft through the dark water, hoping \
with all their hearts that it would find the channel and come to rest \
safely beside the pier before midnight.";

/// Short fixed text for per-voice samples (~12 s of speech).
const SAMPLE_TEXT: &str = "\
Chapter one. The town woke slowly under a pale morning sky, and the first \
thing Marta heard was the harbour bell calling the boats home. \
\
\"We have weather coming,\" the harbour master said, looking at the clouds. \
\"Keep your lamps lit tonight, and mind the rocks by the point.\"";

#[cfg(test)]
mod tests {
    use super::chunk_text;

    #[test]
    fn chunks_respect_limit_and_keep_all_words() {
        let text = "One short sentence. ".repeat(40) + "A final one!";
        let chunks = chunk_text(&text);
        assert!(chunks.len() > 1);
        for c in &chunks {
            assert!(c.chars().count() <= 250, "chunk too long: {c}");
        }
        let joined_words: usize = chunks.iter().map(|c| c.split_whitespace().count()).sum();
        assert_eq!(joined_words, text.split_whitespace().count());
    }
}

fn chunk_text(text: &str) -> Vec<String> {
    // Naive sentence split: this is a spike. Sprint 2's sanitizer is the
    // real, tested version (architecture S4.3) — do not reuse this in prod.
    let mut sentences: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '.' | '!' | '?') {
            sentences.push(cur.trim().to_string());
            cur = String::new();
        }
    }
    if !cur.trim().is_empty() {
        sentences.push(cur.trim().to_string());
    }

    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for s in sentences {
        if s.chars().count() > MAX_CHUNK_CHARS {
            if !cur.is_empty() {
                chunks.push(std::mem::take(&mut cur));
            }
            chunks.push(s);
            continue;
        }
        let joined_len = cur.chars().count() + 1 + s.chars().count();
        if !cur.is_empty() && joined_len > MAX_CHUNK_CHARS {
            chunks.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&s);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

struct Cli {
    model_dir: PathBuf,
    model_file: String,
    lexicon: Option<String>,
    sid: i32,
    threads: i32,
    out: Option<PathBuf>,
    samples_dir: Option<PathBuf>,
    sids: Option<Vec<i32>>,
    text: Option<String>,
}

fn parse_args() -> Result<Cli, String> {
    let mut cli = Cli {
        model_dir: PathBuf::from("."),
        model_file: "model.onnx".to_string(),
        lexicon: None,
        sid: 0,
        threads: 2,
        out: None,
        samples_dir: None,
        sids: None,
        text: None,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].clone();
        let take = |i: &mut usize| -> Result<String, String> {
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag.as_str() {
            "--model-dir" => cli.model_dir = PathBuf::from(take(&mut i)?),
            "--model-file" => cli.model_file = take(&mut i)?,
            "--lexicon" => cli.lexicon = Some(take(&mut i)?),
            "--sid" => cli.sid = take(&mut i)?.parse().map_err(|_| "bad --sid".to_string())?,
            "--threads" => {
                cli.threads = take(&mut i)?
                    .parse()
                    .map_err(|_| "bad --threads".to_string())?
            }
            "--out" => cli.out = Some(PathBuf::from(take(&mut i)?)),
            "--samples-dir" => cli.samples_dir = Some(PathBuf::from(take(&mut i)?)),
            "--sids" => {
                let raw = take(&mut i)?;
                let parsed: Result<Vec<i32>, _> =
                    raw.split(',').map(|s| s.trim().parse()).collect();
                cli.sids = Some(parsed.map_err(|_| "bad --sids".to_string())?);
            }
            "--text" => cli.text = Some(take(&mut i)?),
            other => return Err(format!("unknown flag: {other}")),
        }
        i += 1;
    }
    Ok(cli)
}

fn join_path(dir: &Path, file: &str) -> String {
    dir.join(file).to_string_lossy().replace('\\', "/")
}

fn create_tts(cli: &Cli) -> Result<OfflineTts, String> {
    let lexicon = cli.lexicon.as_ref().map(|lex| {
        lex.split(',')
            .map(|f| join_path(&cli.model_dir, f.trim()))
            .collect::<Vec<_>>()
            .join(",")
    });
    let config = OfflineTtsConfig {
        model: OfflineTtsModelConfig {
            kokoro: OfflineTtsKokoroModelConfig {
                model: Some(join_path(&cli.model_dir, &cli.model_file)),
                voices: Some(join_path(&cli.model_dir, "voices.bin")),
                tokens: Some(join_path(&cli.model_dir, "tokens.txt")),
                lexicon,
                length_scale: 1.0,
                ..Default::default()
            },
            num_threads: cli.threads,
            debug: false,
            ..Default::default()
        },
        ..Default::default()
    };
    OfflineTts::create(&config).ok_or_else(|| "OfflineTts::create returned None".to_string())
}

fn synthesize(tts: &OfflineTts, text: &str, sid: i32) -> Result<(Vec<f32>, i32, f64), String> {
    let gen = GenerationConfig {
        sid,
        speed: 1.0,
        ..Default::default()
    };
    let sample_rate = tts.sample_rate();
    let silence_len = (sample_rate as u64 * SILENCE_BETWEEN_SENTENCES_MS / 1000) as usize;
    let chunks = chunk_text(text);
    let start = Instant::now();
    let mut all: Vec<f32> = Vec::new();
    for (idx, chunk) in chunks.iter().enumerate() {
        let audio = tts
            .generate_with_config(chunk, &gen, None::<fn(&[f32], f32) -> bool>)
            .ok_or_else(|| format!("generation failed on chunk {idx}"))?;
        if idx > 0 {
            all.extend(std::iter::repeat_n(0.0f32, silence_len));
        }
        all.extend_from_slice(audio.samples());
    }
    Ok((all, sample_rate, start.elapsed().as_secs_f64()))
}

fn write_wav(path: &Path, samples: &[f32], sample_rate: i32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: sample_rate as u32,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .map_err(|e| e.to_string())?;
    for s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        writer
            .write_sample((clamped * i16::MAX as f32) as i16)
            .map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    let load_start = Instant::now();
    let tts = match create_tts(&cli) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let load_s = load_start.elapsed().as_secs_f64();
    let num_speakers = tts.num_speakers();
    println!(
        "model_dir={} model_file={} threads={} load_s={load_s:.3} sample_rate={} num_speakers={num_speakers}",
        cli.model_dir.display(),
        cli.model_file,
        cli.threads,
        tts.sample_rate()
    );

    if let Some(dir) = &cli.samples_dir {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("error: cannot create samples dir: {e}");
            return ExitCode::from(1);
        }
        let sid_list: Vec<i32> = cli
            .sids
            .clone()
            .unwrap_or_else(|| (0..num_speakers).collect());
        for sid in sid_list {
            let (samples, rate, synth_s) = match synthesize(&tts, SAMPLE_TEXT, sid) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("sid={sid} error: {e}");
                    continue;
                }
            };
            let path = dir.join(format!("sid-{sid:02}.wav"));
            match write_wav(&path, &samples, rate) {
                Ok(()) => println!(
                    "sid={sid} synth_s={synth_s:.3} audio_s={:.3} out={}",
                    samples.len() as f64 / rate as f64,
                    path.display()
                ),
                Err(e) => eprintln!("sid={sid} write error: {e}"),
            }
        }
        return ExitCode::SUCCESS;
    }

    let text = cli.text.as_deref().unwrap_or(BENCH_TEXT);
    let words = text.split_whitespace().count();
    let (samples, rate, synth_s) = match synthesize(&tts, text, cli.sid) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let audio_s = samples.len() as f64 / rate as f64;
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    println!(
        "RESULT model_file={} threads={} sid={} words={words} chars={} synth_s={synth_s:.3} audio_s={audio_s:.3} rtf={:.3} speedup={:.2}x peak={peak:.3} samples={}",
        cli.model_file,
        cli.threads,
        cli.sid,
        text.chars().count(),
        synth_s / audio_s,
        audio_s / synth_s,
        samples.len()
    );

    if let Some(out) = &cli.out {
        if let Err(e) = write_wav(out, &samples, rate) {
            eprintln!("error writing wav: {e}");
            return ExitCode::from(1);
        }
        println!("wrote {}", out.display());
    }
    ExitCode::SUCCESS
}
