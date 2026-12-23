> ⚠️ **SUPERSEDED by [`../architecture.md`](../architecture.md) (v2).** Kept for history only — do not implement from this file.

# LoreCast — Local Book-to-Podcast Studio (`architecture.md`)

## 1. Executive Summary & Design Philosophy
**LoreCast** is a standalone, offline-first Windows desktop application (`.exe`) built with **Rust + Tauri v2** that transforms `.epub` and `.pdf` books into bite-sized, podcast-style audio episodes (`5–10 minutes` default target) with genre-matched cover art, subtle background ambience, optional AI-generated *"Previously on..."* recaps, and one-click `.mp3` export for mobile listening.

### Core Architectural Principles
1. **Zero Cloud, Zero API Limits:** Voice synthesis runs 100% locally via **Kokoro-82M ONNX** (`int8`/`fp16`), bundled cleanly beside the executable.
2. **CPU-First Performance:** Engineered to run smoothly on standard desktop hardware (e.g., 16GB RAM, integrated or entry-level 4GB GPUs) without saturating VRAM or freezing the UI.
3. **Just-in-Time (JIT) Audio Generation:** Generates Episode 1 immediately upon import and pre-renders Episode `N+1` in the background while Episode `N` plays—avoiding multi-hour upfront waits and wasted disk space.
4. **Non-Blocking Ollama Enhancement:** Integrates with local Ollama (`localhost:11434`) when running for smart genre tagging, punchy episode titles, and 2-sentence recaps—but degrades gracefully with zero errors if Ollama is offline.
5. **Single-Source Audio Pipeline:** Every episode is mixed and encoded once into a cached `.mp3` file (Voice + 12% Ambient Loop + ID3 tags + Cover Art). The in-app player streams this cached `.mp3`, and exporting to a phone simply copies the file.

---

## 2. Recommended Tech Stack

| Layer | Technology / Crate | Purpose & Justification |
| :--- | :--- | :--- |
| **Desktop Shell** | **Tauri v2** (Windows `.exe`) | Lightweight WebView2 UI (~15MB installer binary), native Windows file dialogs, system tray support. |
| **Frontend UI** | **React + TypeScript + Tailwind CSS** | Clean podcast-player UI, HTML5 `<audio>` playback with speed/sleep controls, Canvas cover art generator. |
| **Database** | **SQLite (`rusqlite` / `sqlx`)** | Embedded local database storing books, normalized chapters, episodes, playback timestamps, and settings. |
| **EPUB Parser** | **`epub` crate + `scraper`** | Unzips `.epub` archives, walks spine order, extracts clean HTML text and embedded cover images. |
| **PDF Parser** | **`pdf-extract` / `lopdf` + Regex Pipeline** | Extracts raw page text, strips running headers/footers, de-hyphenates line breaks, and normalizes paragraphs. |
| **Local TTS Engine** | **`tts-rs` / `ort` (ONNX Runtime)** | Runs **Kokoro-82M** (`kokoro-v1.0.int8.onnx`, ~88MB) on CPU at faster-than-realtime speeds with multi-voice support. |
| **Audio Mixing & MP3** | **`hound` + `symphonia` + bundled `ffmpeg.exe` (or `mp3lame-encoder`)** | Mixes 24kHz Kokoro speech PCM with looping stereo ambient beds at -18dB (~12% volume), applies 3s fades, encodes 128kbps MP3 with ID3 metadata. |
| **Optional LLM** | **Ollama REST API (`reqwest`)** | Non-blocking background calls to `http://localhost:11434/api/generate` (e.g., `qwen2.5:3b` or `llama3.1:8b`) for genre mood, episode titles, and recaps. |

---

## 3. Distribution & Directory Layout
To avoid multi-gigabyte monolithic `.exe` unpacking delays, the application ships as a clean portable folder (or InnoSetup installer) where heavy static assets live in `/resources` alongside the lightweight executable:

```text
LoreCast/
├── LoreCast.exe                 # Compiled Rust + Tauri v2 binary (~18 MB)
├── resources/
│   ├── models/
│   │   ├── kokoro-v1.0.int8.onnx # Quantized Kokoro TTS model (~88 MB, fast CPU inference)
│   │   └── voices-v1.0.bin       # Voice style embeddings (~25 MB, 20+ voices)
│   ├── bin/
│   │   └── ffmpeg.exe            # Stripped audio-only static binary (~25 MB) for mixing & MP3 encoding
│   └── ambience/
│       ├── neutral_warm.ogg      # Subtle room tone / soft vinyl crackle (Default / Non-fiction)
│       ├── horror_dark.ogg       # Low eerie drone + distant wind
│       ├── adventure_pulse.ogg   # Rhythmic acoustic / light cinematic underscore
│       ├── scifi_synth.ogg       # Deep analog space hum
│       ├── mystery_noir.ogg      # Rain on window + muted Rhodes
│       └── study_lofi.ogg        # Minimalist warm Rhodes loop (Textbooks / College PDFs)
└── data/                         # Created automatically on first launch (AppData or portable)
    ├── lorecast.db               # SQLite database
    └── library/
        └── <book_uuid>/
            ├── cover_base.png    # Extracted or generated base book cover
            ├── parsed_book.json  # Normalized canonical book text
            └── episodes/
                ├── ep_001.mp3    # Ready-to-play & exportable mixed MP3
                └── ep_002.mp3
```

