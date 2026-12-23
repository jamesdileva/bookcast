# LoreCast — Local Book-to-Podcast Studio (`architecture.md`)

**Companion:** [`pitfalls-and-guide.md`](pitfalls-and-guide.md). If they disagree, this file wins. ("BookCast" is the repo/file name, "LoreCast" the product name.) Sprint plans live in [`sprints/`](sprints/); §9 below is the roadmap overview. The *why* behind decisions is in [`../worklog.md`](../worklog.md).

## 1. Executive Summary & Design Philosophy
**LoreCast** is a standalone, offline-first Windows desktop application (`.exe`) built with **Rust + Tauri v2** that transforms `.epub` and `.pdf` books into podcast-style audio episodes of a length you choose (about 9 minutes by default) with genre-matched cover art, subtle background ambience, optional AI-generated *"Previously on..."* recaps, and one-click `.mp3` export for mobile listening.

### Core Architectural Principles
1. **Zero Cloud, Zero API Limits:** Voice synthesis runs 100% locally via **Kokoro-82M** (through `sherpa-onnx`), bundled cleanly beside the executable.
2. **CPU-First Performance:** Engineered to run smoothly on standard desktop hardware (e.g., 16GB RAM, integrated or entry-level 4GB GPUs) without saturating VRAM or freezing the UI.
3. **Just-in-Time (JIT) Audio Generation:** Generates Episode 1 once the episode plan is confirmed and keeps 2 episodes rendered ahead of playback (more at high playback speed)—avoiding multi-hour upfront waits and wasted disk space.
4. **Non-Blocking Ollama Enhancement:** Integrates with local Ollama (`localhost:11434`) when running for smart genre tagging, punchy episode titles, and 2-sentence recaps—but degrades gracefully with zero errors if Ollama is offline.
5. **Single-Source Audio Pipeline:** Every episode is mixed and encoded once into a cached `.mp3` file (Voice + 12% Ambient Loop + ID3 tags + Cover Art). The in-app player streams this cached `.mp3`, and exporting to a phone simply copies the file.

---

## 2. Recommended Tech Stack

| Layer | Technology / Crate | Purpose & Justification |
| :--- | :--- | :--- |
| **Desktop Shell** | **Tauri v2** (Windows `.exe`) | Lightweight WebView2 UI (installer size depends on model and FFmpeg; measure it), native Windows file dialogs, system tray support. |
| **Frontend UI** | **React + TypeScript + Tailwind CSS** | Clean podcast-player UI, HTML5 `<audio>` playback with speed/sleep controls, Canvas cover art generator. |
| **Database** | **SQLite (`rusqlite` / `sqlx`)** | Embedded local database storing books, normalized chapters, episodes, playback timestamps, and settings. |
| **EPUB Parser** | **`rbook` (verify licence) or `zip` + XML, plus `scraper`** | Spine order, table of contents, clean text, cover. The `epub` crate is GPL-3.0. |
| **PDF Parser** | **`pdfium-render` (ships `pdfium.dll`)** | Extracts text with positions and bookmarks (needed for columns and chapters), strips running headers/footers, de-hyphenates line breaks, and normalizes paragraphs. |
| **Local TTS Engine** | **`sherpa-onnx` (official Rust crate)** | Runs **Kokoro-82M** with its phonemizer data. Sprint 0 benchmarks `int8` vs. full precision on your CPU; do not assume `int8` is faster. |
| **Audio Mixing & MP3** | **`hound` + bundled `ffmpeg.exe`** | Mixes 24kHz Kokoro speech PCM with looping stereo ambient beds at -18dB (~12% volume), applies 3s fades, encodes 128kbps MP3 with ID3 metadata. |
| **Optional LLM** | **Ollama REST API (`reqwest`)** | Non-blocking background calls to `http://localhost:11434/api/generate` (e.g., `qwen2.5:3b` or `llama3.1:8b`) for genre mood, episode titles, and recaps. |

---

## 3. Distribution & Directory Layout
An installer (one desktop shortcut) places heavy assets next to the executable. User data goes in AppData, since the install folder may be read-only.

