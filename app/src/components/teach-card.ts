import { LitElement, css, html, nothing } from "lit";
import { api, errorText, events } from "../services/api";
import type { TeachFinished, TeachProgress, TeachStatus } from "../services/types";
import { store } from "../state/store";
import { layout, typescale } from "../theme/shared-styles";

/** The steps of a run, in order (the engine's "stage" names them). */
const STAGES: Array<[string, string]> = [
  ["prepare", "Getting your stamps ready"],
  ["baseline", "Testing the reader you have"],
  ["train", "Teaching the reader"],
  ["final", "Checking the result"],
];

const pct = (v: number): string => `${Math.round(v * 100)}%`;

function wait(sec: number): string {
  if (sec < 45) return "less than a minute";
  return `about ${Math.round(sec / 60)} min`;
}

function when(secs: number): string {
  return new Date(secs * 1000).toLocaleString();
}

/** "Keep teaching to the end": remembered while the program is open (the Settings page is built again on every visit). */
let keepGoing = false;

/**
 * Whether the run that is going now was started to go on to its last step: the choice it was STARTED with, which is not
 * always the switch (the small offer in Review always starts a run that stops early). `null` = no run was started from
 * this window, so the switch is the best there is to go by. Shared by every card in the window, and cleared when a run ends.
 */
let runFinish: boolean | null = null;

/**
 * Teach the reader (step 2 of Settings > Teaching): teach the part that reads the digits from the stamps you have
 * confirmed. One button. It shows what it has to learn from, runs in the background with a progress bar and a Stop
 * button, tests the new reader on stamps it never trained on, and only switches to it if it is clearly better (with
 * Undo). The switch that keeps the stamps lives in step 1, "Your confirmed stamps". `compact` is the small offer shown
 * in Review when nothing is left to check.
 */
export class TeachCard extends LitElement {
  static properties = {
    compact: { type: Boolean, reflect: true },
    status: { state: true },
    progress: { state: true },
    result: { state: true },
    busy: { state: true },
    note: { state: true },
    dismissed: { state: true },
    sure: { state: true },
    stopping: { state: true },
    finish: { state: true },
  };
  declare compact: boolean;
  declare status: TeachStatus | null;
  declare progress: TeachProgress | null;
  declare result: TeachFinished | null;
  declare busy: string | null;
  declare note: { text: string; error: boolean } | null;
  declare dismissed: boolean;
  /** Which risky action is waiting for a second click ("anyway", or "del:<id>"). */
  declare sure: string | null;
  declare stopping: boolean;
  /** Go on to the last step instead of stopping when the test stamps stop improving. */
  declare finish: boolean;

  private unlisten: Array<() => void> = [];
  private gone = false;
  private timer = 0;

  constructor() {
    super();
    this.compact = false;
    this.status = null;
    this.progress = null;
    this.result = null;
    this.busy = null;
    this.note = null;
    this.dismissed = false;
    this.sure = null;
    this.stopping = false;
    this.finish = keepGoing;
  }

  connectedCallback() {
    super.connectedCallback();
    this.gone = false;
    void this.refresh();
    // crops are written in the background right after a confirm, so look again in a moment
    this.timer = window.setTimeout(() => void this.refresh(), 1500);
    void events.teachProgress((p) => {
      if (this.result === null) this.progress = p;
    }).then((u) => this.hold(u));
    void events.teachFinished((f) => void this.finished(f)).then((u) => this.hold(u));
  }

  disconnectedCallback() {
    this.gone = true;
    window.clearTimeout(this.timer);
    this.unlisten.forEach((u) => u());
    this.unlisten = [];
    super.disconnectedCallback();
  }

  private hold(u: () => void) {
    if (this.gone) u();
    else this.unlisten.push(u);
  }

