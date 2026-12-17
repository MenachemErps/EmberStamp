// TypeScript mirrors of the Rust types that cross the bridge (camelCase on both sides).
// Keep in step with crates/ember-core/src/model.rs and app/src-tauri/src/{state.rs,services/*}.

export interface Rect { x: number; y: number; w: number; h: number }

export type Corner =
  | "bottom-right" | "bottom-left" | "top-left" | "top-right"
  | "left-bottom" | "left-top" | "right-top" | "right-bottom" | "custom";

export interface SearchWindow { corner: Corner; rect: Rect; rotation: number }

export type EngineStatus = "ok" | "check" | "no_stamp";

export interface Reading {
  text: string;
  date: string | null;
  order: string | null;
  alternatives: string[];
  confidence: number;
  strength: number;
  corner: Corner;
  stamp: Rect;
  rotation: number;
}

export interface Analysis {
  width: number;
  height: number;
  printRect: Rect;
  windows: SearchWindow[];
  best: Reading | null;
  candidates: Reading[];
  status: EngineStatus;
  elapsedMs: number;
}

export interface AiReading {
  provider: string;
  model: string;
  strip: number | null;
  corner: Corner | null;
  text: string | null;
  date: string | null;
  raw: string;
  error: string | null;
}

export type DateSource = "none" | "stamp" | "ai" | "stamp_ai" | "manual";
export type ReviewStatus = "pending" | "ok" | "check" | "no_stamp" | "confirmed" | "skipped" | "error";
/** Who decided which way up the photo goes. ("stamp" is an old value: the date stamp no longer turns a photo.) */
export type RotationSource = "none" | "manual" | "stamp" | "ai";

export interface PhotoRecord {
  id: number;
  path: string;
  name: string;
  analysis: Analysis | null;
  ai: AiReading | null;
  date: string | null;
  source: DateSource;
  status: ReviewStatus;
  rotation: number;
  rotationBy: RotationSource;
  exportedTo: string | null;
  error: string | null;
  /** The brightened variant's name when this photo's date came only from a brightened copy of the stamp. */
  enhanced?: string | null;
  /** How many neighbouring photos independently say the same date. */
  support: number;
  /** For a photo with no readable date between two that agree: the date they share (only a suggestion). */
  suggested: string | null;
  /** The date is the day/month swap of the reader's first choice, taken because the neighbours have it. */
  swapped: boolean;
  /** The neighbours' dates helped read this photo. Such a date always waits for a check. */
  hinted: boolean;
  /** Why there is no date, when the reader saw one outside the years you set. */
  note: string | null;
  /** Why this photo is waiting for you, in the engine's own words (the sentence the log's verdict line has). Only a "check" photo has one. */
  why?: string | null;
}

export type DateOrder = "auto" | "mdy" | "dmy" | "ymd";

/** What to do with remembered stamp spots. */
export type SpotMode = "off" | "prefer" | "only";
/** How hard a remembered spot is read. */
export type SpotEffort = "normal" | "hard" | "max";

/** Where a camera prints its date: a box on the upright print, as fractions of it. */
export interface StampSpot {
  name: string;
  enabled: boolean;
  x: number;
  y: number;
  w: number;
  h: number;
  aspect: number;
  /** How many photos it was learned from (0 = marked by hand). */
  samples: number;
}

/** The optional brightened read for faint stamps: off, or tried when the normal read can't finish. */
export type EnhanceMode = "off" | "fallback";

export interface EngineOptions {
  windowLength: number;
  windowDepth: number;
  digitHeight: number;
  minYear: number;
  maxYear: number;
  dateOrder: DateOrder;
  acceptConfidence: number;
  printLayout: boolean;
  spotMode: SpotMode;
  spotEffort: SpotEffort;
  /** Kept by the app in its own file; the settings screen never changes it by saving settings. */
  spots: StampSpot[];
  enhance: EnhanceMode;
}

export type Naming = "keep" | "date_prefix";

/** How a photo's turn is saved: auto = PNG turned in the picture itself, JPEG gets a tag. */
export type RotationSave = "auto" | "pixels" | "tag";

export interface ExportOptions {
  outputDir: string | null;
  inPlace: boolean;
  naming: Naming;
  writeExif: boolean;
  setFileTime: boolean;
  yearFolders: boolean;
  rotationSave: RotationSave;
}

export type AiProvider = "gemini" | "openrouter";
export type AiMode = "off" | "when_unsure" | "always";

export interface AiSettings {
  provider: AiProvider;
  mode: AiMode;
  geminiModel: string;
  openrouterModel: string;
  geminiKey: string;
  openrouterKey: string;
  rememberKeys: boolean;
  maxCalls: number;
  /** Photos sent to the AI together in one request while a folder is read (1-30). */
  batchSize: number;
  trustAi: boolean;
  /** Auto-rotate may show the AI a small copy of the WHOLE photo (the only feature that does). Without it auto-rotate does nothing. */
  rotateWithAi: boolean;
}

