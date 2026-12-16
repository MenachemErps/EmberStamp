import { LitElement, css, html, nothing } from "lit";
import "../components/teach-card";
import "../components/finder-card";
import "../components/crop-check";
import "../components/work-card";
import { api, errorText } from "../services/api";
import type {
  AiMode, AiProvider, AiSettings, Appearance, DateOrder, EngineOptions, LogInfo, LogLevel, MarksInfo, Settings,
  SpotEffort, SpotMode, StampSpot, TrainingInfo, TrainingSettings,
} from "../services/types";
import { store } from "../state/store";
import { SEEDS } from "../theme/theme";
import { layout, typescale } from "../theme/shared-styles";

type Valued = HTMLElement & { value: string };
type Switchy = HTMLElement & { selected: boolean };

const NO_TRAINING: TrainingSettings = { enabled: false, folder: null };

/** The sections of the page, in order: the id the jump bar scrolls to, and its label. */
const SECTIONS: Array<[string, string]> = [
  ["reading", "Reading"],
  ["work", "Your work"],
  ["teaching", "Teaching"],
  ["ai", "AI helper"],
  ["look", "Appearance"],
  ["help", "Troubleshooting"],
];

/** Photos can only be from a year in this range (the same bounds the year fields accept). */
const YEAR_MIN = 1900;
const YEAR_MAX = 2100;

export class SettingsPage extends LitElement {
  static properties = {
    testing: { state: true },
    testResult: { state: true },
    spotBusy: { state: true },
    spotNote: { state: true },
    logInfo: { state: true },
    marksInfo: { state: true },
    logText: { state: true },
    logNote: { state: true },
    trainingInfo: { state: true },
    trainingBusy: { state: true },
    trainingNote: { state: true },
    yearNote: { state: true },
    showKey: { state: true },
  };
  declare testing: boolean;
  declare testResult: string | null;
  declare spotBusy: boolean;
  declare spotNote: string | null;
  declare logInfo: LogInfo | null;
  declare marksInfo: MarksInfo | null;
  declare logText: string;
  declare logNote: string | null;
  declare trainingInfo: TrainingInfo | null;
  declare trainingBusy: boolean;
  declare trainingNote: string | null;
  /** Why the last year typed was not taken (null = fine). */
  declare yearNote: string | null;
  /** The API key is shown as text instead of dots. */
  declare showKey: boolean;
  private unsub?: () => void;

  constructor() {
    super();
    this.testing = false;
    this.testResult = null;
    this.spotBusy = false;
    this.spotNote = null;
    this.logInfo = null;
    this.marksInfo = null;
    this.logText = "";
    this.logNote = null;
    this.trainingInfo = null;
    this.trainingBusy = false;
    this.trainingNote = null;
    this.yearNote = null;
    this.showKey = false;
  }
  connectedCallback() {
    super.connectedCallback();
    this.unsub = store.subscribe(() => this.requestUpdate());
    // Spots can change elsewhere (Review); show what the app has now.
    void api.getSettings().then((s) => store.applySettings(s)).catch(() => undefined);
    void this.refreshLog();
    void this.refreshTraining();
  }
  disconnectedCallback() {
    this.unsub?.();
    super.disconnectedCallback();
  }

