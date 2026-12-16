import { LitElement, css, html, nothing } from "lit";
import { api } from "../services/api";
import { pretty } from "../services/dates";
import { summarize } from "../services/why-summary";
import { store } from "../state/store";
import { layout, typescale } from "../theme/shared-styles";

/** Choose a folder, start reading, watch it go. */
export class ScanPage extends LitElement {
  static properties = { folder: { state: true }, recursive: { state: true }, starting: { state: true } };
  declare folder: string | null;
  declare recursive: boolean;
  declare starting: boolean;
  private unsub?: () => void;

  constructor() {
    super();
    this.folder = null;
    this.recursive = false;
    this.starting = false;
  }

  /** Start from the folder you read last time. */
  private takeLastFolder() {
    if (this.folder == null && store.settings?.lastFolder) {
      this.folder = store.settings.lastFolder;
      this.recursive = store.settings.recursive;
    }
  }

  connectedCallback() {
    super.connectedCallback();
    // Coming back to this page sends no change, so look now as well as on every change.
    this.takeLastFolder();
    this.unsub = store.subscribe(() => {
      this.takeLastFolder();
      this.requestUpdate();
    });
  }
  disconnectedCallback() {
    this.unsub?.();
    super.disconnectedCallback();
  }

  static styles = [
    typescale,
    layout,
    css`
      .hero { display: grid; grid-template-columns: 1fr auto; gap: 24px; align-items: center; }
      .folder {
        display: flex; align-items: center; gap: 12px;
        padding: 12px 16px; border-radius: var(--md-sys-shape-corner-large);
        background: var(--md-sys-color-surface-container-highest);
        min-height: 56px;
      }
      .folder .path { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      .actions { display: flex; gap: 12px; align-items: center; margin-top: 16px; flex-wrap: wrap; }
      md-filled-button { --md-filled-button-container-height: 48px; }
      .stats { display: grid; grid-template-columns: repeat(4, minmax(120px, 1fr)); gap: 12px; margin-top: 20px; }
      .stat { padding: 16px; border-radius: var(--md-sys-shape-corner-large); background: var(--md-sys-color-surface-container); }
      .stat .n { font: 400 32px/40px var(--md-ref-typeface-brand); }
      .stat.good { background: var(--md-sys-color-primary-container); color: var(--md-sys-color-on-primary-container); }
      .stat.warn { background: var(--md-sys-color-tertiary-container); color: var(--md-sys-color-on-tertiary-container); }
      md-linear-progress { width: 100%; margin-top: 16px; --md-linear-progress-track-height: 6px; --md-linear-progress-active-indicator-height: 6px; --md-linear-progress-track-shape: 3px; }
      .why { margin-top: 16px; }
      .why-row { display: flex; align-items: center; gap: 16px; padding: 12px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .why-row:last-child { border-bottom: 0; }
      .why-main { flex: 1; min-width: 0; }
      .why-n { min-width: 48px; text-align: right; font-variant-numeric: tabular-nums; }
      .feed { margin-top: 24px; display: grid; grid-template-columns: repeat(auto-fill, minmax(240px, 1fr)); gap: 12px; }
      .item {
        all: unset; cursor: pointer;
        display: flex; flex-direction: column; gap: 6px;
        padding: 14px 16px; border-radius: var(--md-sys-shape-corner-large);
        background: var(--md-sys-color-surface-container-low);
        border: 1px solid var(--md-sys-color-outline-variant);
      }
      .item:hover { background: var(--md-sys-color-surface-container); }
      .item .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      .how { margin-top: 28px; display: grid; grid-template-columns: repeat(3, 1fr); gap: 12px; }
      .how .card { padding: 20px; }
      .how md-icon { color: var(--md-sys-color-primary); font-size: 28px; --md-icon-size: 28px; }
    `,
  ];

  private async choose() {
    const f = await api.pickFolder("Choose the folder with your scans");
    if (f) this.folder = f;
  }

  private async start() {
    if (!this.folder) return this.choose();
    // A double click would otherwise ask twice (the second is refused, with an error message).
    if (this.starting || store.scanning) return;
    this.starting = true;
    try {
      const n = await api.startScan(this.folder, this.recursive);
      if (n === 0) store.toast("No pictures (JPEG, PNG, TIFF, BMP, WebP) in that folder");
    } catch (e) {
      store.fail(e);
    } finally {
      this.starting = false;
    }
  }

  /** The last 12 photos read so far, newest first (walks back from the end, so a big folder costs
   *  nothing extra on every redraw). */
  private recent() {
    const out = [];
    for (let i = store.records.length - 1; i >= 0 && out.length < 12; i--) {
      const r = store.records[i];
      if (r && r.status !== "pending") out.push(r);
    }
    return out;
  }

