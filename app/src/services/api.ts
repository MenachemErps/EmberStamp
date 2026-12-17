// The only place that talks to the Rust side. Pages call these typed functions; nothing else
// imports @tauri-apps directly.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AiSettings, ExportOptions, ExportProgress, ExportSummary, LogInfo, MarksInfo, PhotoRecord, Preview, Rect,
  RotateSummary, ScanFinished, ScanProgress, Settings, SpotResult, StampSpot, StampViews, TeachFinished, TeachProgress,
  TeachStatus, TrainingInfo, TrainingSaveAll,
} from "./types";

/**
 * The file of the photo the window shows under number `id`, or null when it does not know. The app knows photos by number,
 * and reading a folder again replaces the whole list, so a change made a moment before (a date typed, a confirm, a turn)
 * could land on whatever other photo has that number by then. These calls send the file with the number, and the app only
 * makes the change if the number is still that file. The store sets this when it is made (it holds the list the window shows).
 */
let photoPath: (id: number) => string | null = () => null;
export function setPhotoPathResolver(resolve: (id: number) => string | null): void {
  photoPath = resolve;
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  testAi: (aiSettings?: AiSettings) => invoke<string>("test_ai", { aiSettings: aiSettings ?? null }),

  /** Where the log file is and how big it is. */
  logInfo: () => invoke<LogInfo>("log_info"),
  /** The last lines of the log (to show or copy). */
  logTail: (lines?: number) => invoke<string>("log_tail", { lines: lines ?? null }),
  clearLog: () => invoke<void>("clear_log"),
  openLogFolder: () => invoke<void>("open_log_folder"),
  /** How many boxes you marked and dates you confirmed have been kept for teaching the app. */
  marksInfo: () => invoke<MarksInfo>("marks_info"),

  /** What is in the training-crops folder. */
  trainingInfo: () => invoke<TrainingInfo>("training_info"),
  /** Save the stamp crop of every photo confirmed so far. */
  trainingSaveAll: () => invoke<TrainingSaveAll>("training_save_all"),

  /** What the app can learn from, what it has been taught, and whether a run can start. */
  teachStatus: () => invoke<TeachStatus>("teach_status"),
  /** Teach the reader from the confirmed stamps, in the background (`thorough` = the longer run; `finish` = do not stop early when the test stamps stop improving). */
  teachStart: (thorough?: boolean, finish?: boolean) =>
    invoke<void>("teach_start", { thorough: thorough ?? false, finish: finish ?? false }),
  /** Stop the run; nothing is changed. */
  teachStop: () => invoke<void>("teach_stop"),
  /** Switch to a saved reader, or (null) back to the one built into the program. */
  teachUse: (id: string | null) => invoke<void>("teach_use", { id }),
  teachDelete: (id: string) => invoke<void>("teach_delete", { id }),
  /** Save a reader's files (for the repository) in a folder; says what was written. */
  teachExport: (id: string | null, folder: string) => invoke<string>("teach_export", { id, folder }),
  /** "Keep a picture of every stamp I confirm" on or off. */
  teachKeep: (on: boolean) => invoke<Settings>("teach_keep", { on }),
  teachAddFolder: (folder: string) => invoke<void>("teach_add_folder", { folder }),
  teachRemoveFolder: (folder: string) => invoke<void>("teach_remove_folder", { folder }),
  /** Read the photos still marked check or no stamp again with the reader in use; returns how many changed. */
  teachRereadUnsure: () => invoke<number>("teach_reread_unsure"),

  /** Remember the box you drew round a stamp as where this camera prints its date. */
  rememberSpot: (id: number, rect: Rect) => invoke<SpotResult>("remember_spot", { id, rect }),
  /** Work out that spot from the photos you have confirmed. */
  learnSpots: () => invoke<SpotResult>("learn_spots"),
  /** Replace the list of remembered spots (switch one off, delete one). */
  updateSpots: (spots: StampSpot[]) => invoke<Settings>("update_spots", { spots }),

  startScan: (folder: string, recursive: boolean) => invoke<number>("start_scan", { folder, recursive }),
  cancelScan: () => invoke<void>("cancel_scan"),
  getRecords: () => invoke<PhotoRecord[]>("get_records"),
  clearRecords: () => invoke<void>("clear_records"),

  photoPreview: (id: number, maxSide?: number) => invoke<Preview>("photo_preview", { id, maxSide: maxSide ?? null }),
  stampViews: (id: number) => invoke<StampViews>("stamp_views", { id }),
  readArea: (id: number, rect: Rect, rotation?: number) =>
    invoke<PhotoRecord>("read_area", { id, rect, rotation: rotation ?? null }),
  readCorner: (id: number, index: number) => invoke<PhotoRecord>("read_corner", { id, index }),
  /** Read a brightened copy of the stamp box (the box you give, else the current best box). Always waits for a check. */
  readEnhanced: (id: number, rect?: Rect) => invoke<PhotoRecord>("read_enhanced", { id, rect: rect ?? null }),
  aiRead: (id: number) => invoke<PhotoRecord>("ai_read", { id }),
  /** Type a date (null = leave the photo undated). Only applied if photo `id` is still the file the window shows. */
  setDate: (id: number, date: string | null) => invoke<PhotoRecord>("set_date", { id, date, expectedPath: photoPath(id) }),
  /** Accept the date as shown. Only applied if photo `id` is still the file the window shows. */
  confirm: (id: number) => invoke<PhotoRecord>("confirm", { id, expectedPath: photoPath(id) }),
  /** Confirm every photo whose date two or more neighbours back up; returns how many. */
  confirmAgreeing: () => invoke<number>("confirm_agreeing"),
  /** Read the unsure photos again with their confident neighbours' dates; returns how many improved. */
  rereadWithNeighbors: () => invoke<number>("reread_with_neighbors"),
  /** Turn a photo by hand. Only applied if photo `id` is still the file the window shows. */
  setRotation: (id: number, rotation: number) =>
    invoke<PhotoRecord>("set_rotation", { id, rotation, expectedPath: photoPath(id) }),
  /** Smart auto-rotate one photo. `useAi` defaults to "if an AI key is set and the setting allows". */
  autoRotate: (id: number, useAi?: boolean) => invoke<PhotoRecord>("auto_rotate", { id, useAi: useAi ?? null }),
  /** Auto-rotate every photo you have not turned yourself; says how each was decided. */
  autoRotateAll: (useAi?: boolean) => invoke<RotateSummary>("auto_rotate_all", { useAi: useAi ?? null }),

  exportPhotos: (options: ExportOptions, includeUnchecked: boolean) =>
    invoke<number>("export_photos", { options, includeUnchecked }),
  reveal: (path: string) => invoke<void>("reveal", { path }),

  pickFolder: async (title: string): Promise<string | null> => {
    const r = await open({ directory: true, multiple: false, title });
    return typeof r === "string" ? r : null;
  },
};