  static styles = [
    typescale,
    layout,
    css`
      /* One column: the cards are different heights, so side by side they left big gaps and the
         page looked broken. A column is also easier to read top to bottom. */
      .sections { display: flex; flex-direction: column; gap: 16px; max-width: 820px; margin: 0 auto; padding-bottom: 40px; }
      .jump { display: flex; gap: 4px; flex-wrap: wrap; margin-left: -12px; }
      .section-head { padding: 20px 4px 0; }
      .steps { display: flex; flex-direction: column; gap: 10px; margin-top: 10px; }
      .step { display: flex; gap: 12px; align-items: flex-start; }
      .step .n {
        flex: none; width: 26px; height: 26px; border-radius: 50%; display: grid; place-items: center;
        background: var(--md-sys-color-primary); color: var(--md-sys-color-on-primary); font: 500 14px/1 var(--md-ref-typeface-plain);
      }
      .opt { display: flex; align-items: center; gap: 16px; padding: 14px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .opt:last-child { border-bottom: 0; }
      .opt .text { flex: 1; min-width: 0; }
      .opt md-slider { width: 220px; }
      .opt .val { min-width: 56px; text-align: right; font-variant-numeric: tabular-nums; }
      md-outlined-select { min-width: 260px; }
      md-outlined-text-field { width: 100%; }
      .swatches { display: flex; gap: 10px; flex-wrap: wrap; }
      .swatch {
        all: unset; cursor: pointer; width: 40px; height: 40px; border-radius: 50%;
        display: grid; place-items: center; outline-offset: 3px;
      }
      .swatch[aria-pressed="true"] { outline: 3px solid var(--md-sys-color-on-surface); }
      .swatch md-icon { color: #fff; }
      .seg { display: inline-flex; border: 1px solid var(--md-sys-color-outline); border-radius: 20px; overflow: hidden; }
      .seg button {
        all: unset; cursor: pointer; padding: 8px 16px; display: inline-flex; gap: 6px; align-items: center;
        font: 500 14px/20px var(--md-ref-typeface-plain); color: var(--md-sys-color-on-surface);
      }
      .seg button + button { border-left: 1px solid var(--md-sys-color-outline); }
      .seg button[aria-pressed="true"] { background: var(--md-sys-color-secondary-container); color: var(--md-sys-color-on-secondary-container); }
      .years { display: flex; gap: 12px; }
      .years md-outlined-text-field { width: 120px; }
      .stack { display: flex; flex-direction: column; gap: 12px; padding: 14px 0; }
      .ok { color: var(--md-sys-color-primary); }
      .bad { color: var(--md-sys-color-error); }
      h2 { margin: 0 0 4px; }
      .spot { display: flex; align-items: center; gap: 12px; padding: 10px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .spot .text { flex: 1; min-width: 0; }
      code { font: 12px/16px "Cascadia Mono", Consolas, monospace; word-break: break-all; }
      .logbox {
        width: 100%; height: 240px; box-sizing: border-box; margin-top: 8px; padding: 10px; resize: vertical;
        font: 12px/16px "Cascadia Mono", Consolas, monospace; border-radius: 12px;
        background: var(--md-sys-color-surface-container-highest); color: var(--md-sys-color-on-surface);
        border: 1px solid var(--md-sys-color-outline-variant);
      }
    `,
  ];

  private save(next: Settings) {
    void store.saveSettings(next);
  }
  private engine(patch: Partial<EngineOptions>) {
    const s = store.settings;
    if (s) this.save({ ...s, engine: { ...s.engine, ...patch } });
  }
  private ai(patch: Partial<AiSettings>) {
    const s = store.settings;
    if (s) this.save({ ...s, ai: { ...s.ai, ...patch } });
    this.testResult = null;
  }
  private look(patch: Partial<Appearance>) {
    const s = store.settings;
    if (s) this.save({ ...s, appearance: { ...s.appearance, ...patch } });
  }

  /** Scroll to one of the sections (the jump bar at the top). */
  private jump(id: string) {
    this.renderRoot.querySelector<HTMLElement>(`#${id}`)?.scrollIntoView({ behavior: "smooth", block: "start" });
  }

  /** A year typed in the "Years the photos can be from" boxes: taken only when it is a real year and "From" is not after "To". */
  private setYear(which: "minYear" | "maxYear", field: Valued) {
    const e = store.settings?.engine;
    if (!e) return;
    const n = Math.round(Number(field.value));
    const back = () => {
      field.value = String(e[which]);
    };
    if (!Number.isFinite(n) || n < YEAR_MIN || n > YEAR_MAX) {
      this.yearNote = `Choose a year between ${YEAR_MIN} and ${YEAR_MAX}.`;
      back();
      return;
    }
    const min = which === "minYear" ? n : e.minYear;
    const max = which === "maxYear" ? n : e.maxYear;
    if (min > max) {
      this.yearNote = "\u201cFrom\u201d cannot be after \u201cTo\u201d.";
      back();
      return;
    }
    this.yearNote = null;
    this.engine({ [which]: n } as Partial<EngineOptions>);
  }

  private async test() {
    const s = store.settings;
    if (!s) return;
    this.testing = true;
    this.testResult = null;
    try {
      const r = await api.testAi(s.ai);
      this.testResult = `\u2713 Working - the model replied \u201c${r.trim()}\u201d`;
    } catch (e) {
      this.testResult = `\u2717 ${errorText(e)}`;
    } finally {
      this.testing = false;
    }
  }