  /** Why the photos that need a look are waiting - only once the folder has been read, so the numbers do not jump about. */
  private renderWhy() {
    if (store.scanning) return nothing;
    const groups = summarize(store.records);
    if (!groups.length) return nothing;
    const total = groups.reduce((n, g) => n + g.count, 0);
    return html`<div class="card why">
      <div class="title-medium">Why ${total} ${total === 1 ? "photo is" : "photos are"} waiting for you</div>
      <div class="body-medium muted">The same reason the Review page gives under each stamp, counted. "Look" opens the first photo of a group.</div>
      ${groups.map(
        (g) => html`<div class="why-row">
          <div class="why-main">
            <div class="body-large">${g.label}</div>
            <div class="body-medium muted">${g.hint}</div>
          </div>
          <span class="why-n title-large">${g.count}</span>
          <md-outlined-button @click=${() => { store.select(g.firstId); store.go("review"); }}>Look</md-outlined-button>
        </div>`,
      )}
    </div>`;
  }

  render() {
    const p = store.progress;
    const pct = p.total ? p.done / p.total : 0;
    const recent = this.recent();
    const ai = store.settings?.ai;
    return html`<div class="page">
      <div class="page-header">
        <div class="grow">
          <div class="headline-medium">Date your scans</div>
          <div class="body-large muted">RetroDate finds the orange date in the corner of each print and saves dated copies.</div>
        </div>
      </div>

      <div class="card">
        <div class="folder">
          <md-icon>folder</md-icon>
          <span class="path body-large">${this.folder ?? html`<span class="muted">No folder chosen</span>`}</span>
          <md-filled-tonal-button @click=${this.choose} ?disabled=${store.scanning}>
            <md-icon slot="icon">folder_open</md-icon>Choose
          </md-filled-tonal-button>
        </div>
        <div class="actions">
          <label class="row body-large">
            <md-switch ?selected=${this.recursive} ?disabled=${store.scanning}
              @change=${(e: Event) => (this.recursive = (e.target as HTMLInputElement & { selected: boolean }).selected)}></md-switch>
            Include sub-folders
          </label>
          <span class="spacer"></span>
          ${ai && ai.mode !== "off"
            ? html`<span class="body-medium muted"><md-icon class="icon-inline">auto_awesome</md-icon> AI helper on (${ai.mode === "always" ? "every photo" : "when unsure"})</span>`
            : nothing}
          ${store.scanning
            ? html`<md-outlined-button @click=${() => void api.cancelScan().catch((e) => store.fail(e))}><md-icon slot="icon">stop</md-icon>Stop</md-outlined-button>`
            : html`<md-filled-button ?disabled=${this.starting || store.exporting} @click=${this.start}
                title=${store.exporting ? "Wait for the dated copies to finish saving" : ""}><md-icon slot="icon">play_arrow</md-icon>Start reading</md-filled-button>`}
        </div>
        ${store.scanning || p.total
          ? html`<md-linear-progress .value=${pct} ?indeterminate=${store.scanning && p.done === 0}></md-linear-progress>
              <div class="row body-medium muted" style="margin-top:8px">
                ${p.done} of ${p.total} read${p.aiCalls ? html` \u00b7 ${p.aiCalls} AI calls` : nothing}
              </div>`
          : nothing}
        ${store.records.length
          ? html`<div class="stats">
              <div class="stat good"><div class="n">${store.count("ok", "confirmed")}</div><div class="label-large">Dated</div></div>
              <div class="stat warn"><div class="n">${store.count("check")}</div><div class="label-large">To check</div></div>
              <div class="stat"><div class="n">${store.count("no_stamp", "skipped")}</div><div class="label-large">No stamp</div></div>
              <div class="stat"><div class="n">${store.count("error")}</div><div class="label-large">Couldn't open</div></div>
            </div>`
          : nothing}
      </div>

      ${this.renderWhy()}

      ${recent.length
        ? html`<div class="feed">
            ${recent.map(
              (r) => html`<button class="item" @click=${() => { store.select(r.id); store.go("review"); }}>
                <span class="name title-small">${r.name}</span>
                <span class="body-large">${pretty(r.date)}</span>
                <span class="row">
                  <status-chip .status=${r.status} .source=${r.source}></status-chip>
                  ${r.analysis?.best?.text ? html`<span class="body-small muted mono">${r.analysis.best.text}</span>` : nothing}
                </span>
              </button>`,
            )}
          </div>`
        : html`<div class="how">
            <div class="card"><md-icon>travel_explore</md-icon><div class="title-medium">Looks where stamps are</div>
              <div class="body-medium muted">Along the long edges near the corners of a 4\u00d76 print, turned upright whichever way you scanned it.</div></div>
            <div class="card"><md-icon>pin</md-icon><div class="title-medium">Reads LED digits</div>
              <div class="body-medium muted">Joins the little dashes, straightens italic digits and matches seven-segment shapes.</div></div>
            <div class="card"><md-icon>fact_check</md-icon><div class="title-medium">You stay in charge</div>
              <div class="body-medium muted">Anything unsure waits in Review. Your originals are only changed if you choose that on the Save page (a backup is made first); otherwise dated copies are saved where you choose.</div></div>
          </div>`}
    </div>`;
  }
}
customElements.define("scan-page", ScanPage);
