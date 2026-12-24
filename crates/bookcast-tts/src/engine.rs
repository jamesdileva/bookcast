//! Kokoro engine wrapper over `sherpa-onnx` (fp32 `kokoro-multi-lang-v1_0`).
//!
//! Voice defaults are the Sprint 0 human picks: narrator `af_bella` (sid 2),
//! host `am_adam` (sid 11). The full English voice list is data here so the
//! Sprint 3/5 dropdowns never hard-code a single voice. Sid→name mapping is
//! the upstream sherpa-onnx v1_0 table (verified in Sprint 0).

use sherpa_onnx::{
    GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsKokoroModelConfig,
    OfflineTtsModelConfig,
};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub enum TtsError {
    CreateFailed(String),
    GenerateFailed(String),
    Io(String),
}

impl fmt::Display for TtsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TtsError::CreateFailed(m) => write!(f, "tts engine create failed: {m}"),
            TtsError::GenerateFailed(m) => write!(f, "tts generation failed: {m}"),
            TtsError::Io(m) => write!(f, "io error: {m}"),
        }
    }
}
impl std::error::Error for TtsError {}
impl From<std::io::Error> for TtsError {
    fn from(e: std::io::Error) -> Self {
        TtsError::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, TtsError>;

/// A Kokoro voice: stable name ↔ speaker id in `voices.bin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Voice {
    pub name: &'static str,
    pub sid: i32,
}

/// All 28 English voices of `kokoro-multi-lang-v1_0` (US 0–19, GB 20–27).
pub const ENGLISH_VOICES: &[Voice] = &[
    Voice {
        name: "af_alloy",
        sid: 0,
    },
    Voice {
        name: "af_aoede",
        sid: 1,
    },
    Voice {
        name: "af_bella",
        sid: 2,
    },
    Voice {
        name: "af_heart",
        sid: 3,
    },
    Voice {
        name: "af_jessica",
        sid: 4,
    },
    Voice {
        name: "af_kore",
        sid: 5,
    },
    Voice {
        name: "af_nicole",
        sid: 6,
    },
    Voice {
        name: "af_nova",
        sid: 7,
    },
    Voice {
        name: "af_river",
        sid: 8,
    },
    Voice {
        name: "af_sarah",
        sid: 9,
    },
    Voice {
        name: "af_sky",
        sid: 10,
    },
    Voice {
        name: "am_adam",
        sid: 11,
    },
    Voice {
        name: "am_echo",
        sid: 12,
    },
    Voice {
        name: "am_eric",
        sid: 13,
    },
    Voice {
        name: "am_fenrir",
        sid: 14,
    },
    Voice {
        name: "am_liam",
        sid: 15,
    },
    Voice {
        name: "am_michael",
        sid: 16,
    },
    Voice {
        name: "am_onyx",
        sid: 17,
    },
    Voice {
        name: "am_puck",
        sid: 18,
    },
    Voice {
        name: "am_santa",
        sid: 19,
    },
    Voice {
        name: "bf_alice",
        sid: 20,
    },
    Voice {
        name: "bf_emma",
        sid: 21,
    },
    Voice {
        name: "bf_isabella",
        sid: 22,
    },
    Voice {
        name: "bf_lily",
        sid: 23,
    },
    Voice {
        name: "bm_daniel",
        sid: 24,
    },
    Voice {
        name: "bm_fable",
        sid: 25,
    },
    Voice {
        name: "bm_george",
        sid: 26,
    },
    Voice {
        name: "bm_lewis",
        sid: 27,
    },
];

/// Sprint 0 human picks + favorites for per-book switching.
pub const DEFAULT_NARRATOR: Voice = Voice {
    name: "af_bella",
    sid: 2,
};
pub const DEFAULT_HOST: Voice = Voice {
    name: "am_adam",
    sid: 11,
};
/// Human favorites (Sprint 0 listening): whispering 2/5/6, male 11/15/16.
pub const FAVORITE_VOICES: &[&str] = &[
    "af_bella",
    "af_kore",
    "af_nicole",
    "am_adam",
    "am_liam",
    "am_michael",
];

pub fn voice_by_name(name: &str) -> Option<Voice> {
    ENGLISH_VOICES.iter().copied().find(|v| v.name == name)
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub model_dir: PathBuf,
    /// fp32 by default (Sprint 0: int8 is slower on Zen 2).
    pub model_file: String,
    pub threads: i32,
    /// Lexicon files (relative to model_dir), comma-joined for sherpa.
    /// e.g. ["lexicon-us-en.txt", "lexicon-zh.txt"]; GB voices prefer gb first.
    pub lexicons: Vec<String>,
    /// espeak-ng-data dir (relative to model_dir) for OOV phonemization.
    /// Honoured by sherpa-onnx 1.13.x; ignored by 2.x.
    pub data_dir: Option<String>,
}

impl EngineConfig {
    pub fn new(model_dir: impl Into<PathBuf>) -> Self {
        EngineConfig {
            model_dir: model_dir.into(),
            model_file: "model.onnx".into(),
            threads: 6,
            lexicons: vec!["lexicon-us-en.txt".into(), "lexicon-zh.txt".into()],
            data_dir: Some("espeak-ng-data".into()),
        }
    }
}

fn join(dir: &Path, file: &str) -> String {
    dir.join(file).to_string_lossy().replace('\\', "/")
}

pub struct Engine {
    inner: OfflineTts,
}

impl Engine {
    pub fn load(cfg: &EngineConfig) -> Result<Self> {
        let lexicon = (!cfg.lexicons.is_empty()).then(|| {
            cfg.lexicons
                .iter()
                .map(|f| join(&cfg.model_dir, f))
                .collect::<Vec<_>>()
                .join(",")
        });
        let config = OfflineTtsConfig {
            model: OfflineTtsModelConfig {
                kokoro: OfflineTtsKokoroModelConfig {
                    model: Some(join(&cfg.model_dir, &cfg.model_file)),
                    voices: Some(join(&cfg.model_dir, "voices.bin")),
                    tokens: Some(join(&cfg.model_dir, "tokens.txt")),
                    data_dir: cfg.data_dir.as_ref().map(|d| join(&cfg.model_dir, d)),
                    lexicon,
                    length_scale: 1.0,
                    ..Default::default()
                },
                num_threads: cfg.threads,
                debug: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let inner = OfflineTts::create(&config).ok_or_else(|| {
            TtsError::CreateFailed(format!(
                "model_dir={} model_file={}",
                cfg.model_dir.display(),
                cfg.model_file
            ))
        })?;
        Ok(Engine { inner })
    }

    pub fn sample_rate(&self) -> i32 {
        self.inner.sample_rate()
    }

    pub fn num_speakers(&self) -> i32 {
        self.inner.num_speakers()
    }

    /// Synthesize one chunk (≤250 chars recommended) at the given voice.
    pub fn synthesize(&self, text: &str, voice: Voice) -> Result<Vec<f32>> {
        let gen = GenerationConfig {
            sid: voice.sid,
            speed: 1.0,
            ..Default::default()
        };
        let audio = self
            .inner
            .generate_with_config(text, &gen, None::<fn(&[f32], f32) -> bool>)
            .ok_or_else(|| {
                TtsError::GenerateFailed(format!("sid={} text={text:.40}…", voice.sid))
            })?;
        Ok(audio.samples().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_defaults_match_sprint0_picks() {
        assert_eq!(DEFAULT_NARRATOR.name, "af_bella");
        assert_eq!(DEFAULT_NARRATOR.sid, 2);
        assert_eq!(DEFAULT_HOST.name, "am_adam");
        assert_eq!(DEFAULT_HOST.sid, 11);
    }

    #[test]
    fn all_english_voices_unique_and_lookupable() {
        assert_eq!(ENGLISH_VOICES.len(), 28);
        for fav in FAVORITE_VOICES {
            assert!(voice_by_name(fav).is_some(), "favorite {fav} resolves");
        }
        assert_eq!(voice_by_name("bm_george").map(|v| v.sid), Some(26));
        assert!(voice_by_name("no_such_voice").is_none());
    }
}