  private async learnSpots() {
    if (this.spotBusy) return;
    this.spotBusy = true;
    this.spotNote = null;
    try {
      const r = await api.learnSpots();
      store.applySettings(r.settings);
      this.spotNote = r.message;
    } catch (e) {
      this.spotNote = errorText(e);
    } finally {
      this.spotBusy = false;
    }
  }

  private async editSpots(next: StampSpot[]) {
    try {
      store.applySettings(await api.updateSpots(next));
    } catch (e) {
      store.fail(e);
    }
  }

  // ---- teaching, step 1: keep what you confirm (the pictures and boxes both teachers learn from)
  private async refreshTraining() {
    try {
      this.trainingInfo = await api.trainingInfo();
    } catch {
      /* a courtesy count; the card works without it */
    }
  }

  private async saveTraining(patch: Partial<TrainingSettings>) {
    const s = store.settings;
    if (!s) return;
    await store.saveSettings({ ...s, training: { ...(s.training ?? NO_TRAINING), ...patch } });
    void this.refreshTraining();
  }

  private async chooseTrainingFolder() {
    const f = await api.pickFolder("Choose a folder for the stamp pictures (labels.csv goes here)");
    if (f) await this.saveTraining({ folder: f });
  }

  /** The one switch. Turning it on with no folder chosen uses the app's own folder, so it is one click. */
  private async switchKeep(ev: Event) {
    const sw = ev.target as Switchy;
    const on = sw.selected;
    try {
      store.applySettings(await api.teachKeep(on));
      this.trainingNote = on ? "On. Every date you confirm now saves a small picture of its stamp." : null;
    } catch (e) {
      sw.selected = !on;
      this.trainingNote = errorText(e);
    }
    void this.refreshTraining();
  }

  private async saveAllTraining() {
    if (this.trainingBusy) return;
    this.trainingBusy = true;
    this.trainingNote = "Cutting out the stamp of every photo you have confirmed - this reads each scan again, so it takes a while\u2026";
    try {
      this.trainingNote = (await api.trainingSaveAll()).message;
    } catch (e) {
      this.trainingNote = errorText(e);
    } finally {
      this.trainingBusy = false;
      void this.refreshTraining();
    }
  }

  private renderCollect(s: Settings) {
    const t = s.training ?? NO_TRAINING;
    const info = this.trainingInfo;
    return html`<div class="card">
      <h2 class="title-large">1 \u00b7 Your confirmed stamps</h2>
      <div class="body-medium muted">
        Every date you confirm is a lesson. With this on, Emberstamp keeps a small picture of the stamp, the date you confirmed, and where on
        the photo the stamp was. Steps 2 and 3 learn from these. They stay on this PC, in <code>labels.csv</code> and <code>boxes.csv</code>,
        and your scans are only read.
      </div>
      <div class="opt">
        <div class="text">
          <div class="body-large">Keep a picture of every stamp I confirm</div>
          <div class="body-medium muted">Off by default. Runs in the background. A picture the app cannot be sure about (for example you typed a different date than the reader read, and did not draw the box) is held back until you look at it below.</div>
        </div>
        <md-switch ?selected=${t.enabled} @change=${(ev: Event) => void this.switchKeep(ev)}></md-switch>
      </div>
      <div class="opt">
        <div class="text">
          <div class="body-large">Saved in</div>
          <div class="body-medium muted">${t.folder ? html`<code>${t.folder}</code>` : "Not chosen yet - turning the switch on uses the app's own folder."}
            Rows already in its labels.csv (your older crops) are kept.</div>
        </div>
        <md-outlined-button @click=${() => void this.chooseTrainingFolder()}><md-icon slot="icon">folder_open</md-icon>Choose\u2026</md-outlined-button>
      </div>
      <div class="row" style="padding-top:12px">
        <md-outlined-button ?disabled=${!t.enabled || !t.folder || this.trainingBusy} @click=${() => void this.saveAllTraining()}
          title="For photos you confirmed before this was on and that are still open in the app - reads each of those scans again">
          <md-icon slot="icon">library_add</md-icon>Add the dates I already confirmed
        </md-outlined-button>
        ${t.folder ? html`<md-text-button @click=${() => void api.reveal(t.folder ?? "").catch((e) => store.fail(e))}>Open folder</md-text-button>` : nothing}
        ${this.trainingBusy ? html`<md-circular-progress indeterminate style="--md-circular-progress-size:24px"></md-circular-progress>` : nothing}
      </div>
      ${this.trainingNote ? html`<div class="body-medium" style="padding-top:8px">${this.trainingNote}</div>` : nothing}
      ${info && info.folder
        ? html`<div class="body-medium muted" style="padding-top:8px">${info.rows} stamp${info.rows === 1 ? "" : "s"} saved${info.unsure ? `; ${info.unsure} need a quick look before they are used to teach` : ""}.</div>`
        : nothing}
      ${info && info.folder && info.unsure > 0
        ? html`<crop-check .count=${info.unsure} @changed=${() => void this.refreshTraining()}></crop-check>`
        : nothing}
    </div>`;
  }