export interface Appearance { theme: "system" | "light" | "dark"; seed: string }

/** How much the app writes to its log file. */
export type LogLevel = "off" | "basic" | "detailed";

/** Saving the stamp of every photo you confirm, with its date, for teaching the reader. Off by default. */
export interface TrainingSettings { enabled: boolean; folder: string | null }

export interface Settings {
  engine: EngineOptions;
  export: ExportOptions;
  ai: AiSettings;
  appearance: Appearance;
  lastFolder: string | null;
  recursive: boolean;
  logLevel: LogLevel;
  training: TrainingSettings;
  /** Use the photos next to one to firm up its date. Nothing it does ever accepts a date without you. */
  neighbors: boolean;
}

/** The settings as they are now, and a sentence saying what just happened. */
export interface SpotResult { settings: Settings; message: string }

/** Where the log file is and how big it is. */
export interface LogInfo { path: string | null; bytes: number }

/** How much teaching data (boxes you marked, dates you confirmed) has been kept. */
export interface MarksInfo { path: string; marks: number; dates: number }

/** What is in the training-crops folder: rows in labels.csv, and how many have a ? (left out until checked). */
export interface TrainingInfo { enabled: boolean; folder: string | null; rows: number; unsure: number }

/** What "Save all confirmed now" did. */
export interface TrainingSaveAll { saved: number; unsure: number; withoutStamp: number; failed: number; message: string }

/** What the teaching folders hold (counted without opening the pictures). */
export interface TeachCounts {
  usable: number;
  train: number;
  held: number;
  unchecked: number;
  leftOut: number;
  folders: number;
  problems: string[];
}

/** One reader the app has taught itself. */
export interface ReaderInfo {
  id: string;
  /** Seconds since 1970. */
  created: number;
  parent: string;
  stampsTrained: number;
  stampsHeld: number;
  heldBefore: number;
  heldAfter: number;
  fixed: number;
  broken: number;
  steps: number;
  minutes: number;
  passed: boolean;
  reason: string;
  active: boolean;
}

export interface TeachStatus {
  /** "Keep a picture of every stamp I confirm" is on. */
  enabled: boolean;
  folder: string | null;
  defaultFolder: string;
  extraFolders: string[];
  counts: TeachCounts;
  lastTotal: number;
  newSinceLast: number;
  /** Why a run cannot start yet (null = it can). */
  ready: string | null;
  running: boolean;
  /** The saved reader in use (null = the one built into the program). */
  active: string | null;
  builtInChanged: boolean;
  hasBuiltIn: boolean;
  readers: ReaderInfo[];
}

export interface TeachProgress {
  /** "prepare" | "baseline" | "train" | "final" */
  stage: string;
  step: number;
  steps: number;
  attempt: number;
  attempts: number;
  loss: number;
  heldStart: number;
  heldNow: number;
  heldBest: number;
  heldN: number;
  etaSec: number;
  /** [step, share of the test stamps read right] at each test. */
  history: Array<[number, number]>;
  message: string;
  /** This run was started to go on to its last step even when the test stamps stop improving: the choice it was STARTED with, sent with every update. */
  noEarlyStop: boolean;
}

export interface TeachFinished {
  ok: boolean;
  cancelled: boolean;
  error: string | null;
  improved: boolean;
  switched: boolean;
  reason: string;
  readerId: string | null;
  /** The reader in use before this run (null = the built-in one), for Undo. */
  previous: string | null;
  heldN: number;
  before: number;
  after: number;
  fixed: number;
  broken: number;
  stampsTrained: number;
  stampsHeld: number;
  minutes: number;
  steps: number;
  leftOut: number;
}

export interface Preview { dataUrl: string; width: number; height: number }

export interface CropView { label: string; corner: Corner | null; rotation: number; rect: Rect; dataUrl: string }

export interface StampViews { stamp: CropView | null; corners: CropView[] }

export interface ScanProgress { done: number; total: number; aiCalls: number }
export interface ScanFinished { done: number; total: number; cancelled: boolean }

/** What "auto-rotate all" did. The date stamp plays no part in it: only the AI looking at the picture turns a photo. */
export interface RotateSummary {
  /** Photos whose turn changed. */
  changed: number;
  /** Photos the AI was sure about that were already the right way up. */
  alreadyRight: number;
  /** Photos the AI was not sure about: left as they were. */
  unsure: number;
  /** Photos the AI could not be asked about, or answered nonsense for: left as they were. */
  aiFailed: number;
  /** Photos not asked because the AI call limit was reached: left as they were. */
  notAsked: number;
  /** The first thing that went wrong with the AI, if anything did. */
  firstError: string | null;
}

export interface ExportResult { source: string; target: string | null; exifWritten: boolean; note: string | null; error: string | null }
export interface ExportProgress { done: number; total: number; current: string }
export interface ExportSummary { written: number; failed: number; withNotes: number; outputDir: string | null; results: ExportResult[] }