```text
<install>/
├── LoreCast.exe
└── resources/
    ├── models/          # Kokoro model, voices, tokens, phonemizer data (from the sherpa-onnx package)
    ├── bin/             # ffmpeg.exe, pdfium.dll
    └── ambience/        # neutral_warm, horror_dark, adventure_pulse, scifi_synth,
                         # mystery_noir, study_lofi (.ogg) + LICENSES.txt
%APPDATA%/LoreCast/
├── lorecast.db
└── library/<book_uuid>/
    ├── source.epub|pdf  # copy of the import
    ├── cover.jpg
    ├── parsed_book.json
    └── episodes/ep_001.mp3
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
      "kind": "body",
      "blocks": [
        { "id": 0, "type": "paragraph", "text": "Informally, an algorithm is..." },
        { "id": 1, "type": "scene_break" },
        { "id": 2, "type": "subheading", "text": "Algorithms as a technology" }
      ]
    }
  ]
}
```

Block IDs are unique across the book and never change; episodes and listening positions refer to them.

**Finding chapters** (in order of trust): EPUB table of contents (it can point to anchors inside a file, and a chapter can span files); PDF bookmarks; headings by font size or "Chapter N" patterns; otherwise none, and you fix it in the episode preview. `kind` is `front`, `body` or `back`. Copyright page, contents, index and bibliography are excluded by default and can be re-included.

#### PDF Cleanup Heuristics (Crucial for College Textbooks)
1. **Header/Footer Stripping:** Compare the top 2 and bottom 2 lines across consecutive pages; discard a line only if it (ignoring digits) repeats on many pages in the same position.
2. **De-Hyphenation:** Rejoin a word split at a line end. Drop the hyphen only if the joined word is a known word or appears elsewhere in the book; otherwise keep it (`well-known`).
3. **Line Unwrapping:** Join single newlines inside paragraphs into spaces while preserving double newlines (`

`) as paragraph boundaries.
4. **Noise Filtering:** Strip isolated citation brackets (`[12]`, `(Smith et al., 2020)` toggleable in Settings) and skip pages that are >70% numeric tables or raw equations.

---

### 4.2 Episode Length & Slicer
Estimates use about 155 words per minute. A 200-page book is roughly 55,000 words, or about 6 hours of audio (check your own books: page density varies).

| Preset | Target words `T` | Per episode | Episodes for ~55k words |
| :--- | :--- | :--- | :--- |
| **Short** | 800 | ~5 min | ~70 |
| **Standard (default)** | 1,400 | ~9 min | ~40 |
| **Long** | 2,800 | ~18 min | ~20 |
| **By chapter** | whole chapter | varies | one per chapter |

A custom slider (3–25 min) sets `T = minutes × 155`. All limits derive from `T`.

**Algorithm**
1. **Never cross a chapter boundary**, except to merge a tiny body chapter (`< 0.35 T`) with its neighbour.
2. A chapter of `W <= 1.35 T` words is one episode. This is the only "keep short chapters whole" rule.
3. Otherwise pick `k ≈ W / T` parts and choose **all cut points of the chapter together** (dynamic programming), so there is never a tiny leftover part. Each part should be `0.65–1.35 T`; try `k-1` and `k+1` too.
4. Cost per plan = sum over parts of `((length - W/k) / T)²`, plus a penalty per cut: scene break or subheading `0`, ordinary paragraph end `0.15`, mid-dialogue or a next paragraph opening with a linking word ("But", "However", "This") `0.4`.
5. Never cut mid-sentence. Split at a sentence only if one paragraph is too large to fit.
6. If no plan meets the limits, relax them and flag those episodes in the preview.
7. **By chapter** mode splits only chapters over 40 minutes.
8. Parts are titled *"Chapter 3 (Part 1 of 4)"*.

**Optional Ollama assist:** for each cut, offer the model up to 3 nearby candidate breaks and let it choose the most natural. It never invents positions or edits text.

### 4.2.1 Episode Preview (before any audio is generated)
Shows episode count, total hours and, per episode, title, minutes and the first and last sentence. You can switch preset, move a cut to another paragraph, merge, split, rename or exclude, then **Confirm**.

Changing the plan later deletes the affected audio (after a warning). Listening position is kept by block ID.

