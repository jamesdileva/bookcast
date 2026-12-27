import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  assetUrl,
  MOODS,
  type BookSummary,
  type EpisodeRow,
  type OllamaStatusDto,
  type PreviewDto,
  type SettingsDto,
  type VoiceDto,
} from "./api";

function fmtTime(sec: number): string {
  if (!isFinite(sec) || sec < 0) sec = 0;
  const m = Math.floor(sec / 60);
  const s = Math.floor(sec % 60);
  return `${m}:${s.toString().padStart(2, "0")}`;
}

function fmtMin(sec: number | null | undefined): string {
  if (sec == null) return "~9m";
  return `${Math.round(sec / 60)}m`;
}

const MOOD_GRADIENTS: Record<string, string> = {
  neutral_warm: "from-amber-700 to-stone-700",
  horror_dark: "from-purple-950 to-black",
  adventure_pulse: "from-emerald-800 to-teal-950",
  scifi_synth: "from-indigo-900 to-slate-950",
  mystery_noir: "from-slate-800 to-neutral-950",
  study_lofi: "from-orange-800 to-amber-950",
};

type SleepMode = { kind: "off" } | { kind: "minutes"; n: number } | { kind: "episode" };

export default function App() {
  const [books, setBooks] = useState<BookSummary[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [preview, setPreview] = useState<PreviewDto | null>(null);
  const [editingPlan, setEditingPlan] = useState(false);
  const [episodes, setEpisodes] = useState<EpisodeRow[]>([]);
  const [voices, setVoices] = useState<VoiceDto[]>([]);
  const [settings, setSettings] = useState<SettingsDto | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reparsePrompt, setReparsePrompt] = useState<{
    bookId: string;
    title: string;
    fromDuplicate: boolean;
  } | null>(null);

  const [playing, setPlaying] = useState<EpisodeRow | null>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const [isPlaying, setIsPlaying] = useState(false);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [speed, setSpeed] = useState(1);
  const [sleep, setSleep] = useState<SleepMode>({ kind: "off" });
  const lastSaveRef = useRef(0);

  const selectedBook = books.find((b) => b.id === selectedId) ?? null;

  const showError = useCallback((e: unknown) => {
    setError(e instanceof Error ? e.message : String(e));
  }, []);

  useEffect(() => {
    if (!error) return;
    const t = setTimeout(() => setError(null), 8000);
    return () => clearTimeout(t);
  }, [error]);

  const refreshBooks = useCallback(async () => {
    try {
      setBooks(await api.listBooks());
    } catch (e) {
      showError(e);
    }
  }, [showError]);

  const refreshEpisodes = useCallback(
    async (bookId: string) => {
      try {
        setEpisodes(await api.listEpisodes(bookId));
      } catch (e) {
        showError(e);
      }
    },
    [showError],
  );

  useEffect(() => {
    void refreshBooks();
    void api
      .voices()
      .then(setVoices)
      .catch(showError);
    void api
      .getSettings()
      .then(setSettings)
      .catch(showError);
    let unlisten: (() => void) | undefined;
    void listen<{ episodeId: string; status: string }>("episode://status", (event) => {
      void refreshBooks();
      setSelectedId((current) => {
        if (current) void refreshEpisodes(current);
        return current;
      });
      void event;
    }).then((u) => (unlisten = u));
    let unlistenBook: (() => void) | undefined;
    void listen<string>("book://updated", (event) => {
      void refreshBooks();
      setSelectedId((current) => {
        if (current && current === event.payload) void refreshEpisodes(current);
        return current;
      });
    }).then((u) => (unlistenBook = u));
    return () => {
      unlisten?.();
      unlistenBook?.();
    };
  }, [refreshBooks, refreshEpisodes, showError]);

  const selectBook = useCallback(
    async (bookId: string) => {
      setSelectedId(bookId);
      setPlaying(null);
      setIsPlaying(false);
      try {
        const p = await api.getPreview(bookId);
        setPreview(p);
        setEditingPlan(!p.planConfirmed);
        await refreshEpisodes(bookId);
      } catch (e) {
        showError(e);
      }
    },
    [refreshEpisodes, showError],
  );

  const importBook = useCallback(async () => {
    try {
      const picked = await open({
        multiple: false,
        filters: [{ name: "Book (EPUB/PDF)", extensions: ["epub", "pdf"] }],
      });
      if (!picked || Array.isArray(picked)) return;
      setBusy(true);
      const before = books;
      const result = await api.importBook(picked);
      const refreshed = await api.listBooks();
      setBooks(refreshed);
      if (result.kind === "duplicate") {
        const existing = refreshed.find((b) => b.id === result.bookId) ?? before.find((b) => b.id === result.bookId);
        setReparsePrompt({
          bookId: result.bookId,
          title: existing?.title ?? "This book",
          fromDuplicate: true,
        });
      } else {
        setPreview(result.preview);
        setSelectedId(result.preview.bookId);
        setEditingPlan(true);
        setEpisodes([]);
      }
    } catch (e) {
      showError(e);
    } finally {
      setBusy(false);
    }
  }, [books, refreshBooks, showError]);

  const reparseBook = useCallback(
    async (bookId: string) => {
      try {
        setBusy(true);
        setReparsePrompt(null);
        const p = await api.reparseBook(bookId);
        setPlaying(null);
        setIsPlaying(false);
        setPreview(p);
        setSelectedId(bookId);
        setEditingPlan(true);
        setEpisodes([]);
        await refreshBooks();
      } catch (e) {
        showError(e);
      } finally {
        setBusy(false);
      }
    },
    [refreshBooks, showError],
  );

  const confirmPlan = useCallback(async () => {
    if (!preview) return;
    try {
      setBusy(true);
      const eps = await api.confirmPlan(preview.bookId);
      setEpisodes(eps);
      setEditingPlan(false);
      setPreview({ ...preview, planConfirmed: true });
      await refreshBooks();
    } catch (e) {
      showError(e);
    } finally {
      setBusy(false);
    }
  }, [preview, refreshBooks, showError]);

  const playEpisode = useCallback(
    async (ep: EpisodeRow) => {
      setPlaying(ep);
      setCurrentTime(0);
      // JIT (§1 principle 3): render this + next two ahead of playback.
      try {
        await api.enqueueEpisode(ep.id);
      } catch (e) {
        showError(e);
      }
    },
    [showError],
  );

  const savePosition = useCallback(
    async (sec: number, force = false) => {
      if (!playing) return;
      const now = Date.now();
      if (!force && now - lastSaveRef.current < 5000) return;
      lastSaveRef.current = now;
      try {
        await api.savePosition(playing.id, sec);
      } catch {
        /* best-effort */
      }
    },
    [playing],
  );

  // Audio wiring: src, resume position, speed.
  useEffect(() => {
    const audio = audioRef.current;
    if (!audio || !playing?.audioPath) return;
    audio.src = assetUrl(playing.audioPath);
    audio.playbackRate = speed;
    const onMeta = () => {
      setDuration(audio.duration || 0);
      if (playing.playbackPositionSec > 0 && playing.playbackPositionSec < audio.duration - 2) {
        audio.currentTime = playing.playbackPositionSec;
      }
      void audio.play().catch(() => setIsPlaying(false));
      setIsPlaying(true);
    };
    audio.addEventListener("loadedmetadata", onMeta, { once: true });
    return () => audio.removeEventListener("loadedmetadata", onMeta);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [playing?.id]);

  useEffect(() => {
    if (audioRef.current) audioRef.current.playbackRate = speed;
  }, [speed]);

  // Sleep timer (wall-clock minutes).
  useEffect(() => {
    if (sleep.kind !== "minutes") return;
    const t = setTimeout(() => {
      audioRef.current?.pause();
      setIsPlaying(false);
      setSleep({ kind: "off" });
    }, sleep.n * 60_000);
    return () => clearTimeout(t);
  }, [sleep]);

  const onEnded = useCallback(async () => {
    if (!playing) return;
    setIsPlaying(false);
    try {
      await api.markCompleted(playing.id, true);
      await api.savePosition(playing.id, 0);
    } catch {
      /* best-effort */
    }
    if (sleep.kind === "episode") {
      setSleep({ kind: "off" });
      return;
    }
    const next = episodes.find((e) => e.episodeNumber === playing.episodeNumber + 1);
    if (next?.audioPath) {
      void playEpisode(next);
    }
    void refreshBooks();
    if (selectedId) void refreshEpisodes(selectedId);
  }, [episodes, playing, playEpisode, refreshBooks, refreshEpisodes, selectedId, sleep.kind]);

  const togglePlay = useCallback(async () => {
    const audio = audioRef.current;
    if (!audio || !playing) return;
    if (audio.paused) {
      await audio.play().catch(() => undefined);
      setIsPlaying(true);
    } else {
      audio.pause();
      setIsPlaying(false);
      await savePosition(audio.currentTime, true);
    }
  }, [playing, savePosition]);

  const seekBy = (delta: number) => {
    const audio = audioRef.current;
    if (!audio) return;
    audio.currentTime = Math.min(
      Math.max(0, audio.currentTime + delta),
      (audio.duration || 0) - 0.1,
    );
  };

  return (
    <div className="flex h-full flex-col">
      {error && (
        <div
          className="absolute top-3 left-1/2 z-50 max-w-xl -translate-x-1/2 cursor-pointer rounded-lg bg-red-900/95 px-4 py-2 text-sm text-red-100 shadow-xl"
          onClick={() => setError(null)}
        >
          {error}
        </div>
      )}

      {reparsePrompt && (
        <div className="fixed inset-0 z-40 flex items-center justify-center bg-black/60 p-4">
          <div className="w-full max-w-md rounded-xl border border-slate-700 bg-slate-900 p-5 shadow-2xl">
            <h2 className="text-base font-semibold text-slate-100">
              {reparsePrompt.fromDuplicate ? "Already in your library" : "Re-parse book"}
            </h2>
            <p className="mt-2 text-sm text-slate-300">
              {reparsePrompt.fromDuplicate
                ? `“${reparsePrompt.title}” is already imported. Re-parse it from the stored source file with the current parser?`
                : `Re-parse “${reparsePrompt.title}” from the stored source file with the current parser?`}
            </p>
            <p className="mt-2 text-xs text-amber-300/90">
              Existing episodes and rendered audio for this book will be removed. Voices and
              audio settings are kept.
            </p>
            <div className="mt-4 flex flex-wrap justify-end gap-2">
              <button
                className="rounded-md bg-slate-800 px-3 py-1.5 text-sm hover:bg-slate-700"
                onClick={() => setReparsePrompt(null)}
              >
                Cancel
              </button>
              {reparsePrompt.fromDuplicate && (
                <button
                  className="rounded-md bg-slate-800 px-3 py-1.5 text-sm hover:bg-slate-700"
                  onClick={() => {
                    const id = reparsePrompt.bookId;
                    setReparsePrompt(null);
                    void selectBook(id);
                  }}
                >
                  Open existing
                </button>
              )}
              <button
                disabled={busy}
                className="rounded-md bg-amber-500 px-3 py-1.5 text-sm font-medium text-slate-950 hover:bg-amber-400 disabled:opacity-50"
                onClick={() => void reparseBook(reparsePrompt.bookId)}
              >
                Re-parse
              </button>
            </div>
          </div>
        </div>
      )}

      <div className="flex min-h-0 flex-1">
        {/* Bookshelf */}
        <aside className="flex w-72 shrink-0 flex-col border-r border-slate-800 bg-slate-900/60">
          <div className="flex items-center justify-between p-3">
            <h1 className="text-sm font-semibold tracking-wide text-amber-400">LORECAST</h1>
            <button
              className="rounded-md bg-slate-800 px-2 py-1 text-xs text-slate-200 hover:bg-slate-700"
              onClick={() => setShowSettings(true)}
            >
              ⚙ Settings
            </button>
          </div>
          <button
            disabled={busy}
            onClick={() => void importBook()}
            className="mx-3 mb-3 rounded-lg bg-amber-500 px-3 py-2 text-sm font-medium text-slate-950 hover:bg-amber-400 disabled:opacity-50"
          >
            {busy ? "Working…" : "+ Import EPUB / PDF"}
          </button>
          <div className="min-h-0 flex-1 space-y-2 overflow-y-auto px-3 pb-3">
            {books.length === 0 && (
              <p className="text-xs text-slate-500">
                No books yet. Import an EPUB to plan episodes, preview cuts, and render
                narration locally.
              </p>
            )}
            {books.map((b) => (
              <button
                key={b.id}
                onClick={() => void selectBook(b.id)}
                className={`flex w-full items-center gap-3 rounded-lg border p-2 text-left transition ${
                  b.id === selectedId
                    ? "border-amber-500/60 bg-slate-800"
                    : "border-slate-800 bg-slate-900 hover:border-slate-700"
                }`}
              >
                <div
                  className={`flex h-12 w-12 shrink-0 items-center justify-center rounded bg-gradient-to-br text-lg font-bold text-white/90 ${MOOD_GRADIENTS[b.moodPreset] ?? MOOD_GRADIENTS.neutral_warm}`}
                >
                  {b.title.slice(0, 1).toUpperCase()}
                </div>
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm font-medium text-slate-100">{b.title}</div>
                  <div className="truncate text-xs text-slate-400">{b.author ?? ""}</div>
                  <div className="mt-1 h-1.5 overflow-hidden rounded bg-slate-800">
                    <div
                      className="h-full bg-amber-500"
                      style={{
                        width: `${
                          b.episodesTotal > 0
                            ? Math.round((b.episodesCompleted / b.episodesTotal) * 100)
                            : 0
                        }%`,
                      }}
                    />
                  </div>
                  <div className="mt-0.5 text-[11px] text-slate-500">
                    {b.planConfirmed
                      ? `${b.episodesReady}/${b.episodesTotal} rendered · ${b.episodesCompleted} done`
                      : "preview pending"}
                  </div>
                </div>
              </button>
            ))}
          </div>
        </aside>

        {/* Center pane */}
        <main className="flex min-w-0 flex-1 flex-col">
          {!selectedBook && !preview ? (
            <div className="flex flex-1 items-center justify-center p-8 text-center">
              <div>
                <p className="text-lg text-slate-300">Your podcast studio is empty.</p>
                <p className="mt-1 text-sm text-slate-500">
                  Import an EPUB (left) to see the episode preview — cut review lives there.
                </p>
              </div>
            </div>
          ) : editingPlan && preview ? (
            <PreviewEditor
              preview={preview}
              busy={busy}
              onChanged={setPreview}
              onConfirm={() => void confirmPlan()}
              onError={showError}
            />
          ) : (
            selectedBook && (
              <EpisodeList
                book={selectedBook}
                episodes={episodes}
                voices={voices}
                playingId={playing?.id ?? null}
                onPlay={(ep) => void playEpisode(ep)}
                onGenerateWhole={async () => {
                  try {
                    await api.enqueueBook(selectedBook.id);
                  } catch (e) {
                    showError(e);
                  }
                }}
                onEditPlan={async () => {
                  try {
                    setPreview(await api.getPreview(selectedBook.id));
                    setEditingPlan(true);
                  } catch (e) {
                    showError(e);
                  }
                }}
                onReparse={() =>
                  setReparsePrompt({
                    bookId: selectedBook.id,
                    title: selectedBook.title,
                    fromDuplicate: false,
                  })
                }
                onBookChanged={async (updated) => {
                  setBooks((bs) => bs.map((b) => (b.id === updated.id ? { ...b, ...updated } : b)));
                }}
                onError={showError}
                onDelete={async () => {
                  try {
                    await api.deleteBook(selectedBook.id);
                    setSelectedId(null);
                    setPreview(null);
                    setEpisodes([]);
                    setPlaying(null);
                    await refreshBooks();
                  } catch (e) {
                    showError(e);
                  }
                }}
              />
            )
          )}
        </main>
      </div>

      {/* Player bar */}
      <footer className="shrink-0 border-t border-slate-800 bg-slate-900/80 px-4 py-3">
        <audio
          ref={audioRef}
          onTimeUpdate={(e) => {
            const t = e.currentTarget.currentTime;
            setCurrentTime(t);
            void savePosition(t);
          }}
          onPlay={() => setIsPlaying(true)}
          onPause={() => setIsPlaying(false)}
          onEnded={() => void onEnded()}
          onLoadedMetadata={(e) => setDuration(e.currentTarget.duration || 0)}
          preload="metadata"
        />
        {playing ? (
          <div className="flex items-center gap-3">
            <div className="w-56 shrink-0 truncate">
              <div className="truncate text-sm font-medium">
                Ep {playing.episodeNumber}. {playing.title}
              </div>
              <div className="text-xs text-slate-400">
                {fmtTime(currentTime)} / {fmtTime(duration)}
              </div>
            </div>
            <button className="rounded-md bg-slate-800 px-2 py-1 text-sm hover:bg-slate-700" onClick={() => seekBy(-15)}>
              −15s
            </button>
            <button
              className="h-10 w-10 rounded-full bg-amber-500 text-lg text-slate-950 hover:bg-amber-400"
              onClick={() => void togglePlay()}
            >
              {isPlaying ? "❚❚" : "▶"}
            </button>
            <button className="rounded-md bg-slate-800 px-2 py-1 text-sm hover:bg-slate-700" onClick={() => seekBy(30)}>
              +30s
            </button>
            <input
              type="range"
              className="min-w-0 flex-1"
              min={0}
              max={duration || 0}
              step={0.1}
              value={currentTime}
              onChange={(e) => {
                const v = Number(e.target.value);
                if (audioRef.current) audioRef.current.currentTime = v;
                setCurrentTime(v);
              }}
            />
            <select
              className="rounded-md bg-slate-800 px-2 py-1 text-sm"
              value={speed}
              onChange={(e) => setSpeed(Number(e.target.value))}
              title="Playback speed"
            >
              {[0.75, 1, 1.25, 1.5, 2, 2.5].map((s) => (
                <option key={s} value={s}>
                  {s}×
                </option>
              ))}
            </select>
            <select
              className="rounded-md bg-slate-800 px-2 py-1 text-sm"
              value={sleep.kind === "minutes" ? String(sleep.n) : sleep.kind}
              onChange={(e) => {
                const v = e.target.value;
                if (v === "off") setSleep({ kind: "off" });
                else if (v === "episode") setSleep({ kind: "episode" });
                else setSleep({ kind: "minutes", n: Number(v) });
              }}
              title="Sleep timer"
            >
              <option value="off">Sleep: off</option>
              <option value="15">15m</option>
              <option value="30">30m</option>
              <option value="episode">End of episode</option>
            </select>
          </div>
        ) : (
          <p className="text-center text-xs text-slate-500">
            Pick a rendered episode to play — position, speed, and sleep timer live here.
          </p>
        )}
      </footer>

      {showSettings && settings && (
        <SettingsPanel
          settings={settings}
          voices={voices}
          onClose={() => setShowSettings(false)}
          onSaved={async () => {
            try {
              setSettings(await api.getSettings());
            } catch (e) {
              showError(e);
            }
          }}
          onError={showError}
        />
      )}
    </div>
  );
}

function Badge({ status }: { status: string }) {
  const styles: Record<string, string> = {
    ready: "bg-emerald-900 text-emerald-200",
    generating: "bg-amber-900 text-amber-200",
    pending: "bg-slate-800 text-slate-300",
    error: "bg-red-900 text-red-200",
  };
  return (
    <span className={`rounded px-1.5 py-0.5 text-[11px] font-medium ${styles[status] ?? styles.pending}`}>
      {status}
    </span>
  );
}

function VoiceSelect({
  label,
  value,
  voices,
  onChange,
}: {
  label: string;
  value: string;
  voices: VoiceDto[];
  onChange: (name: string) => void;
}) {
  const favorites = voices.filter((v) => v.favorite);
  const rest = voices.filter((v) => !v.favorite);
  return (
    <label className="flex items-center gap-2 text-xs text-slate-400">
      {label}
      <select
        className="rounded-md bg-slate-800 px-2 py-1 text-sm text-slate-100"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      >
        <optgroup label="Favorites">
          {favorites.map((v) => (
            <option key={v.sid} value={v.name}>
              {v.name} (sid {v.sid})
            </option>
          ))}
        </optgroup>
        <optgroup label="All English voices">
          {rest.map((v) => (
            <option key={v.sid} value={v.name}>
              {v.name} (sid {v.sid})
            </option>
          ))}
        </optgroup>
      </select>
    </label>
  );
}

function EpisodeList({
  book,
  episodes,
  voices,
  playingId,
  onPlay,
  onGenerateWhole,
  onEditPlan,
  onReparse,
  onBookChanged,
  onDelete,
  onError,
}: {
  book: BookSummary;
  episodes: EpisodeRow[];
  voices: VoiceDto[];
  playingId: string | null;
  onPlay: (ep: EpisodeRow) => void;
  onGenerateWhole: () => void;
  onEditPlan: () => void;
  onReparse: () => void;
  onBookChanged: (b: BookSummary) => void;
  onDelete: () => void;
  onError: (e: unknown) => void;
}) {
  const [exportMsg, setExportMsg] = useState<string | null>(null);

  const doExport = async () => {
    try {
      const picked = await open({ directory: true, multiple: false });
      if (typeof picked !== "string") return;
      const r = await api.exportBook(book.id, picked);
      setExportMsg(
        `Exported ${r.exported.length} MP3 file(s) to ${r.dir}${
          r.skipped.length > 0
            ? ` — skipped ${r.skipped.length} not-yet-rendered episode(s): ${r.skipped.join(", ")}`
            : ""
        }`,
      );
    } catch (e) {
      onError(e);
    }
  };

  const saveVoices = async (narrator: string, host: string, volume: number) => {
    try {
      const updated = await api.setBookVoices(book.id, narrator, host, volume);
      onBookChanged({ ...book, ...updated });
    } catch (e) {
      onError(e);
    }
  };

  const saveOptions = async (mood: string | null, recapsEnabled: boolean | null) => {
    try {
      const updated = await api.updateBookOptions(book.id, mood, recapsEnabled);
      onBookChanged({ ...book, ...updated });
    } catch (e) {
      onError(e);
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className={`bg-gradient-to-r p-4 ${MOOD_GRADIENTS[book.moodPreset] ?? MOOD_GRADIENTS.neutral_warm}`}>
        <h2 className="text-xl font-semibold text-white">{book.title}</h2>
        <p className="text-sm text-white/70">{book.author ?? ""}</p>
        <div className="mt-3 flex flex-wrap items-center gap-3 rounded-lg bg-black/30 p-3">
          <VoiceSelect
            label="Narrator"
            value={book.narratorVoice}
            voices={voices}
            onChange={(name) => void saveVoices(name, book.hostVoice, book.ambienceVolume)}
          />
          <VoiceSelect
            label="Host"
            value={book.hostVoice}
            voices={voices}
            onChange={(name) => void saveVoices(book.narratorVoice, name, book.ambienceVolume)}
          />
          <label className="flex items-center gap-2 text-xs text-slate-300">
            Ambience {Math.round(book.ambienceVolume * 100)}%
            <input
              type="range"
              min={0}
              max={0.3}
              step={0.01}
              value={book.ambienceVolume}
              onChange={(e) =>
                void saveVoices(book.narratorVoice, book.hostVoice, Number(e.target.value))
              }
            />
          </label>
          <label className="flex items-center gap-2 text-xs text-slate-300">
            Mood
            <select
              className="rounded-md bg-slate-800 px-2 py-1 text-sm text-slate-100"
              value={book.moodPreset}
              onChange={(e) => void saveOptions(e.target.value, null)}
              title="Ambience mood for cover art (set by Ollama / keywords; override here)"
            >
              {MOODS.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label}
                </option>
              ))}
              {!MOODS.some((m) => m.id === book.moodPreset) && (
                <option value={book.moodPreset}>{book.moodPreset}</option>
              )}
            </select>
          </label>
          <label
            className="flex items-center gap-1.5 text-xs text-slate-300"
            title="Host reads a two-sentence “Previously on…” recap generated from the previous episode (requires Ollama; skipped cleanly when offline)"
          >
            <input
              type="checkbox"
              checked={book.recapsEnabled}
              onChange={(e) => void saveOptions(null, e.target.checked)}
            />
            Recaps
          </label>
          <div className="ml-auto flex gap-2">
            <button
              className="rounded-md bg-slate-900/70 px-3 py-1.5 text-sm hover:bg-slate-800"
              onClick={onEditPlan}
            >
              Edit plan
            </button>
            <button
              className="rounded-md bg-amber-500 px-3 py-1.5 text-sm font-medium text-slate-950 hover:bg-amber-400"
              onClick={onGenerateWhole}
            >
              Generate whole book
            </button>
            <button
              className="rounded-md bg-emerald-600 px-3 py-1.5 text-sm font-medium text-white hover:bg-emerald-500"
              onClick={() => void doExport()}
            >
              Export season…
            </button>
            <button
              className="rounded-md bg-slate-900/70 px-3 py-1.5 text-sm hover:bg-slate-800"
              onClick={onReparse}
              title="Re-parse the stored source file with the current parser (fixes garbled text after parser updates)"
            >
              Re-parse
            </button>
            <button
              className="rounded-md bg-red-900/70 px-3 py-1.5 text-sm text-red-200 hover:bg-red-900"
              onClick={onDelete}
            >
              Remove book
            </button>
          </div>
        </div>
      </div>

      {exportMsg && (
        <div className="border-b border-emerald-900 bg-emerald-950/60 px-4 py-2 text-sm text-emerald-200">
          {exportMsg}
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        {episodes.length === 0 && (
          <p className="p-4 text-sm text-slate-400">
            No episodes confirmed yet — reopen the preview to confirm a plan.
          </p>
        )}
        <ul className="space-y-1.5">
          {episodes.map((ep) => (
            <li
              key={ep.id}
              className={`flex items-center gap-3 rounded-lg border px-3 py-2 ${
                playingId === ep.id ? "border-amber-500/60 bg-slate-800" : "border-slate-800 bg-slate-900/60"
              }`}
            >
              <span className="w-8 shrink-0 text-center text-sm font-semibold text-slate-400">
                {ep.episodeNumber}
              </span>
              <div className="min-w-0 flex-1">
                <div className="truncate text-sm font-medium">{ep.title}</div>
                <div className="text-xs text-slate-500">
                  {fmtMin(ep.durationSeconds)} · {ep.wordCount} words
                  {ep.isCompleted ? " · done" : ""}
                  {ep.playbackPositionSec > 0 && !ep.isCompleted
                    ? ` · resume ${fmtTime(ep.playbackPositionSec)}`
                    : ""}
                  {ep.status === "error" && ep.errorMessage ? ` · ${ep.errorMessage}` : ""}
                </div>
                {ep.recapText && (
                  <div className="mt-0.5 line-clamp-2 text-xs text-slate-400 italic">
                    <span className="text-amber-400/80 not-italic">Recap:</span> {ep.recapText}
                  </div>
                )}
              </div>
              <Badge status={ep.status} />
              {ep.audioPath && ep.status === "ready" ? (
                <>
                  <button
                    className="rounded-full bg-amber-500 px-3 py-1 text-sm text-slate-950 hover:bg-amber-400"
                    onClick={() => onPlay(ep)}
                  >
                    ▶ Play
                  </button>
                  <a
                    className="rounded-md bg-slate-800 px-2 py-1 text-xs hover:bg-slate-700"
                    href={assetUrl(ep.audioPath)}
                    download
                    title="Download this episode's MP3"
                  >
                    MP3
                  </a>
                </>
              ) : (
                <button
                  className="rounded-md bg-slate-800 px-2 py-1 text-xs hover:bg-slate-700 disabled:opacity-40"
                  disabled={ep.status === "generating"}
                  onClick={async () => {
                    try {
                      await api.enqueueEpisode(ep.id);
                    } catch (e) {
                      onError(e);
                    }
                  }}
                >
                  {ep.status === "generating" ? "Rendering…" : "Render"}
                </button>
              )}
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

function PreviewEditor({
  preview,
  busy,
  onChanged,
  onConfirm,
  onError,
}: {
  preview: PreviewDto;
  busy: boolean;
  onChanged: (p: PreviewDto) => void;
  onConfirm: () => void;
  onError: (e: unknown) => void;
}) {
  const [editingTitle, setEditingTitle] = useState<number | null>(null);
  const [dip, setDip] = useState("");
  const [assistBusy, setAssistBusy] = useState(false);
  const [assistNote, setAssistNote] = useState<string | null>(null);

  const call = async (fn: () => Promise<PreviewDto>) => {
    try {
      onChanged(await fn());
    } catch (e) {
      onError(e);
    }
  };

  const assistCuts = async () => {
    try {
      setAssistBusy(true);
      setAssistNote(null);
      const r = await api.assistCuts(preview.bookId);
      onChanged(r.preview);
      setAssistNote(r.note);
    } catch (e) {
      onError(e);
    } finally {
      setAssistBusy(false);
    }
  };

  const moveCut = (idx: number, delta: number, ep: PreviewDto["episodes"][number]) => {
    const next = preview.episodes[idx + 1];
    const hi = next ? next.startBlock - 1 : ep.endBlock + 50;
    const newEnd = Math.max(ep.startBlock, Math.min(hi, ep.endBlock + delta));
    if (newEnd === ep.endBlock) return;
    void call(() => api.previewMoveCut(preview.bookId, idx, newEnd));
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center justify-between border-b border-slate-800 p-4">
        <div>
          <h2 className="text-lg font-semibold">Episode preview — {preview.title}</h2>
          <p className="text-xs text-slate-400">
            {preview.episodes.filter((e) => !e.excluded).length} episodes ·{" "}
            {Math.round(preview.totalWords / 155)} min total · check the cuts, then confirm.
            Nothing renders until you confirm.
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <button
            disabled={busy || assistBusy}
            onClick={() => void assistCuts()}
            className="rounded-lg bg-slate-800 px-3 py-2 text-sm text-slate-200 hover:bg-slate-700 disabled:opacity-50"
            title="Ask Ollama to pick the most natural nearby break for each cut (optional; fails gracefully when offline)"
          >
            {assistBusy ? "Asking Ollama…" : "Assist cuts (Ollama)"}
          </button>
          <button
            disabled={busy}
            onClick={onConfirm}
            className="rounded-lg bg-amber-500 px-4 py-2 font-medium text-slate-950 hover:bg-amber-400 disabled:opacity-50"
          >
            Confirm plan
          </button>
        </div>
      </div>
      {assistNote && (
        <div className="border-b border-sky-900 bg-sky-950/50 px-4 py-2 text-xs text-sky-200">
          {assistNote}
        </div>
      )}
      <ol className="min-h-0 flex-1 space-y-2 overflow-y-auto p-3">
        {preview.episodes.map((ep) => (
          <li
            key={ep.index}
            className={`rounded-lg border p-3 ${
              ep.excluded
                ? "border-slate-800 bg-slate-950/60 opacity-50"
                : "border-slate-800 bg-slate-900/70"
            }`}
          >
            <div className="flex flex-wrap items-center gap-2">
              <span className="w-8 text-center text-sm font-bold text-slate-400">
                {ep.episodeNumber}
              </span>
              {editingTitle === ep.index ? (
                <input
                  autoFocus
                  className="rounded bg-slate-800 px-2 py-1 text-sm"
                  value={dip}
                  onChange={(e) => setDip(e.target.value)}
                  onBlur={() => {
                    setEditingTitle(null);
                    if (dip.trim() && dip !== ep.title) {
                      void call(() => api.previewRename(preview.bookId, ep.index, dip.trim()));
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") (e.target as HTMLInputElement).blur();
                  }}
                />
              ) : (
                <button
                  className="text-left text-sm font-medium hover:text-amber-300"
                  title="Click to rename"
                  onClick={() => {
                    setDip(ep.title);
                    setEditingTitle(ep.index);
                  }}
                >
                  {ep.title}
                </button>
              )}
              <span className="text-xs text-slate-500">
                Ch {ep.chapterIndex + 1} · {ep.wordCount}w · ~{ep.minutes.toFixed(1)}m
              </span>
              {ep.relaxed && (
                <span
                  className="rounded bg-amber-900 px-1.5 py-0.5 text-[11px] text-amber-200"
                  title="Outside the 0.65–1.35× target band"
                >
                  relaxed *
                </span>
              )}
              <span className="ml-auto flex items-center gap-1 text-xs">
                <span className="text-slate-500">cut</span>
                {([-10, -1, 1, 10] as const).map((d) => (
                  <button
                    key={d}
                    className="rounded bg-slate-800 px-1.5 py-0.5 hover:bg-slate-700 disabled:opacity-30"
                    disabled={ep.index >= preview.episodes.length - 1}
                    onClick={() => moveCut(ep.index, d, ep)}
                  >
                    {d > 0 ? `+${d}` : d}
                  </button>
                ))}
                <button
                  className="rounded bg-slate-800 px-1.5 py-0.5 hover:bg-slate-700"
                  onClick={() =>
                    void call(() =>
                      api.previewSplit(
                        preview.bookId,
                        ep.index,
                        ep.startBlock + Math.floor((ep.endBlock - ep.startBlock + 1) / 2),
                      ),
                    )
                  }
                  title="Split at middle paragraph"
                >
                  Split
                </button>
                <button
                  className="rounded bg-slate-800 px-1.5 py-0.5 hover:bg-slate-700 disabled:opacity-30"
                  disabled={ep.index >= preview.episodes.length - 1}
                  onClick={() => void call(() => api.previewMerge(preview.bookId, ep.index))}
                >
                  Merge next
                </button>
                <label className="ml-1 flex items-center gap-1 text-slate-400">
                  <input
                    type="checkbox"
                    checked={ep.excluded}
                    onChange={(e) =>
                      void call(() =>
                        api.previewExclude(preview.bookId, ep.index, e.target.checked),
                      )
                    }
                  />
                  skip
                </label>
              </span>
            </div>
            <p className="mt-1.5 line-clamp-2 text-xs text-slate-400">
              <span className="text-slate-500">starts:</span> “{ep.firstSentence}”
            </p>
            <p className="line-clamp-2 text-xs text-slate-500">
              <span>ends:</span> “{ep.lastSentence}”
            </p>
          </li>
        ))}
      </ol>
    </div>
  );
}

function SettingsPanel({
  settings,
  voices,
  onClose,
  onSaved,
  onError,
}: {
  settings: SettingsDto;
  voices: VoiceDto[];
  onClose: () => void;
  onSaved: () => void;
  onError: (e: unknown) => void;
}) {
  const [draft, setDraft] = useState(settings);
  const [pronText, setPronText] = useState(
    () => settings.pronunciationPairs.map((p) => `${p.find} = ${p.say}`).join("\n"),
  );
  const [ollama, setOllama] = useState<OllamaStatusDto | null>(null);
  const [checking, setChecking] = useState(false);
  const checkOllama = async (url?: string) => {
    try {
      setChecking(true);
      setOllama(await api.ollamaModels(url ?? draft.ollamaUrl));
    } catch (e) {
      onError(e);
    } finally {
      setChecking(false);
    }
  };
  useEffect(() => {
    void checkOllama(settings.ollamaUrl);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const browseModelDir = async () => {
    try {
      const picked = await open({ directory: true, multiple: false });
      if (typeof picked === "string") setDraft({ ...draft, modelDir: picked });
    } catch (e) {
      onError(e);
    }
  };
  const browseAmbience = async () => {
    try {
      const picked = await open({
        multiple: false,
        filters: [{ name: "Ambience audio", extensions: ["ogg", "wav", "mp3"] }],
      });
      if (typeof picked === "string") setDraft({ ...draft, ambiencePath: picked });
    } catch (e) {
      onError(e);
    }
  };
  const save = async () => {
    try {
      await api.setSetting("model_dir", draft.modelDir ?? "");
      await api.setSetting("ffmpeg_path", draft.ffmpegPath);
      await api.setSetting("threads", String(draft.threads));
      await api.setSetting("target_minutes", String(draft.targetMinutes));
      await api.setSetting("ambience_path", draft.ambiencePath ?? "");
      await api.setSetting("default_narrator_voice", draft.defaultNarratorVoice);
      await api.setSetting("default_host_voice", draft.defaultHostVoice);
      await api.setSetting("default_ambience_volume", String(draft.defaultAmbienceVolume));
      const pairs = pronText
        .split("\n")
        .map((l) => l.trim())
        .filter(Boolean)
        .map((l) => {
          const eq = l.indexOf("=");
          return eq > 0
            ? { find: l.slice(0, eq).trim(), say: l.slice(eq + 1).trim() }
            : null;
        })
        .filter((p): p is { find: string; say: string } => p !== null && p.say.length > 0);
      await api.setSetting("pronunciation_pairs", JSON.stringify(pairs));
      await api.setSetting("ollama_enabled", draft.ollamaEnabled ? "1" : "0");
      await api.setSetting("ollama_url", draft.ollamaUrl);
      await api.setSetting("ollama_model", draft.ollamaModel);
      await api.setSetting("auto_recaps", draft.autoRecaps ? "1" : "0");
      onSaved();
      onClose();
    } catch (e) {
      onError(e);
    }
  };
  const field = (
    label: string,
    value: string,
    onChange: (v: string) => void,
    hint?: string,
  ) => (
    <label className="block">
      <span className="mb-1 block text-xs font-medium text-slate-300">{label}</span>
      <input
        className="w-full rounded-md bg-slate-800 px-2 py-1.5 text-sm"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
      {hint && <span className="mt-0.5 block text-[11px] text-slate-500">{hint}</span>}
    </label>
  );
  return (
    <div className="absolute inset-0 z-40 flex items-center justify-center bg-black/60" onClick={onClose}>
      <div
        className="max-h-[90vh] w-full max-w-md space-y-3 overflow-y-auto rounded-xl bg-slate-900 p-5 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <h2 className="text-lg font-semibold">Settings</h2>
        <label className="block">
          <span className="mb-1 block text-xs font-medium text-slate-300">
            Kokoro model directory{" "}
            {settings.modelDirSource === "auto" && (
              <span className="rounded bg-emerald-900 px-1.5 py-0.5 text-[10px] text-emerald-200">
                auto-detected
              </span>
            )}
            {settings.modelDirSource === "env" && (
              <span className="rounded bg-sky-900 px-1.5 py-0.5 text-[10px] text-sky-200">
                from BOOKCAST_MODEL_DIR
              </span>
            )}
            {settings.modelDirSource === null && (
              <span className="rounded bg-red-900 px-1.5 py-0.5 text-[10px] text-red-200">
                not found
              </span>
            )}
          </span>
          <span className="flex gap-2">
            <input
              className="min-w-0 flex-1 rounded-md bg-slate-800 px-2 py-1.5 text-sm"
              value={draft.modelDir ?? ""}
              onChange={(e) => setDraft({ ...draft, modelDir: e.target.value || null })}
              placeholder="C:\path\to\kokoro-multi-lang-v1_0"
            />
            <button
              type="button"
              className="shrink-0 rounded-md bg-slate-800 px-3 py-1.5 text-sm hover:bg-slate-700"
              onClick={() => void browseModelDir()}
            >
              Browse…
            </button>
          </span>
          <span className="mt-0.5 block text-[11px] text-slate-500">
            {settings.modelDirSource === null
              ? "Download kokoro-multi-lang-v1_0 (fp32) from the sherpa-onnx tts-models release, extract it, then Browse to the folder. Folder must contain model.onnx, voices.bin, tokens.txt, lexicon-us-en.txt, espeak-ng-data/."
              : "Auto-detected from the repo/bundle layout — leave as-is, or Browse to pin a different copy."}
          </span>
        </label>
        {field("FFmpeg binary", draft.ffmpegPath, (v) => setDraft({ ...draft, ffmpegPath: v }))}
        {field("ONNX threads", String(draft.threads), (v) =>
          setDraft({ ...draft, threads: Number(v) || 6 }),
          "≈ half your logical cores (Trap 9).",
        )}
        {field("Episode length (minutes)", String(draft.targetMinutes), (v) =>
          setDraft({ ...draft, targetMinutes: Number(v) || 9 }),
          "Applies to newly imported books.",
        )}
        <label className="block">
          <span className="mb-1 block text-xs font-medium text-slate-300">
            Ambience loop file (.ogg/.wav)
          </span>
          <span className="flex gap-2">
            <input
              className="min-w-0 flex-1 rounded-md bg-slate-800 px-2 py-1.5 text-sm"
              value={draft.ambiencePath ?? ""}
              onChange={(e) => setDraft({ ...draft, ambiencePath: e.target.value || null })}
              placeholder="Optional — empty = voice only"
            />
            <button
              type="button"
              className="shrink-0 rounded-md bg-slate-800 px-3 py-1.5 text-sm hover:bg-slate-700"
              onClick={() => void browseAmbience()}
            >
              Browse…
            </button>
          </span>
          <span className="mt-0.5 block text-[11px] text-slate-500">
            Optional bed mixed at each book's volume. Empty = voice only.
          </span>
        </label>
        <VoiceSelect
          label="Default narrator"
          value={draft.defaultNarratorVoice}
          voices={voices}
          onChange={(name) => setDraft({ ...draft, defaultNarratorVoice: name })}
        />
        <VoiceSelect
          label="Default host"
          value={draft.defaultHostVoice}
          voices={voices}
          onChange={(name) => setDraft({ ...draft, defaultHostVoice: name })}
        />
        <label className="flex items-center gap-2 text-xs text-slate-400">
          Default ambience {Math.round(draft.defaultAmbienceVolume * 100)}%
          <input
            type="range"
            min={0}
            max={0.3}
            step={0.01}
            value={draft.defaultAmbienceVolume}
            onChange={(e) =>
              setDraft({ ...draft, defaultAmbienceVolume: Number(e.target.value) })
            }
          />
          <span className="text-slate-500">(new books)</span>
        </label>
        <label className="block">
          <span className="mb-1 block text-xs font-medium text-slate-300">
            Pronunciation list
          </span>
          <textarea
            className="w-full rounded-md bg-slate-800 px-2 py-1.5 font-mono text-sm"
            rows={4}
            value={pronText}
            onChange={(e) => setPronText(e.target.value)}
            placeholder={"Marta = Mar-tah\nZebulon = Zeb-yoo-lon"}
          />
          <span className="mt-0.5 block text-[11px] text-slate-500">
            One pair per line: find = say. Applied to every render (all books).
          </span>
        </label>
        <div className="space-y-2 rounded-lg border border-slate-800 bg-slate-950/50 p-3">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-slate-300">Ollama (optional, local)</span>
            {checking ? (
              <span className="rounded bg-slate-800 px-1.5 py-0.5 text-[10px] text-slate-300">
                checking…
              </span>
            ) : ollama?.connected ? (
              <span className="rounded bg-emerald-900 px-1.5 py-0.5 text-[10px] text-emerald-200">
                connected · {ollama.models.length} model{ollama.models.length === 1 ? "" : "s"}
              </span>
            ) : (
              <span
                className="rounded bg-red-900 px-1.5 py-0.5 text-[10px] text-red-200"
                title={ollama?.error ?? "not checked"}
              >
                offline
              </span>
            )}
          </div>
          <label className="flex items-center gap-2 text-xs text-slate-300">
            <input
              type="checkbox"
              checked={draft.ollamaEnabled}
              onChange={(e) => setDraft({ ...draft, ollamaEnabled: e.target.checked })}
            />
            Enable Ollama enhancements (mood, titles, recaps, cut assist)
          </label>
          <label className="block">
            <span className="mb-1 block text-xs text-slate-400">Server URL (localhost only)</span>
            <span className="flex gap-2">
              <input
                className="min-w-0 flex-1 rounded-md bg-slate-800 px-2 py-1.5 text-sm"
                value={draft.ollamaUrl}
                onChange={(e) => setDraft({ ...draft, ollamaUrl: e.target.value })}
                placeholder="http://localhost:11434"
              />
              <button
                type="button"
                className="shrink-0 rounded-md bg-slate-800 px-3 py-1.5 text-sm hover:bg-slate-700"
                onClick={() => void checkOllama(draft.ollamaUrl)}
              >
                Test
              </button>
            </span>
          </label>
          <label className="block">
            <span className="mb-1 block text-xs text-slate-400">Model</span>
            <select
              className="w-full rounded-md bg-slate-800 px-2 py-1.5 text-sm text-slate-100"
              value={draft.ollamaModel}
              onChange={(e) => setDraft({ ...draft, ollamaModel: e.target.value })}
            >
              <option value="">Auto (first installed)</option>
              {(ollama?.models ?? []).map((m) => (
                <option key={m} value={m}>
                  {m}
                </option>
              ))}
              {draft.ollamaModel && !(ollama?.models ?? []).includes(draft.ollamaModel) && (
                <option value={draft.ollamaModel}>{draft.ollamaModel} (not listed)</option>
              )}
            </select>
          </label>
          <label className="flex items-center gap-2 text-xs text-slate-300">
            <input
              type="checkbox"
              checked={draft.autoRecaps}
              onChange={(e) => setDraft({ ...draft, autoRecaps: e.target.checked })}
            />
            Auto-recap (“Previously on…”)
          </label>
          <span className="block text-[11px] text-slate-500">
            Everything degrades gracefully: with Ollama off or returning bad output, renders still
            use keyword moods, plan titles, and no recap.
          </span>
        </div>
        <div className="flex justify-end gap-2 pt-2">
          <button className="rounded-md bg-slate-800 px-3 py-1.5 text-sm" onClick={onClose}>
            Cancel
          </button>
          <button
            className="rounded-md bg-amber-500 px-3 py-1.5 text-sm font-medium text-slate-950"
            onClick={() => void save()}
          >
            Save
          </button>
        </div>
      </div>
    </div>
  );
}
