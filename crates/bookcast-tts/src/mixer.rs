//! FFmpeg mixing (architecture §4.4, Sprint 2).
//!
//! The filter graph is built as argv (never through a shell, Trap: quoting).
//! Key §4.4 details preserved: `normalize=0` on amix (else narration drops
//! ~6 dB), ambience EQ scoop + 0.12 default volume, 3 s fades,
//! `.part.mp3` write-then-rename (in `render`).

use std::fmt;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone)]
pub enum MixError {
    Run(String),
    Io(String),
}

impl fmt::Display for MixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MixError::Run(m) => write!(f, "ffmpeg failed: {m}"),
            MixError::Io(m) => write!(f, "io error: {m}"),
        }
    }
}
impl std::error::Error for MixError {}
impl From<std::io::Error> for MixError {
    fn from(e: std::io::Error) -> Self {
        MixError::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, MixError>;

#[derive(Debug, Clone)]
pub struct MixOptions {
    pub speech_wav: PathBuf,
    /// Ambience bed loop; `None` (or volume 0.0) mixes voice only (§4.4).
    pub ambience: Option<PathBuf>,
    pub ambience_volume: f64,
    pub cover: Option<PathBuf>,
    pub title: String,
    pub album: String,
    /// `track` metadata, e.g. "3/40".
    pub track: String,
    /// Spoken-audio duration; fade-out starts at duration − fade_seconds.
    pub speech_duration_s: f64,
    pub fade_seconds: f64,
    /// Final output path passed to ffmpeg (callers use the `.part.mp3` name).
    pub out_mp3: PathBuf,
}

fn fmt_secs(v: f64) -> String {
    format!("{v:.3}")
}

/// Build the ffmpeg argv (excluding argv[0]) for the §4.4 graph.
pub fn build_args(opts: &MixOptions) -> Vec<String> {
    let has_ambience = opts.ambience.is_some() && opts.ambience_volume > 0.0;
    let fade_start = (opts.speech_duration_s - opts.fade_seconds).max(0.0);
    let mut args: Vec<String> = vec!["-y".into()];
    let push = |args: &mut Vec<String>, s: &str| args.push(s.to_string());

    push(&mut args, "-i");
    args.push(opts.speech_wav.to_string_lossy().into_owned());
    if has_ambience {
        push(&mut args, "-stream_loop");
        push(&mut args, "-1");
        push(&mut args, "-i");
        args.push(
            opts.ambience
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
    }
    if let Some(cover) = &opts.cover {
        push(&mut args, "-i");
        args.push(cover.to_string_lossy().into_owned());
    }

    let filter = if has_ambience {
        format!(
            "[0:a]loudnorm=I=-16:TP=-1.5,aresample=44100,aformat=channel_layouts=stereo[voice];\
             [1:a]aresample=44100,aformat=channel_layouts=stereo,equalizer=f=1500:t=q:w=1.5:g=-4,\
             volume={},afade=t=in:d={},afade=t=out:st={}:d={}[bg];\
             [voice][bg]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.95:level=false[out]",
            opts.ambience_volume,
            fmt_secs(opts.fade_seconds),
            fmt_secs(fade_start),
            fmt_secs(opts.fade_seconds),
        )
    } else {
        "[0:a]loudnorm=I=-16:TP=-1.5,aresample=44100,aformat=channel_layouts=stereo,\
         alimiter=limit=0.95:level=false[out]"
            .to_string()
    };
    push(&mut args, "-filter_complex");
    args.push(filter);
    push(&mut args, "-map");
    push(&mut args, "[out]");
    if opts.cover.is_some() {
        push(&mut args, "-map");
        // cover is input index 2 with ambience, 1 without
        args.push(if has_ambience {
            "2:v".into()
        } else {
            "1:v".into()
        });
        push(&mut args, "-c:v");
        push(&mut args, "copy");
        push(&mut args, "-disposition:v");
        push(&mut args, "attached_pic");
    }
    push(&mut args, "-c:a");
    push(&mut args, "libmp3lame");
    push(&mut args, "-b:a");
    push(&mut args, "128k");
    push(&mut args, "-id3v2_version");
    push(&mut args, "3");
    for (key, val) in [
        ("title", &opts.title),
        ("album", &opts.album),
        ("track", &opts.track),
    ] {
        if !val.is_empty() {
            push(&mut args, "-metadata");
            args.push(format!("{key}={val}"));
        }
    }
    args.push(opts.out_mp3.to_string_lossy().into_owned());
    args
}

/// Run ffmpeg with argv (no shell). On failure, error carries the stderr tail.
pub fn run_ffmpeg(ffmpeg: &str, opts: &MixOptions) -> Result<()> {
    let args = build_args(opts);
    let output = Command::new(ffmpeg).args(&args).output()?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: String = stderr
            .chars()
            .rev()
            .take(1500)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        Err(MixError::Run(format!(
            "exit {:?}\n{tail}",
            output.status.code()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> MixOptions {
        MixOptions {
            speech_wav: PathBuf::from("speech.wav"),
            ambience: Some(PathBuf::from("bed.ogg")),
            ambience_volume: 0.12,
            cover: Some(PathBuf::from("cover.jpg")),
            title: "Ep 1".into(),
            album: "Book".into(),
            track: "1/40".into(),
            speech_duration_s: 540.0,
            fade_seconds: 3.0,
            out_mp3: PathBuf::from("ep.part.mp3"),
        }
    }

    #[test]
    fn ambience_graph_matches_architecture() {
        let args = build_args(&base());
        let joined = args.join(" ");
        assert!(joined.contains("normalize=0"), "{joined}");
        assert!(joined.contains("volume=0.12"), "{joined}");
        assert!(
            joined.contains("afade=t=out:st=537.000:d=3.000"),
            "{joined}"
        );
        assert!(joined.contains("alimiter=limit=0.95"), "{joined}");
        assert!(joined.contains("title=Ep 1"), "{joined}");
        assert!(joined.contains("track=1/40"), "{joined}");
        assert!(joined.contains("attached_pic"), "{joined}");
        assert!(joined.contains("-stream_loop"));
        assert_eq!(args.last().unwrap(), "ep.part.mp3");
    }

    #[test]
    fn no_ambience_skips_amix_and_loop() {
        let mut o = base();
        o.ambience = None;
        o.cover = None;
        let joined = build_args(&o).join(" ");
        assert!(!joined.contains("amix"), "{joined}");
        assert!(!joined.contains("stream_loop"), "{joined}");
        assert!(!joined.contains("attached_pic"), "{joined}");
        assert!(joined.contains("alimiter"), "{joined}");
    }

    #[test]
    fn zero_volume_means_voice_only() {
        let mut o = base();
        o.ambience_volume = 0.0;
        let joined = build_args(&o).join(" ");
        assert!(!joined.contains("amix"), "{joined}");
    }
}