### 4.3 Text-to-Speech Pre-Processor & Kokoro Synthesis
Before passing an episode's paragraphs to Kokoro ONNX, run a deterministic **TTS Sanitizer**:
* **Roman Numerals:** Convert Roman numerals only after `Chapter`, `Part`, `Book` or `Act` (`Chapter IV` → `Chapter 4`, `Part IX` → `Part 9`).
* **Abbreviations:** Expand `Dr.` (before a name), `Prof.`, `Fig.`, `Eq.`, `e.g.`, `i.e.`, `vs.` into spoken words before sentence splitting (`Figure`, `Equation`, `for example`, `that is`, `versus`).
* **Sentence Chunking:** Split paragraphs into sentences; split long ones at commas or spaces (`<= 250 characters` per chunk) so Kokoro maintains consistent prosody and breathing pauses (`350ms` silence inserted between sentences, `750ms` between paragraphs).
* **Pronunciation list:** per-book `find → say as` pairs for names the voice gets wrong.
* **Dual-Voice Host Mode (Optional):**
  * **Host Voice (e.g., `am_adam`):** Reads the episode header & *"Previously on..."* recap.
  * **Narrator Voice (e.g., `af_heart` or `bm_george`):** Reads the book content.

---

### 4.4 Audio Mixing & MP3 Mastering Pipeline
Kokoro writes `speech.wav` (24kHz mono). FFmpeg (4.4 or newer) mixes it:

```bash
ffmpeg -y -i speech.wav -stream_loop -1 -i bed.ogg -i cover.jpg -filter_complex "
 [0:a]loudnorm=I=-16:TP=-1.5,aresample=44100,aformat=channel_layouts=stereo[voice];
 [1:a]aresample=44100,aformat=channel_layouts=stereo,equalizer=f=1500:t=q:w=1.5:g=-4,
      volume=0.12,afade=t=in:d=3,afade=t=out:st=FADE_START:d=3[bg];
 [voice][bg]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.95:level=false[out]"
 -map "[out]" -map 2:v -c:v copy -disposition:v attached_pic
 -c:a libmp3lame -b:a 128k -id3v2_version 3
 -metadata title="..." -metadata album="..." -metadata track="3/40" ep_003.mp3.part.mp3
```

* `normalize=0` matters: by default `amix` turns the narrator down by about 6 dB.
* `FADE_START` = speech duration minus 3 seconds. Pass arguments as a list from Rust, not through a shell.
* Pre-level every ambience file to the same loudness, so `0.12` means the same for all.
* Write to the `.part.mp3` name and rename on success. Ambience `0%` skips the second input and `amix`.
* Ambience is baked in: changing it re-renders the episode.

---

### 4.5 Optional Non-Blocking Ollama Intelligence
When a book is imported or an episode is queued, a background Tokio task checks `GET http://localhost:11434/api/tags` with a **500ms timeout**:

| Feature | When Ollama is Online | Fallback When Ollama is Offline |
| :--- | :--- | :--- |
| **Genre & Ambience Detection** | Sends first 1,200 words + TOC; returns JSON `{"mood": "scifi_synth", "palette": "#1e293b"}`. | Keyword scan on title/blurb (`"algorithm"`, `"chapter"` → `study_lofi`; `"murder"`, `"blood"` → `mystery_noir`; default `neutral_warm`). |
| **Punchy Episode Titles** | Generates a 4–6 word podcast-style episode title from the episode's text. | Uses `"Episode 04 — Chapter 2 (Part 2)"`. |
| **Better cut points** | Picks among slicer candidates (4.2). | Slicer's own choice. |
| **"Previously On..." Recap** | Summarizes Episode `N-1` into a 2-sentence spoken hook (`~45 words`) prepended to Episode `N`. | Skips recap intro cleanly; starts directly with Episode title. |

---

