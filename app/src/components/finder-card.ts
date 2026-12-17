import { LitElement, css, html, nothing, svg } from "lit";
import { api, errorText } from "../services/api";
import { finderApi, finderEvents } from "../services/finder-api";
import type { FinderFinished, FinderProgress, FinderStatus } from "../services/finder-api";
import { store } from "../state/store";
import { layout, typescale } from "../theme/shared-styles";

/** The steps of a run, in order (the script's "stage" names them). The last one only happens for a better finder. */
const STAGES: Array<[string, string]> = [
  ["check", "Checking Python and its libraries"],
  ["prepare", "Getting your photos ready"],
  ["baseline", "Testing the finder you have"],
  ["train", "Teaching the finder"],
  ["final", "Testing the new finder"],
  ["export", "Saving the new finder"],
];

const pct = (v: number): string => `${Math.round(v * 100)}%`;

function wait(sec: number): string {
  if (sec < 45) return "less than a minute";
  if (sec < 90 * 60) return `about ${Math.round(sec / 60)} min`;
  return `about ${(sec / 3600).toFixed(1)} hours`;
}

function when(secs: number): string {
  return new Date(secs * 1000).toLocaleString();
}

/**
 * "Keep teaching to the end" as it was last set: what the NEXT run will do. It is remembered while the program is open (the
 * Settings page is built again on every visit). What the run that is going now does is not kept here: every progress update
 * carries it (`noEarlyStop`), so it is right after a reload.
 */
let keepGoing = false;

/**
 * The stamp finder (step 3 of Settings > Teaching): the model that says where on a whole photo the date stamp is. The one
 * built into the program is Will Pike's and is always the default. This card teaches a copy of it on your own confirmed
 * photos (the work is done by a Python program on this PC, started and watched from here), keeps what comes out, and only
 * switches to it by itself when it is clearly better on photos it never trained on - one click goes back to Will Pike's.
 * When a new finder is NOT clearly better the card says which rule it failed and offers Use it anyway.
 */
export class FinderCard extends LitElement {
  static properties = {
    status: { state: true },
    progress: { state: true },
    result: { state: true },
    busy: { state: true },
    note: { state: true },
    sure: { state: true },
    stopping: { state: true },
    fromOriginal: { state: true },
    finish: { state: true },
  };
  declare status: FinderStatus | null;
  declare progress: FinderProgress | null;
  declare result: FinderFinished | null;
  declare busy: string | null;
  declare note: { text: string; error: boolean } | null;
  /** Which risky action is waiting for a second click ("del:<id>"). */
  declare sure: string | null;
  declare stopping: boolean;
  /** Start the next run again from the built-in finder even though one of yours is in use. */
  declare fromOriginal: boolean;
  /** Go on to the last round instead of stopping when the score on the tuning photos stops improving (for the next run). */
  declare finish: boolean;

  private unlisten: Array<() => void> = [];
  private gone = false;
  private timer = 0;

  constructor() {
    super();
    this.status = null;
    this.progress = null;
    this.result = null;
    this.busy = null;
    this.note = null;
    this.sure = null;
    this.stopping = false;
    this.fromOriginal = false;
    this.finish = keepGoing;
  }

