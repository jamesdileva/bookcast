//! Sprint 2 OOV probe (throwaway): synthesize OOV-heavy vs in-vocab control
//! text and compare durations. Run:
//!   cargo run --release --example probe -- <model_dir> <sid> <threads> <data_dir|nodata>
//! Prints seconds + peak per text. Dropped words ⇒ markedly shorter audio.

use bookcast_tts::engine::{voice_by_name, Engine, EngineConfig, ENGLISH_VOICES};
use std::time::Instant;

const OOV_TEXT: &str = "Marta climbed the lighthouse. The shopkeepers watched the storm approach. \
Zebulon Quimby joked about gnarled xylophones and walnut dashboards.";
const CONTROL_TEXT: &str =
    "The woman climbed the tall tower. The people in town watched the rain come. \
The teacher talked about the old buildings and the river road.";

fn run(engine: &Engine, label: &str, text: &str, sid: i32) {
    let voice = ENGLISH_VOICES
        .iter()
        .copied()
        .find(|v| v.sid == sid)
        .unwrap();
    let t = Instant::now();
    match engine.synthesize(text, voice) {
        Ok(samples) => {
            let dur = samples.len() as f64 / engine.sample_rate() as f64;
            let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            println!(
                "{label} sid={sid} synth_s={:.2} audio_s={dur:.2} peak={peak:.3} words~{}",
                t.elapsed().as_secs_f64(),
                text.split_whitespace().count()
            );
        }
        Err(e) => println!("{label} sid={sid} ERROR {e}"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let model_dir = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "models/kokoro-multi-lang-v1_0".into());
    let sid: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2);
    let threads: i32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(6);
    let mode = args.get(4).cloned().unwrap_or_else(|| "data".into());
    let _ = voice_by_name("af_bella");

    let mut cfg = EngineConfig::new(&model_dir);
    cfg.threads = threads;
    if mode == "nodata" {
        cfg.data_dir = None;
    }
    let engine = Engine::load(&cfg).expect("engine load");
    println!(
        "mode={mode} speakers={} rate={} voice={}",
        engine.num_speakers(),
        engine.sample_rate(),
        ENGLISH_VOICES
            .iter()
            .find(|v| v.sid == sid)
            .map(|v| v.name)
            .unwrap_or("?")
    );
    run(&engine, "OOV    ", OOV_TEXT, sid);
    run(&engine, "CONTROL", CONTROL_TEXT, sid);
    // single-word probes: longer audio = the word was actually spoken
    run(&engine, "WORD-Marta   ", "Marta.", sid);
    run(&engine, "WORD-Maria   ", "Maria.", sid);
    run(&engine, "WORD-Zebulon ", "Zebulon.", sid);
}
