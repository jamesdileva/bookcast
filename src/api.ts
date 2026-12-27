import { invoke as tauriInvoke, convertFileSrc } from "@tauri-apps/api/core";

export function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return tauriInvoke<T>(cmd, args);
}

export function assetUrl(path: string): string {
  return convertFileSrc(path);
}

// --- DTOs mirroring the Rust backend (camelCase serde) ---

export interface BookRow {
  id: string;
  title: string;
  author: string | null;
  sourcePath: string;
  coverPath: string | null;
  moodPreset: string;
  narratorVoice: string;
  hostVoice: string;
  ambienceVolume: number;
  fileHash: string | null;
  targetMinutes: number | null;
  planConfirmed: boolean;
  recapsEnabled: boolean;
  createdAt: number;
}

export interface BookSummary extends BookRow {
  episodesTotal: number;
  episodesReady: number;
  episodesCompleted: number;
}

export interface EpisodeRow {
  id: string;
  bookId: string;
  episodeNumber: number;
  title: string;
  chapterIndex: number;
  startBlock: number;
  endBlock: number;
  recapText: string | null;
  rawText: string;
  wordCount: number;
  durationSeconds: number | null;
  audioPath: string | null;
  status: string; // pending | generating | ready | error
  playbackPositionSec: number;
  playbackBlock: number | null;
  isCompleted: boolean;
  renderHash: string | null;
  errorMessage: string | null;
}

export interface PreviewEpisode {
  index: number;
  episodeNumber: number;
  title: string;
  chapterIndex: number;
  startBlock: number;
  endBlock: number;
  wordCount: number;
  minutes: number;
  part: [number, number] | null;
  relaxed: boolean;
  excluded: boolean;
  firstSentence: string;
  lastSentence: string;
}

export interface PreviewDto {
  bookId: string;
  title: string;
  author: string | null;
  totalWords: number;
  planConfirmed: boolean;
  episodes: PreviewEpisode[];
}

export type ImportResult =
  | { kind: "preview"; preview: PreviewDto }
  | { kind: "duplicate"; bookId: string };

export interface PronPair {
  find: string;
  say: string;
}

export interface SettingsDto {
  modelDir: string | null;
  modelDirSource: "setting" | "env" | "auto" | null;
  ffmpegPath: string;
  threads: number;
  targetMinutes: number;
  ambiencePath: string | null;
  defaultNarratorVoice: string;
  defaultHostVoice: string;
  defaultAmbienceVolume: number;
  pronunciationPairs: PronPair[];
  ollamaEnabled: boolean;
  ollamaUrl: string;
  ollamaModel: string;
  autoRecaps: boolean;
}

export interface OllamaStatusDto {
  connected: boolean;
  models: string[];
  error: string | null;
}

export interface AssistReport {
  preview: PreviewDto;
  changed: boolean;
  checked: number;
  note: string;
}

export const MOODS: { id: string; label: string }[] = [
  { id: "neutral_warm", label: "Neutral Warm" },
  { id: "horror_dark", label: "Horror Dark" },
  { id: "adventure_pulse", label: "Adventure Pulse" },
  { id: "scifi_synth", label: "Sci-Fi Synth" },
  { id: "mystery_noir", label: "Mystery Noir" },
  { id: "study_lofi", label: "Study Lofi" },
];

export interface ExportReport {
  dir: string;
  exported: string[];
  skipped: number[];
}

export interface VoiceDto {
  name: string;
  sid: number;
  favorite: boolean;
}

export const api = {
  listBooks: () => invoke<BookSummary[]>("list_books"),
  importBook: (path: string) => invoke<ImportResult>("import_book", { path }),
  getPreview: (bookId: string) => invoke<PreviewDto>("get_preview", { bookId }),
  reparseBook: (bookId: string) => invoke<PreviewDto>("reparse_book", { bookId }),
  previewMoveCut: (bookId: string, index: number, newEndBlock: number) =>
    invoke<PreviewDto>("preview_move_cut", { bookId, index, newEndBlock }),
  previewMerge: (bookId: string, index: number) =>
    invoke<PreviewDto>("preview_merge", { bookId, index }),
  previewSplit: (bookId: string, index: number, atBlock: number) =>
    invoke<PreviewDto>("preview_split", { bookId, index, atBlock }),
  previewRename: (bookId: string, index: number, title: string) =>
    invoke<PreviewDto>("preview_rename", { bookId, index, title }),
  previewExclude: (bookId: string, index: number, excluded: boolean) =>
    invoke<PreviewDto>("preview_exclude", { bookId, index, excluded }),
  confirmPlan: (bookId: string) => invoke<EpisodeRow[]>("confirm_plan", { bookId }),
  listEpisodes: (bookId: string) => invoke<EpisodeRow[]>("list_episodes", { bookId }),
  deleteBook: (bookId: string) => invoke<void>("delete_book", { bookId }),
  savePosition: (episodeId: string, seconds: number) =>
    invoke<void>("save_position", { episodeId, seconds }),
  markCompleted: (episodeId: string, completed: boolean) =>
    invoke<void>("mark_completed", { episodeId, completed }),
  enqueueEpisode: (episodeId: string) =>
    invoke<number>("enqueue_episode", { episodeId }),
  enqueueBook: (bookId: string) => invoke<number>("enqueue_book", { bookId }),
  getSettings: () => invoke<SettingsDto>("get_settings"),
  setSetting: (key: string, value: string) =>
    invoke<void>("set_setting", { key, value }),
  setBookVoices: (
    bookId: string,
    narrator: string,
    host: string | null,
    ambienceVolume: number | null,
  ) => invoke<BookRow>("set_book_voices", { bookId, narrator, host, ambienceVolume }),
  voices: () => invoke<VoiceDto[]>("voices"),
  exportBook: (bookId: string, outDir: string) =>
    invoke<ExportReport>("export_book", { bookId, outDir }),
  ollamaModels: (url?: string) =>
    invoke<OllamaStatusDto>("ollama_models", { url: url ?? null }),
  assistCuts: (bookId: string) => invoke<AssistReport>("assist_cuts", { bookId }),
  updateBookOptions: (bookId: string, mood: string | null, recapsEnabled: boolean | null) =>
    invoke<BookRow>("update_book_options", { bookId, mood, recapsEnabled }),
};
