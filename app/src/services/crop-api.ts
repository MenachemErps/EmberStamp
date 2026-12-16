// The crops that are waiting for a look: the bridge to app/src-tauri/src/services/training.rs. Kept in its own file,
// like finder-api.ts. Types mirror the Rust structs there (camelCase on both sides).

import { invoke } from "@tauri-apps/api/core";

/** One crop waiting for a look: its picture and what the app thinks it says. */
export interface PendingCrop {
  /** Where the picture is in the teaching folder (`crops/<name>.png`); how the calls below name it. */
  image: string;
  /** The photo it was cut from. */
  name: string;
  /** What the app thinks the stamp says, without the `?`. Editable before it is accepted. */
  text: string;
  /** The date you confirmed (`YYYY-MM-DD`). */
  date: string;
  how: string;
  /** Why the app was not sure, in plain words. */
  why: string;
  /** The picture as a `data:` URL (empty when the file is missing). */
  dataUrl: string;
}

export interface PendingCrops {
  /** How many are waiting in all. */
  total: number;
  /** The first few, with their pictures. */
  items: PendingCrop[];
}

export const cropApi = {
  pending: (limit?: number) => invoke<PendingCrops>("crops_pending", { limit: limit ?? 30 }),
  /** "Looks right": `text` goes into training as the stamp's label. Refused if it is not three groups of digits. */
  accept: (image: string, text: string) => invoke<void>("crops_accept", { image, text }),
  /** "Wrong spot": the crop, its row and an unsure box are deleted. */
  remove: (image: string) => invoke<void>("crops_remove", { image }),
};
