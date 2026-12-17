// The stamp finder's side of the bridge to Rust (app/src-tauri/src/services/finder_teach.rs). It is the same kind of
// file as api.ts - the only other place that imports @tauri-apps - and is kept apart so the finder can be read and
// reviewed on its own. Types mirror the Rust structs there (camelCase on both sides).

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

/** One finder the app has saved (taught by you, or loaded from a file). */
export interface FinderInfo {
  id: string;
  /** Seconds since 1970. */
  created: number;
  parent: string;
  photosTrained: number;
  photosHeld: number;
  map50Before: number;
  map50After: number;
  recallBefore: number;
  recallAfter: number;
  note: string;
  active: boolean;
  /** The next run can carry on from this finder (its weights were kept). */
  canContinue: boolean;
}

export interface FinderBoxCounts {
  rows: number;
  trusted: number;
  marked: number;
  train: number;
  held: number;
  folders: number;
}

export interface FinderStatus {
  /** What the finder built into the program is called. */
  builtInName: string;
  hasBuiltIn: boolean;
  /** The saved finder in use (null = the built-in one). */
  active: string | null;
  /** The next run would carry on from the finder in use (rather than start from the built-in one). */
  canContinue: boolean;
  counts: FinderBoxCounts;
  /** Why a run cannot start yet (null = it can). */
  ready: string | null;
  running: boolean;
  /** Where a run in progress is - for a window that came back to Settings part-way through. */
  progress: FinderProgress | null;
  /** How the last run ended, until it is dismissed - for a window that was not looking when it finished. */
  lastFinished: FinderFinished | null;
  finders: FinderInfo[];
}

export interface FinderProgress {
  /** "check" | "prepare" | "baseline" | "train" | "final" | "export" */
  stage: string;
  step: number;
  steps: number;
  map50: number;
  best: number;
  etaSec: number;
  message: string;
  /**
   * How well the finder you have scores on the tuning photos before any teaching, between 0 and 1. null = the script has
   * not said (yet, or it could not): 0 is a real score and is not the same as not knowing.
   */
  baseMap50: number | null;
  /** How many tuning photos there are (0 until the script has said). */
  heldN: number;
  /** [round, score on the tuning photos after it, between 0 and 1], for the chart. */
  history: Array<[number, number]>;
  /** This run was started to go on to its last round even when the score stops improving: the choice it was STARTED with, sent with every update. */
  noEarlyStop: boolean;
}

export interface FinderFinished {
  ok: boolean;
  cancelled: boolean;
  error: string | null;
  improved: boolean;
  switched: boolean;
  reason: string;
  finderId: string | null;
  /** The finder in use before this run (null = the built-in one), for Undo. */
  previous: string | null;
  photosTrained: number;
  photosHeld: number;
  map50Before: number;
  map50After: number;
  recallBefore: number;
  recallAfter: number;
  /** Boxes per photo that are not on a stamp, at the program's own settings (0 when the script could not count them). */
  extraBefore: number;
  extraAfter: number;
  /** The new finder was not clearly better, but it can still be used: "Use it anyway". */
  canKeepAnyway: boolean;
  minutes: number;
}

export const finderApi = {
  /** What is in use, what has been taught, and whether a run can start. */
  status: () => invoke<FinderStatus>("finder_status"),
  /** Teach the finder on your confirmed photos, in the background (`fromOriginal` = start again from the built-in one; `noEarlyStop` = keep going to the last round even when the score stops improving). */
  start: (fromOriginal?: boolean, noEarlyStop?: boolean) =>
    invoke<void>("finder_start", { fromOriginal: fromOriginal ?? false, noEarlyStop: noEarlyStop ?? false }),
  /** Stop the run; nothing is changed. */
  stop: () => invoke<void>("finder_stop"),
  /** The result of the last run has been shown; forget it. */
  dismiss: () => invoke<void>("finder_dismiss"),
  /** Switch to a saved finder, or (null) back to the one built into the program. */
  use: (id: string | null) => invoke<void>("finder_use", { id }),
  remove: (id: string) => invoke<void>("finder_delete", { id }),
  /** Use a finder file you already have. It is tried first; returns the id it was saved under. */
  importFile: (path: string) => invoke<string>("finder_import", { path }),
  /** Save a finder as finder.onnx in a folder (for the repository); says what was written. */
  exportFinder: (id: string | null, folder: string) => invoke<string>("finder_export", { id, folder }),
  /** "Use it anyway": save the finder the last run made, although it was not clearly better, and switch to it. Returns its id. */
  keepAnyway: () => invoke<string>("finder_keep_anyway"),

  pickFile: async (title: string): Promise<string | null> => {
    const r = await open({ directory: false, multiple: false, title, filters: [{ name: "Stamp finder (ONNX)", extensions: ["onnx"] }] });
    return typeof r === "string" ? r : null;
  },
};

function on<T>(name: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(name, (e) => cb(e.payload));
}

export const finderEvents = {
  /** Teaching the finder: where it is now, and how it ended. */
  progress: (cb: (p: FinderProgress) => void) => on<FinderProgress>("finder-progress", cb),
  finished: (cb: (f: FinderFinished) => void) => on<FinderFinished>("finder-finished", cb),
};
