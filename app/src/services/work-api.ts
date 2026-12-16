// Saved review work: the bridge to app/src-tauri/src/services/saved_work.rs. Kept in its own file, like finder-api.ts and
// crop-api.ts. Types mirror the Rust structs there (camelCase on both sides). It also holds the data backup
// (app/src-tauri/src/services/backup.rs), which belongs on the same Settings card.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/** What could be brought back onto the photos now in the list. */
export interface SavedWorkOffer {
  /** Photos with something to bring back. */
  total: number;
  /** Confirmed dates. */
  confirmed: number;
  /** Photos you left without a date. */
  skipped: number;
  /** Turns you gave photos by hand. */
  turned: number;
}

export interface WorkStatus {
  /** Remembering (and offering) is switched off. */
  off: boolean;
  /** Photos with a remembered decision. */
  saved: number;
}

/** What a backup made. */
export interface BackupDone {
  /** The folder that was made. */
  folder: string;
  /** How many files it holds. */
  files: number;
}

export const workApi = {
  status: () => invoke<WorkStatus>("work_status"),
  /** Switch remembering and offering off (true) or on (false). What was kept stays. */
  setOff: (off: boolean) => invoke<void>("work_set_off", { off }),
  /** After a folder is read: is there remembered work for these photos? null = no. */
  check: () => invoke<SavedWorkOffer | null>("work_check"),
  /** Bring it back (after you said yes). */
  restore: () => invoke<SavedWorkOffer>("work_restore"),
  /** Forget everything that was kept. */
  forget: () => invoke<void>("work_forget"),
  /** Copy everything RetroDate keeps into a new folder inside `dest`. */
  backup: (dest: string) => invoke<BackupDone>("backup_data", { dest }),
};

function on<T>(name: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(name, (e) => cb(e.payload));
}

export const workEvents = {
  /** A folder is about to be read. */
  scanStarted: (cb: () => void) => on<unknown>("scan-started", () => cb()),
  /** A folder has been read (`cancelled`: it was stopped early). */
  scanFinished: (cb: (f: { cancelled: boolean }) => void) => on<{ cancelled: boolean }>("scan-finished", cb),
};