  // ---- troubleshooting
  private async refreshLog() {
    try {
      this.logInfo = await api.logInfo();
      this.marksInfo = await api.marksInfo();
    } catch {
      /* the numbers are a courtesy; the page works without them */
    }
  }

  private setLogLevel(level: LogLevel) {
    const s = store.settings;
    if (s) this.save({ ...s, logLevel: level });
    this.logNote = level === "off" ? "Logging is off." : "Logging is on. Scan or mark a few photos, then copy the log.";
    window.setTimeout(() => void this.refreshLog(), 500);
  }

  private async copyLog() {
    try {
      const text = await api.logTail(400);
      if (!text.trim()) {
        this.logNote = "The log is empty. Turn logging on, scan or mark a few photos, then try again.";
        return;
      }
      const lines = text.split("\n").length;
      try {
        await navigator.clipboard.writeText(text);
        this.logNote = `Copied the last ${lines} lines. Paste them into the chat.`;
      } catch {
        this.logText = text;
        this.logNote = "The clipboard is not available here - the text is below. Select it and copy it.";
      }
    } catch (e) {
      this.logNote = errorText(e);
    }
  }

  private async showLog() {
    try {
      if (this.logText) {
        this.logText = "";
        return;
      }
      this.logText = (await api.logTail(200)) || "(the log is empty)";
      this.logNote = null;
    } catch (e) {
      this.logNote = errorText(e);
    }
  }

  private async openLogFolder() {
    try {
      await api.openLogFolder();
    } catch (e) {
      this.logNote = errorText(e);
    }
  }

  private async clearLog() {
    try {
      await api.clearLog();
      this.logText = "";
      this.logNote = "The log was cleared.";
      await this.refreshLog();
    } catch (e) {
      this.logNote = errorText(e);
    }
  }

  private fmtBytes(n: number): string {
    if (n < 1024) return `${n} bytes`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
    return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  }

  // ---- building blocks
  private head(id: string, title: string, sub: string) {
    return html`<div class="section-head" id=${id}>
      <div class="headline-small">${title}</div>
      <div class="body-medium muted">${sub}</div>
    </div>`;
  }

  private slider(title: string, help: string, value: number, min: number, max: number, step: number, fmt: (v: number) => string, on: (v: number) => void) {
    return html`<div class="opt">
      <div class="text"><div class="body-large">${title}</div><div class="body-medium muted">${help}</div></div>
      <md-slider labeled min=${min} max=${max} step=${step} .value=${value} .valueLabel=${fmt(value)}
        @change=${(e: Event) => on(Number((e.target as Valued).value))}></md-slider>
      <span class="val body-large">${fmt(value)}</span>
    </div>`;
  }

  private toggle(title: string, help: string, value: boolean, on: (v: boolean) => void) {
    return html`<div class="opt">
      <div class="text"><div class="body-large">${title}</div><div class="body-medium muted">${help}</div></div>
      <md-switch ?selected=${value} @change=${(e: Event) => on((e.target as Switchy).selected)}></md-switch>
    </div>`;
  }

