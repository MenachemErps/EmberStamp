// Undo for review decisions: the bridge to app/src-tauri/src/services/undo.rs and `undo_decision` in commands/review.rs.
// Kept in its own file, like finder-api.ts and work-api.ts, so api.ts stays small. Types mirror the Rust structs (camelCase).

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { PhotoRecord } from "./types";

/** What an undo did. */
export interface UndoDone {
  /** The photos as they are now (one decision, or all of a "confirm all that agree"). */
  records: PhotoRecord[];
  /** A sentence saying what is back the way it was. */
  message: string;
  /** How many decisions can still be undone. */
  remaining: number;
}

/** Sent after a confirm, a typed date, "no date" or "confirm all that agree". */
export interface DecisionNotice {
  /** For example "Confirmed IMG_0042.jpg: 1998-07-15". */
  text: string;
  /** How many decisions can be undone now. */
  remaining: number;
}

export const undoApi = {
  /** Take back the most recent decision. Rejects with a sentence when there is nothing to undo or it cannot be done any more. */
  undo: () => invoke<UndoDone>("undo_decision"),
};

export const undoEvents = {
  decision: (cb: (n: DecisionNotice) => void): Promise<UnlistenFn> => listen<DecisionNotice>("decision-made", (e) => cb(e.payload)),
};
