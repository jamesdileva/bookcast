> ⚠️ **SUPERSEDED by [`../pitfalls-and-guide.md`](../pitfalls-and-guide.md) (v2).** Kept for history only — do not implement from this file.

# LoreCast — Implementation Pitfalls, Traps & Best Practices (`pitfalls-and-guide.md`)

## 1. PDF Parsing Traps (And How to Prevent Them)
PDFs are the #1 source of broken audiobooks. Handle these edge cases during ingestion:

* **Trap 1: Multi-Column Academic Layouts**
  * *Symptom:* A 2-column textbook PDF reads Line 1 of Column A, then Line 1 of Column B, producing complete nonsense.
  * *Fix:* Detect page X-coordinates of text blocks (`lopdf` / `pdfium-render`). If two distinct vertical text columns exist (`x < page_width * 0.48` and `x > page_width * 0.52`), sort all blocks in Column 1 top-to-bottom **before** reading Column 2.
* **Trap 2: Mathematical Formulas & Code Blocks**
  * *Symptom:* Kokoro attempts to pronounce `∑_{i=1}^n O(n log n)` as garbled letters for 45 seconds.
  * *Fix:* Detect lines with high symbol-to-letter ratios (`> 30%` non-alphanumeric math/code symbols) and replace them with a clean spoken placeholder: *"[Equation omitted]"* or *"[Code block omitted]"* (configurable in Settings).
* **Trap 3: Scanned Image-Only PDFs**
  * *Symptom:* Imported PDF returns 0 words because pages are scanned JPEGs.
  * *Fix:* Check average characters per page on import. If `< 50 chars/page`, surface a friendly warning banner: *"This PDF appears to be a scanned image without selectable text."*

---

## 2. Kokoro ONNX & Windows `.exe` Packaging Traps

* **Trap 4: Bundle Bloat Inside the Executable**
  * *Symptom:* Embedding the `.onnx` model and `ffmpeg.exe` via Tauri's `include_bytes!()` bloats RAM usage and slows startup.
  * *Fix:* Use Tauri's `bundle.resources` config in `tauri.conf.json` so `models/` and `bin/` copy next to `LoreCast.exe` on disk and load via memory-mapped file paths (`ort` automatically memory-maps `.onnx` files with minimal RAM overhead).
* **Trap 5: Kokoro Token Length Limit (510 Phoneme Tokens)**
  * *Symptom:* Passing an entire long paragraph into Kokoro at once truncates the end of the paragraph or causes audio artifacts.
  * *Fix:* Always split text at sentence boundaries (`.`, `!`, `?`) and enforce a hard ceiling of **~250 characters per inference call**, concatenating the resulting `f32` audio buffers with `300ms` of zero-samples (`0.0f32`) between sentences.
* **Trap 6: Missing `espeak-ng` Phonemizer Dependencies on Windows**
  * *Symptom:* Some Rust Kokoro wrappers fail on clean Windows machines if `espeak-ng.dll` or `espeak-ng-data` isn't found in system PATH.
  * *Fix:* Either use a Rust crate with a built-in pure-Rust G2P/phonemizer (such as `Kokoros`) OR bundle `espeak-ng.dll` + `espeak-ng-data/` directly inside `resources/bin/` and set `ESPEAK_DATA_PATH` programmatically on app startup.

---

## 3. Audio Mixing & Player UX Traps

* **Trap 7: Background Ambience Drowning Out Speech**
  * *Symptom:* Music/rain sounds fine on desktop speakers but makes voices hard to understand on phone earbuds or in a car.
  * *Fix:* Cap default ambience at `12%` (`volume=0.12`) and apply a gentle low-pass/mid-scoop EQ (`equalizer=f=1500:t=q:w=1.5:g=-4`) to the ambient bed in `ffmpeg` so it sits behind the human vocal frequency range (`300Hz–3kHz`).
* **Trap 8: Orphaned Temp `.wav` Files Filling Disk Space**
  * *Symptom:* Raw 24kHz `.wav` files take ~3MB per minute (~25MB per episode), eating gigabytes over time.
  * *Fix:* Write intermediate `.wav` files to `std::env::temp_dir()` and immediately delete them inside a Rust `Drop` guard as soon as `ffmpeg.exe` finishes encoding the `128kbps` `.mp3` (~1MB per minute).
* **Trap 9: Background Generation Stuttering UI**
  * *Symptom:* Generating Episode 2 on all CPU cores makes the Tauri UI lag or stutters audio playback.
  * *Fix:* Limit ONNX Runtime intra-op threads (`with_intra_threads(num_cpus / 2)`) and run synthesis on a dedicated `tokio::task::spawn_blocking` worker queue with a single-episode concurrency lock (`Semaphore::new(1)`).

---

## 4. Recommended 4-Sprint Build Roadmap

1. **Sprint 1 — Core Ingestion & Slicer (CLI/Backend First):**
   * Implement `epub` and `pdf` parsers outputting `CanonicalBook` JSON.
   * Build the `5–10 min` (`750–1,650 word`) smart boundary slicer and verify chapter/part titles on both a novel and a dense college PDF.
2. **Sprint 2 — Local Kokoro TTS & FFmpeg Mixer:**
   * Integrate `kokoro-v1.0.int8.onnx` + `voices-v1.0.bin` in Rust.
   * Build the TTS sanitizer, sentence chunker, and `ffmpeg` ambient loop mixer outputting tagged `.mp3` files.
3. **Sprint 3 — Tauri v2 Podcast Player UI & JIT Queue:**
   * Build the 3-pane React UI (Bookshelf, Episode List, Persistent Bottom Player).
   * Wire up SQLite persistence, playback speed/sleep timer, JIT background pre-generation (`N+1`), and the Settings tuning page.
4. **Sprint 4 — Dynamic Covers, Optional Ollama & Phone Export:**
   * Add Canvas genre-tinted episode cover generation.
   * Hook up non-blocking Ollama genre detection, episode titling, and *"Previously on..."* recaps.
   * Add one-click `"Export Season to Folder"` with clean `01 - Episode Title.mp3` naming for phone transfer.