---

## 4. Core Pipelines & Algorithms

### 4.1 Unified Document Normalization (EPUB & PDF → Canonical JSON)
Instead of converting PDFs into EPUBs (which frequently corrupts layout trees), both parsers emit an identical `CanonicalBook` JSON schema:

```json
{
  "book_id": "uuid-v4",
  "title": "Introduction to Algorithms",
  "author": "Thomas H. Cormen",
  "source_format": "pdf",
  "detected_mood": "study_lofi",
  "sections": [
    {
      "index": 0,
      "heading": "Chapter 1: The Role of Algorithms in Computing",
      "paragraphs": [
        "Informally, an algorithm is any well-defined computational procedure...",
        "..."
      ]
    }
  ]
}
```

#### PDF Cleanup Heuristics (Crucial for College Textbooks)
1. **Header/Footer Stripping:** Compare the top 2 and bottom 2 lines across consecutive pages; any string matching >60% similarity (page numbers, chapter running titles) is discarded.
2. **De-Hyphenation:** Regex `([a-zA-Z])-\s*
\s*([a-zA-Z])` → `$1$2` so split words (`algo-
rithm`) are read smoothly.
3. **Line Unwrapping:** Join single newlines inside paragraphs into spaces while preserving double newlines (`

`) as paragraph boundaries.
4. **Noise Filtering:** Strip isolated citation brackets (`[12]`, `(Smith et al., 2020)` toggleable in Settings) and skip pages that are >70% numeric tables or raw equations.

---

### 4.2 Smart Episode Slicer (`5–10 Minute` Target Window)
At a default Kokoro narration rate of `1.0x` (~155 words per minute), a **7.5-minute episode equals ~1,150 words** (falling squarely inside your `5–10 minute` sweet spot).

#### Slicing Algorithm Rules:
1. **Target Range:** `min_words = 750` (~5 min), `ideal_words = 1,150` (~7.5 min), `hard_max_words = 1,650` (~10.5 min; expandable to `2,500` if `"Prefer Full Short Chapters"` is toggled).
2. **Natural Break Scoring:** Walk paragraphs sequentially while accumulating `word_count`:
   * If `word_count >= min_words` AND a **new Chapter / `H1` heading** arrives → **Slice immediately** (prevents bleeding two unrelated chapters together).
   * If `word_count >= ideal_words` AND a **scene break (`***`, `---`) or `H2` subheading** arrives → **Slice immediately**.
   * If `word_count >= ideal_words` → Slice at the very next **paragraph boundary**.
   * Never slice mid-sentence.
3. **Result:** Long 40-minute chapters are cleanly divided into 4–5 digestible ~7-minute episodes (*"Ch. 3 (Part 1 of 4)"*), while short 6-minute chapters stay intact as single episodes.

---

### 4.3 Text-to-Speech Pre-Processor & Kokoro Synthesis
Before passing an episode's paragraphs to Kokoro ONNX, run a deterministic **TTS Sanitizer**:
* **Roman Numerals:** Convert standalone Roman numerals after headings (`Chapter IV` → `Chapter 4`, `Part IX` → `Part 9`).
* **Abbreviations:** Expand `Dr.`, `Prof.`, `Fig.`, `Eq.`, `e.g.`, `i.e.`, `vs.` into spoken words (`Figure`, `Equation`, `for example`, `that is`, `versus`).
* **Sentence Chunking:** Split paragraphs into sentences (`<= 250 characters` per chunk) so Kokoro maintains consistent prosody and breathing pauses (`350ms` silence inserted between sentences, `750ms` between paragraphs).
* **Dual-Voice Host Mode (Optional):**
  * **Host Voice (e.g., `am_adam`):** Reads the episode header & *"Previously on..."* recap.
  * **Narrator Voice (e.g., `af_heart` or `bm_george`):** Reads the book content.

---

### 4.4 Audio Mixing & MP3 Mastering Pipeline
Once Kokoro outputs `speech.wav` (24kHz mono PCM), `ffmpeg.exe` executes a single fast filter graph (`< 1.5 seconds` per episode) to produce `ep_XXX.mp3`:

```bash
ffmpeg -y -i speech.wav -stream_loop -1 -i ambience/study_lofi.ogg   -filter_complex "[1:a]volume=0.12,afade=t=in:st=0:d=3,afade=t=out:st=DURATION-3:d=3[bg];                   [0:a][bg]amix=inputs=2:duration=first:dropout_transition=2[out]"   -map "[out]" -c:a libmp3lame -b:a 128k -id3v2_version 3   -metadata title="Ep 03: The Divide-and-Conquer Approach"   -metadata album="Introduction to Algorithms"   ep_003.mp3
```

