//! BookCast TTS: Kokoro engine wrapper + FFmpeg mixing (Sprint 2).
//! Native/heavy dependencies live here so `bookcast-core` stays pure.

pub mod cover;
pub mod engine;
pub mod mixer;
pub mod render;

pub use engine::{voice_by_name, Engine, EngineConfig, Voice, ENGLISH_VOICES};