### 4.6 Generation Queue
One render at a time. Priority: the episode you pressed play on, the next two, then **Generate Whole Book** if requested (runs overnight if needed; resumable). On startup, reset `generating` to `pending`. A render is stale when its `render_hash` (text, voices, ambience, volume, recap) changes.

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
    narrator_voice TEXT DEFAULT 'af_bella',  -- Sprint 0 human pick (sid 2, most expressive); per-book dropdown in UI
    host_voice TEXT DEFAULT 'am_adam',
    ambience_volume REAL DEFAULT 0.12,
    file_hash TEXT UNIQUE,            -- detect re-imports
    target_minutes REAL,              -- NULL = by chapter
    plan_confirmed INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE episodes (
    id TEXT PRIMARY KEY,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    episode_number INTEGER NOT NULL,
    title TEXT NOT NULL,
    chapter_index INTEGER NOT NULL,
    start_block INTEGER NOT NULL,
    end_block INTEGER NOT NULL,
    recap_text TEXT,
    raw_text TEXT NOT NULL,
    word_count INTEGER NOT NULL,
    duration_seconds INTEGER,
    audio_path TEXT,
    status TEXT DEFAULT 'pending', -- 'pending' | 'generating' | 'ready' | 'error'
    playback_position_sec REAL DEFAULT 0.0,
    playback_block INTEGER,           -- survives re-slicing
    is_completed INTEGER DEFAULT 0,
    render_hash TEXT,
    error_message TEXT,
    UNIQUE (book_id, episode_number)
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
* **Episode Length:** `Standard (~9 min)`; chosen per book in the preview.
* **Skip Academic Citations & Footnotes:** `ON`

### Voice & Audio Defaults
* **Default Narrator Voice:** `af_bella` (sid 2, Sprint 0 human pick: most expressive) — *Dropdown preview of all bundled Kokoro voices; per-book selector, favorites first (human favorites: `af_bella`, `af_kore`, `af_nicole`, `am_adam`, `am_liam`, `am_michael`)*
* **Host Intro & Recap Voice:** `am_adam` (Clear American Male) — *Toggleable ON/OFF*
* **Playback Speed:** audio is rendered at `1.0x`; the player offers `0.75x–2.5x`.
* **Background Ambience Volume:** `12%` (`-18 dB`) — *Tunable `0%` (Voice Only) to `30%`*
* **Auto-Generate Next Episode (JIT):** `ON` (Keeps 2 episodes ahead)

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
* **Import flow:** parse → episode preview (4.2.1) → confirm → generate.

---

## 8. Agent Working Rules
1. Shared types (`CanonicalBook`, episode plan, IPC) and the SQL schema change only in dedicated tasks.
2. Parser, sanitizer and slicer are pure Rust libraries with a command-line entry point, testable without the UI.
3. Test with public-domain or self-made books; never commit copyrighted ones.
4. Done means `cargo test`, `cargo clippy`, frontend tests and typecheck pass, plus "Done when".
5. **[HUMAN]** items need your ears or eyes. Agents must not tick them.
6. No network except local Ollama. Ask before adding a dependency; pin versions.

---

## 9. Sprint Plan
Usable for EPUB books after Sprint 3.

### Sprint 0: Voice & Speed Spike
- [ ] Kokoro via `sherpa-onnx` on Windows; time `int8` vs. full precision; render samples of each candidate voice.
- [ ] Run the FFmpeg command; build a test installer.
- **Done when:** audio renders faster than real time (ideally 3× or more); **[HUMAN]** you pick the voices. If it is too slow, stop and reconsider.

### Sprint 1: EPUB & Slicer (command line)
- [ ] EPUB → `CanonicalBook`; chapter detection; slicer; plan printed as a table.
- **Done when:** tests show no lost or repeated blocks, no cross-chapter parts beyond tiny merges, and no tiny tail; **[HUMAN]** cuts on 2 real books read well.
- **Parallel:** parser and slicer (against a fixture JSON).

### Sprint 2: Narration & Mixing (command line)
- [ ] Sanitizer, chunker, synthesis, mixer, tags, cover.
- **Done when:** one command makes a tagged MP3; **[HUMAN]** a full episode is pleasant on earbuds.
- **Parallel:** sanitizer, mixer.

### Sprint 3: App (first usable version)
- [ ] Database, bookshelf, import with episode preview and editing, queue, player, resume, speed, sleep timer.
- **Done when:** closing mid-render and reopening recovers cleanly; position survives restart.
- **Parallel:** database and queue, preview UI, player.

### Sprint 4: PDF
- [ ] Columns, headers, hyphenation, bookmarks, scanned-page and equation handling.
- **Done when:** fixtures pass; **[HUMAN]** one novel and one textbook PDF are listenable.

### Sprint 5: Export, Covers & Settings
- [ ] Generate whole book, export season, episode covers, settings page, pronunciation list.
- **Done when:** **[HUMAN]** files play in order on your phone.

### Sprint 6: Ollama (optional)
- [ ] Mood, titles, recaps, cut-point assist.
- **Done when:** with Ollama off or returning bad JSON, nothing breaks; **[HUMAN]** recaps are accurate.

### Sprint 7: Release
- [ ] Licences screen (espeak-ng is GPL-3.0; review FFmpeg build and ambience licences), installer.
- **Done when:** a clean Windows PC goes from install to playing an episode unaided.