---

### 4.5 Optional Non-Blocking Ollama Intelligence
When a book is imported or an episode is queued, a background Tokio task checks `GET http://localhost:11434/api/tags` with a **500ms timeout**:

| Feature | When Ollama is Online | Fallback When Ollama is Offline |
| :--- | :--- | :--- |
| **Genre & Ambience Detection** | Sends first 1,200 words + TOC; returns JSON `{"mood": "scifi_synth", "palette": "#1e293b"}`. | Keyword scan on title/blurb (`"algorithm"`, `"chapter"` → `study_lofi`; `"murder"`, `"blood"` → `mystery_noir`; default `neutral_warm`). |
| **Punchy Episode Titles** | Generates a 4–6 word podcast-style episode title from the episode's text. | Uses `"Episode 04 — Chapter 2 (Part 2)"`. |
| **"Previously On..." Recap** | Summarizes Episode `N-1` into a 2-sentence spoken hook (`~45 words`) prepended to Episode `N`. | Skips recap intro cleanly; starts directly with Episode title. |

---

## 5. SQLite Database Schema

```sql
CREATE TABLE books (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    author TEXT,
    source_path TEXT NOT NULL,
    cover_path TEXT,
    mood_preset TEXT DEFAULT 'neutral_warm',
    narrator_voice TEXT DEFAULT 'af_heart',
    host_voice TEXT DEFAULT 'am_adam',
    ambience_volume REAL DEFAULT 0.12,
    created_at INTEGER NOT NULL
);

CREATE TABLE episodes (
    id TEXT PRIMARY KEY,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    episode_number INTEGER NOT NULL,
    title TEXT NOT NULL,
    recap_text TEXT,
    raw_text TEXT NOT NULL,
    word_count INTEGER NOT NULL,
    duration_seconds INTEGER,
    audio_path TEXT,
    status TEXT DEFAULT 'pending', -- 'pending' | 'generating' | 'ready' | 'error'
    playback_position_sec REAL DEFAULT 0.0,
    is_completed INTEGER DEFAULT 0
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
```

---

## 6. Recommended Default Settings & User Tuning Page
Since you wanted sensible out-of-the-box defaults with a **Settings Page** to fine-tune everything later, here are the recommended initial defaults:

### Episode Slicing Defaults
* **Target Episode Length:** `7.5 minutes` (`5–10 min` range) — *Tunable slider: 3 min to 25 min*
* **Respect Short Chapters:** `ON` (If a whole chapter is under `11 minutes`, keep it as one episode instead of splitting)
* **Skip Academic Citations & Footnotes:** `ON` (Prevents TTS from reading `[14]` or URLs aloud)

### Voice & Audio Defaults
* **Default Narrator Voice:** `af_heart` (Warm American Female) — *Dropdown preview of all bundled Kokoro voices*
* **Host Intro & Recap Voice:** `am_adam` (Clear American Male) — *Toggleable ON/OFF*
* **Narration Base Speed:** `1.0x` — *Tunable `0.8x` to `1.5x` baked into audio, plus live `0.75x–2.5x` player speed*
* **Background Ambience Volume:** `12%` (`-18 dB`) — *Tunable `0%` (Voice Only) to `30%`*
* **Auto-Generate Next Episode (JIT):** `ON` (Pre-generates Episode `N+1` in background during playback)

### AI & Storage Defaults
* **Ollama Integration:** `Auto-Detect` (`http://localhost:11434`) — *Model selector dropdown + "Test Connection" badge*
* **Auto-Recaps ("Previously on..."):** `ON (when Ollama is active)`
* **Export Folder Path:** `~/Music/LoreCast Exports` — *One-click "Export Book as Podcast Season (.mp3)"*

---

## 7. UI & UX Layout (3-Pane Podcast Studio)
1. **Left Sidebar (Bookshelf):** Imported books with genre-tinted cover thumbnails, completion progress rings (`4 / 18 Eps`), and `+ Import EPUB / PDF` button.
2. **Center Pane (Episode Feed):**
   * Top Banner: Dynamic genre-styled cover art, book title, voice selector pill, mood/ambience switcher, and **Export All Ready MP3s** button.
   * Scrollable Episode List: Shows Episode #, AI/Chapter Title, estimated duration (`7m 40s`), status badge (`Ready`, `Generating...`, `Queued`), and individual download/export icon.
3. **Bottom Persistent Player Bar:**
   * Episode-specific generated artwork thumbnail (Episode # + mood filter).
   * Play/Pause, `-15s` / `+30s` skip buttons, scrubbable waveform/progress bar.
   * Playback speed toggle (`1.0x`, `1.25x`, `1.5x`, `2.0x`), **Sleep Timer** (`15m`, `30m`, `End of Episode`), and live ambient preview toggle.