  connectedCallback() {
    super.connectedCallback();
    this.gone = false;
    void this.refresh();
    // boxes are written in the background right after a confirm, so look again in a moment
    this.timer = window.setTimeout(() => void this.refresh(), 1500);
    void finderEvents.progress((p) => {
      if (this.result === null) this.progress = p;
    }).then((u) => this.hold(u));
    void finderEvents.finished((f) => void this.finished(f)).then((u) => this.hold(u));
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
      const s = await finderApi.status();
      this.status = s;
      // You can leave Settings during a run (to review photos) and come back; the events were missed meanwhile, so
      // ask what happened. A result already on screen is never replaced.
      if (s.running && this.progress === null && this.result === null) this.progress = s.progress;
      if (!s.running && this.result === null && s.lastFinished) {
        this.progress = null;
        this.result = s.lastFinished;
      }
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  /** The result has been seen: close it, and tell the app so it is not shown again next time. */
  private async close() {
    this.result = null;
    try {
      await finderApi.dismiss();
    } catch {
      /* it only means the same result may show once more */
    }
  }

  private async finished(f: FinderFinished) {
    this.result = f;
    this.progress = null;
    this.stopping = false;
    this.sure = null;
    await this.refresh();
    if (f.switched) {
      store.toast(`Your finder is better: score ${pct(f.map50After)} (it was ${pct(f.map50Before)}) on the test photos.`);
    }
  }

  private setFinish(on: boolean) {
    this.finish = on;
    keepGoing = on;
  }

  private async start() {
    if (this.busy) return;
    this.result = null;
    this.note = null;
    this.sure = null;
    this.busy = "Starting";
    const choice = this.finish;
    try {
      await finderApi.start(this.fromOriginal, choice);
      // the run may already be over (a quick failure), in which case the result is here and must not be undone
      if (this.result === null) {
        if (this.status) this.status = { ...this.status, running: true };
        if (this.progress === null) {
          this.progress = {
            stage: "check", step: 0, steps: 0, map50: 0, best: 0, etaSec: 0, message: "Checking Python and its libraries",
            baseMap50: null, heldN: 0, history: [], noEarlyStop: choice,
          };
        }
      }
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  private async stop() {
    this.stopping = true;
    try {
      await finderApi.stop();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  /** Switch to a saved finder (null = Will Pike's built-in one). */
  private async use(id: string | null, thenClose = false) {
    if (this.busy) return;
    this.busy = "Switching";
    this.note = null;
    this.sure = null;
    try {
      await finderApi.use(id);
      this.note = { text: id ? "That finder is now in use." : "Will Pike's finder, built into the program, is in use again.", error: false };
      if (thenClose) await this.close();
      await this.refresh();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  /**
   * Use it anyway: the new finder was not clearly better, but you want to try it. It is saved with your other finders and
   * switched on; the finder that was in use stays saved, and the button Go back to Will Pike's finder (or Use this one on
   * the older one) undoes it.
   */
  private async keepAnyway() {
    if (this.busy) return;
    this.busy = "Switching";
    this.note = null;
    this.sure = null;
    try {
      await finderApi.keepAnyway();
      // the app forgot the result when it saved the finder
      this.result = null;
      this.note = {
        text: "The new finder is saved and in use. If it does worse on your photos, \u201cGo back to Will Pike's finder\u201d below undoes it.",
        error: false,
      };
      store.toast("Now using the finder you just taught.");
      await this.refresh();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  /** Delete a saved finder (asks a second time first). */
  private async deleteFinder(id: string) {
    if (this.sure !== `del:${id}`) {
      this.sure = `del:${id}`;
      return;
    }
    this.sure = null;
    try {
      await finderApi.remove(id);
      await this.refresh();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  /** Save a finder as finder.onnx, the file that can become the built-in one in every future build. */
  private async save(id: string | null) {
    if (this.busy) return;
    const dir = await api.pickFolder("Choose a folder to save finder.onnx in");
    if (!dir) return;
    this.busy = "Saving the file";
    try {
      this.note = { text: await finderApi.exportFinder(id, dir), error: false };
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  /** Use a finder file you already have. */
  private async importFile() {
    if (this.busy) return;
    const path = await finderApi.pickFile("Choose a stamp finder file (.onnx)");
    if (!path) return;
    this.busy = "Trying the file";
    this.note = null;
    try {
      await finderApi.importFile(path);
      this.note = { text: "That file works. It is saved and now in use.", error: false };
      await this.refresh();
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
      .finder { display: grid; grid-template-columns: 1fr auto; gap: 4px 12px; align-items: center; padding: 8px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .finder:last-child { border-bottom: 0; }
      .badge { display: inline-block; padding: 1px 8px; border-radius: 10px; background: var(--md-sys-color-primary); color: var(--md-sys-color-on-primary); font-size: 12px; margin-left: 6px; }
      code { font: 12px/16px "Cascadia Mono", Consolas, monospace; word-break: break-all; }
    `,
  ];

  render() {
    const s = this.status;
    if (!s) {
      return html`<div class="card"><h2 class="title-large">3 \u00b7 Teach the stamp finder</h2><div class="body-medium muted">Loading\u2026</div></div>`;
    }
    const running = s.running || this.progress !== null;
    return html`<div class="card">
      <h2 class="title-large">3 \u00b7 Teach the stamp finder</h2>
      <div class="body-medium muted">
        The finder is the part of RetroDate that locates the date stamp on a whole photo, before the reader reads it. The one built into the program is
        ${s.builtInName.replace(" (built into the program)", "")}, and it is always the default. You can teach a copy of it on your own confirmed photos: it is tested on
        photos it never saw, and it only takes over by itself if it is clearly better - one click goes back. If it is not clearly better, you are told why and can still choose to use it.
        If yours ever fails on a photo, the built-in one reads that photo instead.
      </div>
      <div class="stack">
        ${this.renderInUse(s)}
        ${running ? this.renderProgress(this.progress) : this.renderIdle(s)}
        ${this.result ? this.renderResult(this.result) : nothing}
        ${this.note ? html`<div class="body-medium ${this.note.error ? "bad" : ""}" role="status">${this.note.text}</div>` : nothing}
        ${!running ? this.renderFinders(s) : nothing}
      </div>
    </div>`;
  }

  private renderInUse(s: FinderStatus) {
    const mine = s.finders.find((f) => f.active);
    return html`<div class="block">
      <div class="body-large">
        ${mine ? html`Your finder from ${when(mine.created)}` : s.builtInName}<span class="badge">in use</span>
      </div>
      <div class="body-medium muted">
        ${mine
          ? "Yours is asked first on every photo. Will Pike's finder, built into the program, is still there as the default and answers if yours ever cannot."
          : s.hasBuiltIn
            ? "This is the default. Nothing of yours is in use yet."
            : "This build of the program has no finder built in, so photos are searched without one until you load a finder file."}
      </div>
    </div>`;
  }

  private renderIdle(s: FinderStatus) {
    const c = s.counts;
    return html`
      <div class="block">
        <div class="body-large">${c.trusted} ${c.trusted === 1 ? "photo" : "photos"} with a stamp box to learn from</div>
        <div class="body-medium muted">
          ${c.train} to practise on, ${c.held} kept aside to test with. What helps most is a box you draw yourself (in Review press <b>M</b> and drag a box
          round the stamp) on a photo the app got wrong: it is used even if you then had to type the date. A stamp the app found on its own is only used when
          it read the date you confirmed. Boxes are saved from the moment \u201cKeep a picture of every stamp I confirm\u201d is on (step 1): photos confirmed before
          that have none, and \u201cAdd the dates I already confirmed\u201d fills in the ones that are still open.
        </div>
        ${s.canContinue
          ? html`<div class="opt">
              <div class="text">
                <div class="body-large">Start again from Will Pike's finder</div>
                <div class="body-medium muted">Off: the next run carries on from your finder, so it keeps what it learned before. On: it starts over from the built-in one.</div>
              </div>
              <md-switch ?selected=${this.fromOriginal} @change=${(e: Event) => (this.fromOriginal = (e.target as HTMLElement & { selected: boolean }).selected)}></md-switch>
            </div>`
          : html`<div class="body-medium muted">The next run starts from Will Pike's finder${s.active ? " (your finder here was loaded from a file, so there is nothing of it to carry on from)" : ""}.</div>`}
        <div class="opt">
          <div class="text">
            <div class="body-large">Keep teaching to the end</div>
            <div class="body-medium muted">Off: a run stops early when the score on the tuning photos stops improving for a while. On: it goes on to its last round, and still keeps the best round it found. Stop ends it at any time.</div>
          </div>
          <md-switch ?selected=${this.finish} @change=${(e: Event) => this.setFinish((e.target as HTMLElement & { selected: boolean }).selected)}></md-switch>
        </div>
        <div class="r">
          <md-filled-button ?disabled=${!!this.busy || s.ready !== null} @click=${() => void this.start()}><md-icon slot="icon">school</md-icon>Teach the finder</md-filled-button>
          <md-outlined-button ?disabled=${!!this.busy} @click=${() => void this.importFile()}><md-icon slot="icon">upload_file</md-icon>Use a finder file\u2026</md-outlined-button>
        </div>
        ${s.ready ? html`<div class="body-medium muted">${s.ready}</div>` : nothing}
        <div class="body-small muted">
          Teaching runs a Python program on this PC, so it needs Python 3 and <code>pip install ultralytics huggingface_hub onnx onnxslim</code>. The first time, it
          downloads Will Pike's finder to start from. It can take from several minutes to a few hours depending on the PC (a graphics card helps a lot) and
          you can stop it at any time. Your photos are only read.
        </div>
      </div>`;
  }

  /** The score on the tuning photos after each round, with the score of the finder you started from as a dashed line. */
  private chart(p: FinderProgress) {
    const h = p.history;
    if (h.length < 2) return nothing;
    // null = the script did not say; a score of 0 is a real score and is drawn
    const base: number | null = p.baseMap50;
    const ys = h.map((x) => x[1]);
    const all = base === null ? ys : [...ys, base];
    const lo = Math.max(0, Math.min(...all) - 0.05);
    const hi = Math.min(1, Math.max(...all) + 0.05);
    const span = Math.max(hi - lo, 0.02);
    const maxX = Math.max(p.steps, h[h.length - 1][0], 1);
    const sy = (v: number) => 38 - ((v - lo) / span) * 36;
    const pts = h.map((x) => `${((x[0] / maxX) * 100).toFixed(1)},${sy(x[1]).toFixed(1)}`).join(" ");
    const start = base === null ? nothing : svg`<line x1="0" x2="100" y1=${sy(base).toFixed(1)} y2=${sy(base).toFixed(1)}></line>`;
    return html`<svg class="chart" role="img" viewBox="0 0 100 40" preserveAspectRatio="none" aria-label="How well the finder scores on the tuning photos, round by round">
      ${start}
      <polyline points=${pts}></polyline>
    </svg>`;
  }

  private renderProgress(p: FinderProgress | null) {
    const stage = p?.stage ?? "check";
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
      <div class="body-medium">${this.stopping ? "Stopping\u2026 nothing will be changed." : p?.message || "Working\u2026"}</div>
      ${p && stage === "train"
        ? html`<div class="body-medium muted">${p.etaSec > 0 ? `${wait(p.etaSec)} left at most - ` : ""}${p.noEarlyStop ? "it will not stop early." : "it stops sooner if it stops getting better."}</div>
            ${p.history.length > 0
              ? html`<div class="body-medium">${p.baseMap50 !== null ? `Scores ${pct(p.baseMap50)} on the ${p.heldN} tuning photos to begin with; ` : "Scores "}${pct(p.map50)} now, ${pct(p.best)} at best so far.</div>
                ${this.chart(p)}
                <div class="body-small muted">The dashed line is where it started. The tuning photos only pick the best round; the final before and after test uses other photos.</div>`
              : nothing}`
        : nothing}
      <div class="r">
        <md-outlined-button ?disabled=${this.stopping} @click=${() => void this.stop()}><md-icon slot="icon">stop</md-icon>Stop</md-outlined-button>
        <span class="body-small muted">Stopping changes nothing. You can keep looking at photos meanwhile.</span>
      </div>
    </div>`;
  }

  private renderResult(f: FinderFinished) {
    const close = html`<md-text-button @click=${() => void this.close()}>Close</md-text-button>`;
    if (f.cancelled) {
      return html`<div class="block"><div class="body-large">Stopped</div><div class="body-medium muted">Nothing was changed.</div><div class="r">${close}</div></div>`;
    }
    if (f.error && !f.improved) {
      return html`<div class="block"><div class="body-large bad">It could not finish</div><div class="body-medium">${f.error}</div><div class="r">${close}</div></div>`;
    }
    const wrongBoxes =
      f.extraBefore > 0 || f.extraAfter > 0
        ? ` Boxes where there is no stamp: ${f.extraBefore.toFixed(2)} per photo before, ${f.extraAfter.toFixed(2)} now.`
        : "";
    const numbers = `On the ${f.photosHeld} photos kept aside to test with: score ${pct(f.map50Before)} before, ${pct(f.map50After)} now (how well its boxes match yours); stamps found ${pct(f.recallBefore)} before, ${pct(f.recallAfter)} now.${wrongBoxes}`;
    const caution = "These photos were never used to teach it or to pick its best round, but with so few of them a small gain can still be luck.";
    if (f.switched) {
      return html`<div class="block">
        <div class="body-large good">Better - and now in use</div>
        <div class="body-medium">${numbers}</div>
        <div class="body-small muted">${caution} Taught on ${f.photosTrained} photos in ${Math.max(1, Math.round(f.minutes))} min.</div>
        <div class="r">
          <md-outlined-button ?disabled=${!!this.busy} @click=${() => void this.use(f.previous, true)}><md-icon slot="icon">undo</md-icon>Undo</md-outlined-button>
          <md-text-button ?disabled=${!!this.busy} @click=${() => void this.save(f.finderId)}><md-icon slot="icon">save</md-icon>Save finder.onnx\u2026</md-text-button>
          ${close}
        </div>
      </div>`;
    }
    if (f.improved) {
      return html`<div class="block">
        <div class="body-large">Better, but it could not be switched on</div>
        <div class="body-medium">${numbers}</div>
        ${f.error ? html`<div class="body-medium bad">${f.error}</div>` : nothing}
        <div class="r">${close}</div>
      </div>`;
    }
    return html`<div class="block">
      <div class="body-large">${f.error ? "The new finder was not kept" : "No clear improvement this time"}</div>
      <div class="body-medium">${f.error ?? f.reason}</div>
      <div class="body-medium muted">${numbers}</div>
      ${f.canKeepAnyway
        ? html`<div class="body-small muted">You can still try it. It is saved with your other finders and switched on; the finder you have now stays saved, and \u201cGo back to Will Pike's finder\u201d undoes it.</div>`
        : html`<div class="body-small muted">Your finder was not changed.</div>`}
      <div class="r">
        ${f.canKeepAnyway
          ? html`<md-filled-tonal-button ?disabled=${!!this.busy} @click=${() => void this.keepAnyway()}><md-icon slot="icon">playlist_add_check</md-icon>Use it anyway</md-filled-tonal-button>`
          : nothing}
        ${close}
      </div>
    </div>`;
  }

  private renderFinders(s: FinderStatus) {
    if (s.finders.length === 0 && s.active === null) return nothing;
    return html`<div class="block">
      <div class="body-large">Your finders</div>
      ${s.finders.map(
        (f) => html`<div class="finder">
          <div>
            <div class="body-medium">${when(f.created)}${f.active ? html`<span class="badge">in use</span>` : nothing}</div>
            <div class="body-small muted">${f.note
              ? f.note
              : `${f.photosTrained} photos \u00b7 score ${pct(f.map50Before)} \u2192 ${pct(f.map50After)} on ${f.photosHeld} test photos`}${f.canContinue ? " \u00b7 can be carried on" : ""}</div>
          </div>
          <div class="r">
            ${!f.active ? html`<md-text-button ?disabled=${!!this.busy} @click=${() => void this.use(f.id)}>Use this one</md-text-button>` : nothing}
            <md-text-button ?disabled=${!!this.busy} @click=${() => void this.save(f.id)}>Save finder.onnx\u2026</md-text-button>
            ${!f.active
              ? html`<md-text-button @click=${() => void this.deleteFinder(f.id)}>${this.sure === `del:${f.id}` ? "Really delete?" : "Delete"}</md-text-button>`
              : nothing}
          </div>
        </div>`,
      )}
      ${s.active !== null
        ? html`<div class="r"><md-outlined-button ?disabled=${!!this.busy} @click=${() => void this.use(null)}>Go back to Will Pike's finder</md-outlined-button></div>`
        : nothing}
      <div class="body-small muted">
        To make a finder the built-in one in every future build, save its finder.onnx and upload it to the repository as <code>models/finder.onnx</code>; the build then uses
        that file instead of downloading Will Pike's.
      </div>
    </div>`;
  }
}
customElements.define("finder-card", FinderCard);