  private async refresh() {
    try {
      this.status = await api.teachStatus();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  private async finished(f: TeachFinished) {
    runFinish = null;
    this.result = f;
    this.progress = null;
    this.stopping = false;
    this.sure = null;
    await this.refresh();
    if (f.switched) {
      store.toast(`Your reader is better: it now reads ${pct(f.after)} of the test stamps right (it was ${pct(f.before)}).`);
    }
  }

  private setFinish(on: boolean) {
    this.finish = on;
    keepGoing = on;
  }

  /** Does the run that is going stop early? What it was started with if this window started it, else the switch. */
  private goesToEnd(): boolean {
    return runFinish ?? this.finish;
  }

  /** `finish` is the choice for this run; left out, it is the switch in this card. */
  private async start(thorough: boolean, finish?: boolean) {
    if (this.busy) return;
    this.result = null;
    this.note = null;
    this.sure = null;
    this.dismissed = false;
    this.busy = "Starting";
    const choice = finish ?? this.finish;
    // set before asking, so a run that ends at once clears it (it is put back if the run could not start)
    const before = runFinish;
    runFinish = choice;
    try {
      await api.teachStart(thorough, choice);
      // the run may already be over (a quick failure), in which case the result is here and must not be undone
      if (this.result === null) {
        if (this.status) this.status = { ...this.status, running: true };
        if (this.progress === null) {
          this.progress = {
            stage: "prepare", step: 0, steps: 0, attempt: 0, attempts: 0, loss: 0, heldStart: 0, heldNow: 0,
            heldBest: 0, heldN: 0, etaSec: 0, history: [], message: "Getting your stamps ready",
          };
        }
      }
    } catch (e) {
      runFinish = before;
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  private async stop() {
    this.stopping = true;
    try {
      await api.teachStop();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  private async addFolder() {
    if (this.busy) return;
    const dir = await api.pickFolder("Choose a folder with a labels.csv and the stamp pictures");
    if (!dir) return;
    this.busy = "Adding the folder";
    this.note = null;
    try {
      await api.teachAddFolder(dir);
      await this.refresh();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  private async removeFolder(dir: string) {
    try {
      await api.teachRemoveFolder(dir);
      await this.refresh();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  /** Switch to a saved reader (null = the built-in one). */
  private async use(id: string | null, thenClose = false) {
    if (this.busy) return;
    this.busy = "Switching";
    this.note = null;
    this.sure = null;
    try {
      await api.teachUse(id);
      this.note = { text: id ? "That reader is now in use." : "The reader built into the program is in use again.", error: false };
      if (thenClose) this.result = null;
      await this.refresh();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  /** Delete a saved reader (asks a second time first). */
  private async deleteReader(id: string) {
    if (this.sure !== `del:${id}`) {
      this.sure = `del:${id}`;
      return;
    }
    this.sure = null;
    try {
      await api.teachDelete(id);
      await this.refresh();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  private async save(id: string | null) {
    if (this.busy) return;
    const dir = await api.pickFolder("Choose a folder to save the reader's files in");
    if (!dir) return;
    this.busy = "Saving the files";
    try {
      this.note = { text: await api.teachExport(id, dir), error: false };
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  /** After a new reader: read the photos still marked check or no stamp again. */
  private async reread() {
    if (this.busy) return;
    this.busy = "Reading the unsure photos again";
    this.note = null;
    try {
      const n = await api.teachRereadUnsure();
      const recs = await api.getRecords();
      recs.forEach((r) => store.upsert(r));
      this.note = {
        text: n > 0 ? `${n} photo${n === 1 ? "" : "s"} changed. What it found is marked \"check\" until you confirm it.` : "Nothing changed.",
        error: false,
      };
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  static styles = [
    typescale,
    layout,
    css`
      :host { display: block; }
      h2 { margin: 0 0 4px; }
      .stack { display: flex; flex-direction: column; gap: 12px; margin-top: 8px; }
      .r { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
      .block { background: var(--md-sys-color-surface-container); border-radius: var(--md-sys-shape-corner-large); padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; }
      .compact-box { background: var(--md-sys-color-secondary-container); color: var(--md-sys-color-on-secondary-container); border-radius: var(--md-sys-shape-corner-large); padding: 12px 14px; margin: 6px 0 4px; display: flex; flex-direction: column; gap: 8px; }
      .path { flex: 1; min-width: 0; overflow-wrap: anywhere; }
      .stages { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
      .stages li { display: flex; align-items: center; gap: 8px; color: var(--md-sys-color-on-surface-variant); }
      .stages li.now { color: var(--md-sys-color-on-surface); font-weight: 500; }
      .stages li.done { color: var(--md-sys-color-primary); }
      .bar { height: 10px; border-radius: 5px; background: var(--md-sys-color-surface-container-highest); overflow: hidden; position: relative; }
      .fill { height: 100%; background: var(--md-sys-color-primary); border-radius: 5px; transition: width 0.3s ease; }
      .bar.indet .fill { width: 35%; position: absolute; animation: slide 1.4s ease-in-out infinite; }
      @keyframes slide { 0% { left: -35%; } 100% { left: 100%; } }
      .good { color: var(--md-sys-color-primary); }
      .bad { color: var(--md-sys-color-error); }
      .chart { width: 100%; height: 56px; }
      .chart polyline { fill: none; stroke: var(--md-sys-color-primary); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
      .chart line { stroke: var(--md-sys-color-outline); stroke-width: 1; stroke-dasharray: 3 3; vector-effect: non-scaling-stroke; }
      .opt { display: flex; align-items: center; gap: 16px; }
      .opt .text { flex: 1; min-width: 0; }
      .reader { display: grid; grid-template-columns: 1fr auto; gap: 4px 12px; align-items: center; padding: 8px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .reader:last-child { border-bottom: 0; }
      .badge { display: inline-block; padding: 1px 8px; border-radius: 10px; background: var(--md-sys-color-primary); color: var(--md-sys-color-on-primary); font-size: 12px; margin-left: 6px; }
    `,
  ];

  render() {
    const s = this.status;
    if (this.compact) return s ? this.renderCompact(s) : nothing;
    if (!s) {
      return html`<div class="card"><h2 class="title-large">2 \u00b7 Teach the reader</h2><div class="body-medium muted">Loading\u2026</div></div>`;
    }
    const running = s.running || this.progress !== null;
    return html`<div class="card">
      <h2 class="title-large">2 \u00b7 Teach the reader</h2>
      <div class="body-medium muted">
        The reader is the part of RetroDate that reads the digits of a stamp once it has been found. It practises on the stamps from step 1,
        is tested on stamps it never saw, and only switches to the new reader if it is clearly better - one click to go back.
        Everything stays on this PC.
      </div>
      <div class="stack">
        ${running ? this.renderProgress(this.progress) : this.renderIdle(s)}
        ${this.result ? this.renderResult(this.result) : nothing}
        ${this.note ? html`<div class="body-medium ${this.note.error ? "bad" : ""}" role="status">${this.note.text}</div>` : nothing}
        ${!running ? this.renderReaders(s) : nothing}
      </div>
    </div>`;
  }

  private renderIdle(s: TeachStatus) {
    const c = s.counts;
    const fresh = s.lastTotal > 0 && s.newSinceLast > 0 ? `, ${s.newSinceLast} new since last time` : "";
    return html`
      ${!s.enabled
        ? html`<div class="block">
            <div class="body-large">Keeping your confirmed stamps is off</div>
            <div class="body-medium muted">
              Turn on \u201cKeep a picture of every stamp I confirm\u201d in step 1 above, then confirm some dates. Without it there is nothing new to learn from.
            </div>
          </div>`
        : nothing}
      <div class="block">
        <div class="body-large">${c.usable} ${c.usable === 1 ? "stamp" : "stamps"} to learn from</div>
        <div class="body-medium muted">
          ${c.train} to practise on, ${c.held} kept aside to test with${fresh}.${c.unchecked > 0 ? ` ${c.unchecked} still have a ? and are left out until you check them (step 1).` : ""}
        </div>
        ${c.problems.map((p) => html`<div class="body-small bad">${p}</div>`)}
        ${s.extraFolders.map(
          (f) => html`<div class="r body-medium"><md-icon>folder</md-icon><span class="path">${f}</span>
            <md-icon-button title="Stop using this folder" @click=${() => void this.removeFolder(f)}><md-icon>close</md-icon></md-icon-button></div>`,
        )}
        <div class="r"><md-outlined-button ?disabled=${!!this.busy} @click=${() => void this.addFolder()}><md-icon slot="icon">create_new_folder</md-icon>Add a folder of labelled stamps</md-outlined-button></div>
      </div>
      ${s.builtInChanged
        ? html`<div class="body-medium" role="status">This version of the program came with a different built-in reader than the one your taught reader started from. Your taught reader is still in use; teaching again will start from it.</div>`
        : nothing}
      <div class="opt">
        <div class="text">
          <div class="body-large">Keep teaching to the end</div>
          <div class="body-medium muted">Off: a run stops early once the test stamps stop improving for a while. On: it goes on to its last step, and still keeps the best reader it found along the way. Stop ends it at any time.</div>
        </div>
        <md-switch ?selected=${this.finish} @change=${(e: Event) => this.setFinish((e.target as HTMLElement & { selected: boolean }).selected)}></md-switch>
      </div>
      <div class="r">
        <md-filled-button ?disabled=${!!this.busy || s.ready !== null} title="Up to 1,200 steps, about 20 minutes at most; the first layers are left alone"
          @click=${() => void this.start(false)}><md-icon slot="icon">school</md-icon>Teach now</md-filled-button>
        <md-text-button ?disabled=${!!this.busy || s.ready !== null} title="Up to 6,000 steps (as long as a full PC run) and every layer is adjusted - can take up to about 2 hours"
          @click=${() => void this.start(true)}>Long run (up to 6,000 steps)</md-text-button>
      </div>
      <div class="body-small muted">Teach now: up to 1,200 steps. Long run: up to 6,000. ${this.finish ? "Neither stops early." : "Both stop early once the test stamps stop improving."}</div>
      ${s.ready ? html`<div class="body-medium muted">${s.ready}</div>` : nothing}`;
  }

  private chart(p: TeachProgress) {
    const h = p.history;
    if (h.length < 2) return nothing;
    const ys = h.map((x) => x[1]);
    const lo = Math.max(0, Math.min(...ys, p.heldStart) - 0.05);
    const hi = Math.min(1, Math.max(...ys, p.heldStart) + 0.05);
    const span = Math.max(hi - lo, 0.02);
    const maxX = Math.max(p.steps, h[h.length - 1][0], 1);
    const sy = (v: number) => 38 - ((v - lo) / span) * 36;
    const pts = h.map((x) => `${((x[0] / maxX) * 100).toFixed(1)},${sy(x[1]).toFixed(1)}`).join(" ");
    const base = sy(p.heldStart).toFixed(1);
    return html`<svg class="chart" viewBox="0 0 100 40" preserveAspectRatio="none" aria-label="How many of the test stamps it reads right, over time">
      <line x1="0" x2="100" y1=${base} y2=${base}></line>
      <polyline points=${pts}></polyline>
    </svg>`;
  }

  private renderProgress(p: TeachProgress | null) {
    const stage = p?.stage ?? "prepare";
    const idx = Math.max(0, STAGES.findIndex(([k]) => k === stage));
    const determinate = p !== null && (stage === "train" || stage === "prepare") && p.steps > 0;
    const frac = determinate && p ? Math.min(1, p.step / p.steps) : 0;
    return html`<div class="block" aria-live="polite">
      <ul class="stages">
        ${STAGES.map(
          ([k, label], i) => html`<li class=${i < idx ? "done" : i === idx ? "now" : ""} data-stage=${k}>
            <md-icon>${i < idx ? "check_circle" : i === idx ? "play_circle" : "radio_button_unchecked"}</md-icon><span>${label}</span></li>`,
        )}
      </ul>
      <div class="bar ${determinate ? "" : "indet"}" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow=${Math.round(frac * 100)}>
        <div class="fill" style="width:${(frac * 100).toFixed(1)}%"></div>
      </div>
      <div class="body-medium">${this.stopping ? "Stopping\u2026 nothing will be changed." : p?.message ?? "Working\u2026"}</div>
      ${p && stage === "train"
        ? html`<div class="body-medium muted">Step ${p.step} of up to ${p.steps} \u00b7 ${wait(p.etaSec)} left at most${this.goesToEnd() ? " - it will not stop early." : " - it stops sooner if it stops getting better."}</div>`
        : nothing}
      ${p && p.heldN > 0 && stage !== "prepare"
        ? html`<div class="body-medium">Reads ${pct(p.heldStart)} of the ${p.heldN} test stamps right to begin with; ${pct(p.heldBest)} at best so far.</div>${this.chart(p)}`
        : nothing}
      <div class="r">
        <md-outlined-button ?disabled=${this.stopping} @click=${() => void this.stop()}><md-icon slot="icon">stop</md-icon>Stop</md-outlined-button>
        <span class="body-small muted">Stopping changes nothing. You can keep looking at photos meanwhile.</span>
      </div>
    </div>`;
  }

  private renderResult(f: TeachFinished) {
    const close = html`<md-text-button @click=${() => (this.result = null)}>Close</md-text-button>`;
    if (f.cancelled) {
      return html`<div class="block"><div class="body-large">Stopped</div><div class="body-medium muted">Nothing was changed.</div><div class="r">${close}</div></div>`;
    }
    if (f.error && !f.improved) {
      return html`<div class="block"><div class="body-large bad">It could not finish</div><div class="body-medium">${f.error}</div><div class="r">${close}</div></div>`;
    }
    const numbers = `On the ${f.heldN} stamps kept aside to test with: ${pct(f.before)} read exactly right before, ${pct(f.after)} now (fixed ${f.fixed}, broke ${f.broken}).`;
    const caution = "The test stamps also helped pick the best check, so treat a small gain with care.";
    if (f.switched) {
      return html`<div class="block">
        <div class="body-large good">Better - and now in use</div>
        <div class="body-medium">${numbers}</div>
        <div class="body-small muted">${caution} Taught on ${f.stampsTrained} stamps in ${Math.max(1, Math.round(f.minutes))} min.</div>
        <div class="r">
          <md-outlined-button ?disabled=${!!this.busy} @click=${() => void this.use(f.previous, true)}><md-icon slot="icon">undo</md-icon>Undo</md-outlined-button>
          <md-outlined-button ?disabled=${!!this.busy} @click=${() => void this.reread()}><md-icon slot="icon">refresh</md-icon>Read the unsure photos again</md-outlined-button>
          <md-text-button ?disabled=${!!this.busy} @click=${() => void this.save(f.readerId)}><md-icon slot="icon">save</md-icon>Save the weights\u2026</md-text-button>
          ${close}
        </div>
      </div>`;
    }
    if (f.improved) {
      const id = f.readerId;
      return html`<div class="block">
        <div class="body-large">Not clearly better, so it was not switched on</div>
        <div class="body-medium">${f.reason}</div>
        <div class="body-medium muted">${numbers}</div>
        ${f.error ? html`<div class="body-medium bad">${f.error}</div>` : nothing}
        <div class="r">
          ${id && this.sure === "anyway"
            ? html`<span class="body-medium">Use it anyway? It may read some stamps worse.</span>
                <md-filled-button ?disabled=${!!this.busy} @click=${() => void this.use(id, true)}>Yes, use it</md-filled-button>
                <md-text-button @click=${() => (this.sure = null)}>No</md-text-button>`
            : html`${id ? html`<md-outlined-button @click=${() => (this.sure = "anyway")}>Use it anyway</md-outlined-button>` : nothing}${close}`}
        </div>
      </div>`;
    }
    return html`<div class="block">
      <div class="body-large">No improvement this time</div>
      <div class="body-medium">${f.reason}</div>
      <div class="body-small muted">${f.leftOut > 0 ? `${f.leftOut} stamps were left out (not checked yet, wrong label, or a damaged picture) - the log lists them. ` : ""}Your reader was not changed.</div>
      <div class="r">${close}</div>
    </div>`;
  }

  private renderReaders(s: TeachStatus) {
    if (s.readers.length === 0 && s.active === null) return nothing;
    return html`<div class="block">
      <div class="body-large">Readers</div>
      <div class="body-medium muted">${s.active === null ? "The reader built into the program is in use." : "A reader taught on your stamps is in use."}</div>
      ${s.readers.map(
        (r) => html`<div class="reader">
          <div>
            <div class="body-medium">${when(r.created)}${r.active ? html`<span class="badge">in use</span>` : nothing}${!r.passed ? html`<span class="body-small muted"> \u00b7 not switched on automatically</span>` : nothing}</div>
            <div class="body-small muted">${r.stampsTrained} stamps \u00b7 ${pct(r.heldBefore)} \u2192 ${pct(r.heldAfter)} of ${r.stampsHeld} test stamps \u00b7 fixed ${r.fixed}, broke ${r.broken}</div>
          </div>
          <div class="r">
            ${!r.active ? html`<md-text-button ?disabled=${!!this.busy} @click=${() => void this.use(r.id)}>Use this one</md-text-button>` : nothing}
            <md-text-button ?disabled=${!!this.busy} @click=${() => void this.save(r.id)}>Save weights\u2026</md-text-button>
            ${!r.active
              ? html`<md-text-button @click=${() => void this.deleteReader(r.id)}>${this.sure === `del:${r.id}` ? "Really delete?" : "Delete"}</md-text-button>`
              : nothing}
          </div>
        </div>`,
      )}
      ${s.active !== null
        ? html`<div class="r"><md-outlined-button ?disabled=${!!this.busy} @click=${() => void this.use(null)}>Go back to the built-in reader</md-outlined-button></div>`
        : nothing}
    </div>`;
  }

  /** The small offer in Review, for when nothing is left to check. */
  private renderCompact(s: TeachStatus) {
    if (s.running || this.progress !== null) {
      const p = this.progress;
      const train = p !== null && p.stage === "train" && p.steps > 0;
      const frac = train && p ? Math.min(1, p.step / p.steps) : 0;
      return html`<div class="compact-box" aria-live="polite">
        <div class="body-medium">${this.stopping ? "Stopping\u2026" : p?.message ?? "Teaching the reader\u2026"}</div>
        <div class="bar ${train ? "" : "indet"}" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow=${Math.round(frac * 100)}><div class="fill" style="width:${(frac * 100).toFixed(1)}%"></div></div>
        ${train && p ? html`<div class="body-small">Step ${p.step} of up to ${p.steps} \u00b7 ${wait(p.etaSec)} left at most</div>` : nothing}
        <div class="r"><md-text-button ?disabled=${this.stopping} @click=${() => void this.stop()}>Stop</md-text-button></div>
      </div>`;
    }
    const f = this.result;
    if (f) {
      if (f.switched) {
        return html`<div class="compact-box">
          <div class="body-medium">Better: it now reads ${pct(f.after)} of the test stamps right (it was ${pct(f.before)}).</div>
          <div class="r">
            <md-text-button ?disabled=${!!this.busy} @click=${() => void this.reread()}>Read the unsure photos again</md-text-button>
            <md-text-button ?disabled=${!!this.busy} @click=${() => void this.use(f.previous, true)}>Undo</md-text-button>
            <md-text-button @click=${() => (this.result = null)}>Close</md-text-button>
          </div>
          ${this.note ? html`<div class="body-small">${this.note.text}</div>` : nothing}
        </div>`;
      }
      return html`<div class="compact-box">
        <div class="body-medium">${f.cancelled ? "Stopped. Nothing was changed." : f.error ?? f.reason}</div>
        <div class="r"><md-text-button @click=${() => (this.result = null)}>Close</md-text-button></div>
      </div>`;
    }
    // worth offering: the first time there is enough, then once a good number of new stamps have come in
    if (this.dismissed || s.ready !== null || (s.lastTotal > 0 && s.newSinceLast < 30)) return nothing;
    const fresh = s.lastTotal > 0 ? ` (${s.newSinceLast} new)` : "";
    return html`<div class="compact-box">
      <div class="body-medium">You have ${s.counts.usable} confirmed stamps${fresh}. Teach the reader from them, so it reads your photos better next time?</div>
      ${this.note ? html`<div class="body-small">${this.note.text}</div>` : nothing}
      <div class="r">
        <md-filled-tonal-button ?disabled=${!!this.busy} @click=${() => void this.start(false, false)}><md-icon slot="icon">school</md-icon>Teach now</md-filled-tonal-button>
        <md-text-button @click=${() => (this.dismissed = true)}>Not now</md-text-button>
      </div>
    </div>`;
  }
}
customElements.define("teach-card", TeachCard);
