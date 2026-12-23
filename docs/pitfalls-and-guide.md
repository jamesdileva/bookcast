# LoreCast — Implementation Pitfalls, Traps & Best Practices (`pitfalls-and-guide.md`)

## 1. PDF Parsing Traps (And How to Prevent Them)
PDFs are the #1 source of broken audiobooks. Handle these edge cases during ingestion:

* **Trap 1: Multi-Column Academic Layouts**
  * *Symptom:* A 2-column textbook PDF reads Line 1 of Column A, then Line 1 of Column B, producing complete nonsense.
  * *Fix:* Detect page X-coordinates of text blocks (`pdfium-render`). If two distinct vertical text columns exist (`x < page_width * 0.48` and `x > page_width * 0.52`), sort all blocks in Column 1 top-to-bottom **before** reading Column 2. Detect per page, and treat full-width titles and figures separately.
* **Trap 2: Mathematical Formulas & Code Blocks**
  * *Symptom:* Kokoro attempts to pronounce `∑_{i=1}^n O(n log n)` as garbled letters for 45 seconds.
  * *Fix:* Detect lines with high symbol-to-letter ratios (`> 30%` non-alphanumeric math/code symbols) and replace them with a clean spoken placeholder: *"Equation omitted"* or *"Code block omitted"* (configurable in Settings).
* **Trap 3: Scanned Image-Only PDFs**
  * *Symptom:* Imported PDF returns 0 words because pages are scanned JPEGs.
  * *Fix:* Check average characters per page on import. If `< 50 chars/page`, surface a friendly warning banner: *"This PDF appears to be a scanned image without selectable text."*

---

## 2. Kokoro ONNX & Windows `.exe` Packaging Traps

* **Trap 4: Bundle Bloat Inside the Executable**
  * *Fix:* Ship the model and binaries through Tauri's `bundle.resources`, not `include_bytes!()`.
* **Trap 5: Kokoro Token Length Limit (~510 phoneme tokens)**
  * *Fix:* Split at sentence boundaries with a ceiling of **~250 characters per call**; join with `350ms` silence between sentences and `750ms` between paragraphs. Test that no audio is truncated.
* **Trap 6: Missing Phonemizer Data on Windows**
  * *Fix:* Ship the `espeak-ng-data` folder from the sherpa-onnx Kokoro package and pass its path in the config. Test on a PC without developer tools, including an install path with spaces and non-English characters.

---

## 3. Audio Mixing & Player UX Traps

* **Trap 7: Background Ambience Drowning Out Speech**
  * *Symptom:* Music/rain sounds fine on desktop speakers but makes voices hard to understand on phone earbuds or in a car.
  * *Fix:* Cap default ambience at `12%` (`volume=0.12`) and apply a gentle low-pass/mid-scoop EQ (`equalizer=f=1500:t=q:w=1.5:g=-4`) to the ambient bed in `ffmpeg` so it competes less with speech. Never let `amix` use its default normalization (`normalize=0`).
* **Trap 8: Orphaned Temp `.wav` Files Filling Disk Space**
  * *Symptom:* Raw 24kHz `.wav` files take ~3MB per minute (~25MB per episode), eating gigabytes over time.
  * *Fix:* Write intermediate `.wav` files to a `LoreCast` subfolder of `std::env::temp_dir()`, cleared on startup (a crash skips `Drop`) and immediately delete them inside a Rust `Drop` guard as soon as `ffmpeg.exe` finishes encoding the `128kbps` `.mp3` (~1MB per minute).
* **Trap 9: Background Generation Stuttering UI**
  * *Symptom:* Generating Episode 2 on all CPU cores makes the Tauri UI lag or stutters audio playback.
  * *Fix:* Limit ONNX Runtime intra-op threads (the engine's thread count set to about half your cores) and run synthesis on a dedicated `tokio::task::spawn_blocking` worker queue with a single-episode concurrency lock (`Semaphore::new(1)`).

---

## 4. Book & Playback Traps

* **Trap 10: DRM-protected EPUBs.** Many store purchases are encrypted. Show a clear "unsupported" message; do not attempt to remove protection.
* **Trap 11: Footnotes, captions and tables in EPUB.** Drop footnote markers and bodies (setting), and announce or skip tables rather than reading cell by cell.
* **Trap 12: Wrong chapter list.** Some books have a useless table of contents. The episode preview is the safety net, so never generate before it is confirmed.
* **Trap 13: Recaps that invent.** Build the recap from the previous episode's text only, cap its length, and let the user switch it off per book.
* **Trap 14: Export names.** Use zero-padded numbers (`001 - Title.mp3`), strip `\ / : * ? " < > |`, shorten long titles and set the track tag, since some phone players ignore file names.

The sprint roadmap lives in [`architecture.md`](architecture.md) §9; individual sprint plans live in [`sprints/`](sprints/).