function on<T>(name: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(name, (e) => cb(e.payload));
}

export const events = {
  scanStarted: (cb: (total: number) => void) => on<number>("scan-started", cb),
  scanItem: (cb: (rec: PhotoRecord) => void) => on<PhotoRecord>("scan-item", cb),
  scanProgress: (cb: (p: ScanProgress) => void) => on<ScanProgress>("scan-progress", cb),
  scanFinished: (cb: (f: ScanFinished) => void) => on<ScanFinished>("scan-finished", cb),
  exportProgress: (cb: (p: ExportProgress) => void) => on<ExportProgress>("export-progress", cb),
  exportFinished: (cb: (s: ExportSummary) => void) => on<ExportSummary>("export-finished", cb),
  /** A training crop could not be saved (the date itself was saved). */
  trainingError: (cb: (message: string) => void) => on<string>("training-error", cb),
  /** Teaching the reader: where it is now, and how it ended. */
  teachProgress: (cb: (p: TeachProgress) => void) => on<TeachProgress>("teach-progress", cb),
  teachFinished: (cb: (f: TeachFinished) => void) => on<TeachFinished>("teach-finished", cb),
};

/** Turn whatever Tauri threw into a readable message. */
export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  try {
    return JSON.stringify(e);
  } catch {
    return String(e);
  }
}