  private spotRow(sp: StampSpot, i: number, all: StampSpot[]) {
    const pc = (v: number) => `${(v * 100).toFixed(0)}%`;
    return html`<div class="spot">
      <div class="text">
        <div class="body-large">${sp.name || `Spot ${i + 1}`}</div>
        <div class="body-medium muted">
          ${pc(sp.w)} \u00d7 ${pc(sp.h)} box, ${pc(sp.x)} across and ${pc(sp.y)} down the upright print \u00b7
          ${sp.samples > 0 ? `learned from ${sp.samples} photos` : "marked by hand"}
        </div>
      </div>
      <md-switch ?selected=${sp.enabled} title="Use this spot"
        @change=${(ev: Event) => this.editSpots(all.map((s, j) => (j === i ? { ...s, enabled: (ev.target as Switchy).selected } : s)))}></md-switch>
      <md-icon-button title="Delete this spot" @click=${() => this.editSpots(all.filter((_, j) => j !== i))}><md-icon>delete</md-icon></md-icon-button>
    </div>`;
  }

  private renderTroubleshooting(s: Settings) {
    const li = this.logInfo;
    const mi = this.marksInfo;
    return html`<div class="card">
      <h2 class="title-large">Log</h2>
      <div class="body-medium muted">Turn logging on, scan or mark a few photos, then copy the log and send it to whoever is helping you. The log never contains your API keys.</div>
      <div class="opt">
        <div class="text">
          <div class="body-large">Logging</div>
          <div class="body-medium muted">Basic: one short block per photo - where it looked, what the finder and your spots saw, and why it ended as it did. Detailed: also every cut a spot is read in and the finder's boxes (slower).</div>
        </div>
        <md-outlined-select .value=${s.logLevel} @change=${(ev: Event) => this.setLogLevel((ev.target as Valued).value as LogLevel)}>
          <md-select-option value="off"><div slot="headline">Off</div></md-select-option>
          <md-select-option value="basic"><div slot="headline">Basic</div></md-select-option>
          <md-select-option value="detailed"><div slot="headline">Detailed (slower)</div></md-select-option>
        </md-outlined-select>
      </div>
      <div class="body-medium muted" style="padding:8px 0">
        ${li?.path ? html`Log file: <code>${li.path}</code> (${this.fmtBytes(li.bytes)})` : "No log file yet."}
      </div>
      <div class="row">
        <md-outlined-button @click=${() => this.copyLog()}><md-icon slot="icon">content_copy</md-icon>Copy recent log</md-outlined-button>
        <md-outlined-button @click=${() => this.showLog()}><md-icon slot="icon">article</md-icon>${this.logText ? "Hide log" : "Show recent log"}</md-outlined-button>
        <md-text-button @click=${() => this.openLogFolder()}>Open folder</md-text-button>
        <md-text-button @click=${() => this.clearLog()}>Clear</md-text-button>
      </div>
      ${this.logNote ? html`<div class="body-medium" style="padding-top:8px">${this.logNote}</div>` : nothing}
      ${this.logText ? html`<textarea class="logbox" readonly .value=${this.logText}></textarea>` : nothing}
      <div class="body-medium muted" style="padding-top:14px">
        Remembered about your work: ${mi ? `${mi.marks} stamp boxes you drew and ${mi.dates} dates you confirmed` : "not counted yet"}
        - only where on which scan, no pictures. It is what lets Emberstamp learn your stamp spots and tell a box you drew from one it found itself.
        ${mi ? html`<br /><code>${mi.path}</code>` : nothing}
      </div>
    </div>`;
  }

  render() {
    const s = store.settings;
    if (!s) return html``;
    const e = s.engine;
    const a = s.ai;
    const pct = (v: number) => `${Math.round(v * 100)}%`;
    const keyField = a.provider === "gemini" ? "geminiKey" : "openrouterKey";
    const modelField = a.provider === "gemini" ? "geminiModel" : "openrouterModel";
    const spots = e.spots ?? [];
    return html`<div class="page">
      <div class="page-header"><div class="grow"><div class="headline-medium">Settings</div>
        <div class="body-large muted">Changes are saved straight away.</div></div></div>
      <div class="sections">
        <div class="jump" role="navigation" aria-label="Jump to a section">
          ${SECTIONS.map(([id, label]) => html`<md-text-button @click=${() => this.jump(id)}>${label}</md-text-button>`)}
        </div>

        ${this.head("reading", "Reading", "Where Emberstamp looks for the date stamp on a print, and how it reads it.")}

        <div class="card">
          <h2 class="title-large">Stamp spots</h2>
          <div class="body-medium muted">A camera prints its date in the same spot on every photo. Tell the app where, and it reads that exact spot very hard before it looks anywhere else.</div>
          <div class="opt">
            <div class="text"><div class="body-large">Use my spots</div></div>
            <md-outlined-select .value=${e.spotMode} @change=${(ev: Event) => this.engine({ spotMode: (ev.target as Valued).value as SpotMode })}>
              <md-select-option value="prefer"><div slot="headline">My spots first, then everywhere</div></md-select-option>
              <md-select-option value="only"><div slot="headline">Only my spots</div></md-select-option>
              <md-select-option value="off"><div slot="headline">Ignore my spots</div></md-select-option>
            </md-outlined-select>
          </div>
          <div class="opt">
            <div class="text"><div class="body-large">How hard to read a spot</div><div class="body-medium muted">Each spot is cut out many times (padded, nudged, contrast-stretched) and the date most cuts agree on wins. Harder is slower.</div></div>
            <md-outlined-select .value=${e.spotEffort} @change=${(ev: Event) => this.engine({ spotEffort: (ev.target as Valued).value as SpotEffort })}>
              <md-select-option value="normal"><div slot="headline">Quick (about 3 reads)</div></md-select-option>
              <md-select-option value="hard"><div slot="headline">Hard (about 19 reads)</div></md-select-option>
              <md-select-option value="max"><div slot="headline">Maximum (about 51 reads)</div></md-select-option>
            </md-outlined-select>
          </div>
          ${spots.length
            ? spots.map((sp, i) => this.spotRow(sp, i, spots))
            : html`<div class="body-medium muted" style="padding:14px 0">No spot yet. In Review press <b>M</b>, drag a box round the stamp, then <b>Remember spot</b>. Or confirm a few dates the reader got right and use the button below.</div>`}
          <div class="row" style="padding-top:12px">
            <md-outlined-button ?disabled=${this.spotBusy} @click=${() => this.learnSpots()}>
              <md-icon slot="icon">school</md-icon>Learn from my confirmed photos
            </md-outlined-button>
            ${spots.length ? html`<md-text-button @click=${() => this.editSpots([])}>Remove all</md-text-button>` : nothing}
            ${this.spotBusy ? html`<md-circular-progress indeterminate style="--md-circular-progress-size:24px"></md-circular-progress>` : nothing}
          </div>
          ${this.spotNote ? html`<div class="body-medium" style="padding-top:8px">${this.spotNote}</div>` : nothing}
          <div class="body-medium muted" style="padding-top:8px">A spot is stored on the upright print, so it works whichever way up or round a print was scanned. A date read this way waits in Review for you to confirm.</div>
        </div>

        <div class="card">
          <h2 class="title-large">Reading the stamp</h2>
          ${this.toggle("Prints are standard 4\u00d76", "Look only along the long edges near the corners. Turn off for other print shapes to search whole edges.", e.printLayout, (v) => this.engine({ printLayout: v }))}
          ${this.slider("How far along the edge", "Length of each corner window, as a share of the long side.", e.windowLength, 0.2, 0.7, 0.05, pct, (v) => this.engine({ windowLength: v }))}
          ${this.slider("How deep into the photo", "Height of each corner window, as a share of the short side.", e.windowDepth, 0.06, 0.3, 0.01, pct, (v) => this.engine({ windowDepth: v }))}
          ${this.slider("Digit size", "Typical digit height as a share of the long side (about 2% on many 4\u00d76 prints; some cameras print 3-4%). The log shows the size the app measures on your photos.", e.digitHeight, 0.01, 0.07, 0.0025, (v) => `${(v * 100).toFixed(1)}%`, (v) => this.engine({ digitHeight: v }))}
          ${this.slider("Sure enough to skip review", "Readings at least this confident are marked Read; the rest wait in Review.", e.acceptConfidence, 0.3, 0.95, 0.05, pct, (v) => this.engine({ acceptConfidence: v }))}
          <div class="opt">
            <div class="text"><div class="body-large">Date order</div><div class="body-medium muted">When month and day could be swapped (6 4 '99).</div></div>
            <md-outlined-select .value=${e.dateOrder} @change=${(ev: Event) => this.engine({ dateOrder: (ev.target as Valued).value as DateOrder })}>
              <md-select-option value="auto"><div slot="headline">Automatic (US first)</div></md-select-option>
              <md-select-option value="mdy"><div slot="headline">Month Day Year</div></md-select-option>
              <md-select-option value="dmy"><div slot="headline">Day Month Year</div></md-select-option>
              <md-select-option value="ymd"><div slot="headline">Year Month Day</div></md-select-option>
            </md-outlined-select>
          </div>
          ${this.toggle(
            "Try a brightened read when a stamp can't be read",
            "For faint dotted stamps on busy backgrounds. Only runs on photos the normal read couldn't finish, a date found this way always waits in Review for you to check, and it makes reading a little slower for those photos.",
            (e.enhance ?? "off") === "fallback",
            (v) => this.engine({ enhance: v ? "fallback" : "off" }),
          )}
          <div class="opt">
            <div class="text"><div class="body-large">Years the photos can be from</div><div class="body-medium muted">Two-digit years are placed in this range.</div></div>
            <div class="years">
              <md-outlined-text-field label="From" type="number" min=${YEAR_MIN} max=${YEAR_MAX} .value=${String(e.minYear)}
                @change=${(ev: Event) => this.setYear("minYear", ev.target as Valued)}></md-outlined-text-field>
              <md-outlined-text-field label="To" type="number" min=${YEAR_MIN} max=${YEAR_MAX} .value=${String(e.maxYear)}
                @change=${(ev: Event) => this.setYear("maxYear", ev.target as Valued)}></md-outlined-text-field>
            </div>
          </div>
          ${this.yearNote ? html`<div class="body-medium bad" role="status">${this.yearNote}</div>` : nothing}
        </div>

        ${this.head("work", "Your work", "What Emberstamp remembers about the photos you have reviewed.")}

        <work-card></work-card>

        ${this.head("teaching", "Teaching", "Make Emberstamp better at your photos, from the dates you confirm.")}

        <div class="card">
          <h2 class="title-large">How teaching works</h2>
          <div class="body-medium muted">
            Every date you confirm is a lesson. Emberstamp can use them in three steps, each with its own card below. Nothing changes without
            you: a new reader or finder is tested on photos it never practised on, and only switches on if it is clearly better - with one click to go back.
          </div>
          <div class="steps">
            <div class="step"><span class="n">1</span><div class="body-medium"><b>Your confirmed stamps</b> - keeps a small picture of each stamp you confirm, and where on the photo it was.</div></div>
            <div class="step"><span class="n">2</span><div class="body-medium"><b>Teach the reader</b> - teaches the part that reads the digits.</div></div>
            <div class="step"><span class="n">3</span><div class="body-medium"><b>Teach the stamp finder</b> - teaches the part that finds where the stamp is on the whole photo. Needs more photos, and Python on this PC.</div></div>
          </div>
        </div>

        ${this.renderCollect(s)}

        <teach-card></teach-card>

        <finder-card></finder-card>

        ${this.head("ai", "AI helper", "An online model that can read a stamp Emberstamp could not.")}

        <div class="card">
          <h2 class="title-large">AI helper</h2>
          <div class="body-medium muted">The stamp close-up (the corner strips when no stamp was found) is sent - never the whole photo. A date only the AI read waits in Review unless you trust it below.</div>
          <div class="opt">
            <div class="text"><div class="body-large">When to ask</div></div>
            <md-outlined-select .value=${a.mode} @change=${(ev: Event) => this.ai({ mode: (ev.target as Valued).value as AiMode })}>
              <md-select-option value="off"><div slot="headline">Never</div></md-select-option>
              <md-select-option value="when_unsure"><div slot="headline">When the reader is unsure</div></md-select-option>
              <md-select-option value="always"><div slot="headline">Every photo</div></md-select-option>
            </md-outlined-select>
          </div>
          <div class="opt">
            <div class="text"><div class="body-large">Service</div></div>
            <md-outlined-select .value=${a.provider} @change=${(ev: Event) => this.ai({ provider: (ev.target as Valued).value as AiProvider })}>
              <md-select-option value="gemini"><div slot="headline">Google Gemini</div></md-select-option>
              <md-select-option value="openrouter"><div slot="headline">OpenRouter</div></md-select-option>
            </md-outlined-select>
          </div>
          <div class="stack">
            <md-outlined-text-field label="Model" .value=${a[modelField]}
              supporting-text=${a.provider === "gemini" ? "e.g. gemini-flash-latest" : "e.g. google/gemini-2.5-flash - any vision model id"}
              @change=${(ev: Event) => this.ai({ [modelField]: (ev.target as Valued).value.trim() } as Partial<AiSettings>)}></md-outlined-text-field>
            <md-outlined-text-field label="API key" type=${this.showKey ? "text" : "password"} .value=${a[keyField]}
              supporting-text=${a.provider === "gemini" ? "Or set GEMINI_API_KEY" : "Or set OPENROUTER_API_KEY"}
              @change=${(ev: Event) => this.ai({ [keyField]: (ev.target as Valued).value.trim() } as Partial<AiSettings>)}>
              <md-icon slot="leading-icon">key</md-icon>
              <md-icon-button slot="trailing-icon" type="button" title=${this.showKey ? "Hide the key" : "Show the key"}
                @click=${() => (this.showKey = !this.showKey)}><md-icon>${this.showKey ? "visibility_off" : "visibility"}</md-icon></md-icon-button>
            </md-outlined-text-field>
            <div class="row">
              <md-outlined-button ?disabled=${this.testing} @click=${this.test}><md-icon slot="icon">network_check</md-icon>Test</md-outlined-button>
              ${this.testing ? html`<md-circular-progress indeterminate style="--md-circular-progress-size:24px"></md-circular-progress>` : nothing}
              ${this.testResult ? html`<span class="body-medium ${this.testResult.startsWith("\u2713") ? "ok" : "bad"}">${this.testResult}</span>` : nothing}
            </div>
          </div>
          ${this.toggle("Remember keys on this PC", "Saved in your settings file in plain text. Off: keys are forgotten when the app closes.", a.rememberKeys, (v) => this.ai({ rememberKeys: v }))}
          ${this.toggle("Trust AI-only dates", "Mark a date only the AI read as done, without review.", a.trustAi, (v) => this.ai({ trustAi: v }))}
          <div class="opt">
            <div class="text"><div class="body-large">Most calls per scan</div><div class="body-medium muted">A cap on cost. 0 = no limit.</div></div>
            <md-outlined-text-field type="number" style="width:120px" .value=${String(a.maxCalls)}
              @change=${(ev: Event) => this.ai({ maxCalls: Math.max(0, Number((ev.target as Valued).value) || 0) })}></md-outlined-text-field>
          </div>
          <div class="opt">
            <div class="text"><div class="body-large">Photos per request</div><div class="body-medium muted">While a folder is read, unsure photos are sent to the AI this many at a time (1-30). One request counts as one call. Fewer is gentler if the service limits you.</div></div>
            <md-outlined-text-field type="number" min="1" max="30" style="width:120px" .value=${String(a.batchSize ?? 12)}
              @change=${(ev: Event) => {
                const field = ev.target as Valued;
                const v = Math.min(30, Math.max(1, Math.round(Number(field.value) || 12)));
                field.value = String(v);
                this.ai({ batchSize: v });
              }}></md-outlined-text-field>
          </div>
        </div>

        ${this.head("look", "Appearance", "Theme and colour.")}

        <div class="card">
          <h2 class="title-large">Look</h2>
          <div class="stack">
            <div class="body-large">Theme</div>
            <div class="seg" role="group">
              ${(["system", "light", "dark"] as const).map(
                (m) => html`<button aria-pressed=${s.appearance.theme === m ? "true" : "false"} @click=${() => this.look({ theme: m })}>
                  <md-icon>${m === "system" ? "brightness_auto" : m === "light" ? "light_mode" : "dark_mode"}</md-icon>${m[0].toUpperCase() + m.slice(1)}
                </button>`,
              )}
            </div>
            <div class="body-large" style="margin-top:8px">Colour</div>
            <div class="swatches">
              ${SEEDS.map(
                (c) => html`<button class="swatch" title=${c.name} style="background:${c.hex}"
                  aria-pressed=${s.appearance.seed.toLowerCase() === c.hex.toLowerCase() ? "true" : "false"}
                  @click=${() => this.look({ seed: c.hex })}>
                  ${s.appearance.seed.toLowerCase() === c.hex.toLowerCase() ? html`<md-icon>check</md-icon>` : nothing}
                </button>`,
              )}
            </div>
          </div>
        </div>

        ${this.head("help", "Troubleshooting", "If something goes wrong, the log shows what the app saw.")}

        ${this.renderTroubleshooting(s)}
      </div>
    </div>`;
  }
}
customElements.define("settings-page", SettingsPage);
