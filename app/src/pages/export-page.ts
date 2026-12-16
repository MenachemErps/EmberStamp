import { LitElement, css, html, nothing } from "lit";
import { api } from "../services/api";
import type { ExportOptions, Naming, RotationSave } from "../services/types";
import { store } from "../state/store";
import { layout, typescale } from "../theme/shared-styles";

type Switchy = HTMLElement & { selected: boolean };

/** Save dated copies. */
export class ExportPage extends LitElement {
  static properties = { includeUnchecked: { state: true } };
  declare includeUnchecked: boolean;
  private unsub?: () => void;

  constructor() {
    super();
    this.includeUnchecked = false;
  }
  connectedCallback() {
    super.connectedCallback();
    this.unsub = store.subscribe(() => this.requestUpdate());
  }
  disconnectedCallback() {
    this.unsub?.();
    super.disconnectedCallback();
  }

  static styles = [
    typescale,
    layout,
    css`
      .grid { display: grid; grid-template-columns: minmax(420px, 1.2fr) minmax(320px, 1fr); gap: 16px; align-items: start; }
      .folder {
        display: flex; align-items: center; gap: 12px; padding: 12px 16px; min-height: 56px;
        border-radius: var(--md-sys-shape-corner-large); background: var(--md-sys-color-surface-container-highest);
      }
      .folder .path { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      .opt { display: flex; align-items: center; gap: 16px; padding: 12px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .opt:last-child { border-bottom: 0; }
      .opt .text { flex: 1; }
      md-outlined-select { min-width: 220px; }
      .count { font: 400 45px/52px var(--md-ref-typeface-brand); }
      md-linear-progress { width: 100%; }
      .result { padding: 6px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .err { color: var(--md-sys-color-error); }
    `,
  ];

  private get opts(): ExportOptions | null {
    return store.settings?.export ?? null;
  }

  private set(patch: Partial<ExportOptions>) {
    const s = store.settings;
    if (!s) return;
    void store.saveSettings({ ...s, export: { ...s.export, ...patch } });
  }

  private async chooseOut() {
    const f = await api.pickFolder("Where should the dated copies go?");
    if (f) this.set({ outputDir: f, inPlace: false });
  }

  private async go() {
    const o = this.opts;
    if (!o) return;
    // One save at a time, and not while a folder is being read (the list of photos is replaced).
    if (store.exporting || store.scanning) return;
    if (!o.inPlace && !o.outputDir) return this.chooseOut();
    try {
      store.exporting = true;
      store.exportSummary = null;
      store.exportProgress = null;
      store.toast("Saving\u2026");
      await api.exportPhotos(o, this.includeUnchecked);
    } catch (e) {
      store.exporting = false;
      store.fail(e);
    }
  }

  render() {
    const o = this.opts;
    if (!o) return html``;
    let ready = 0;
    let unchecked = 0;
    let turned = 0;
    for (const r of store.records) {
      if (!r || !r.date) continue;
      const done = r.status === "ok" || r.status === "confirmed";
      const check = r.status === "check";
      if (done) ready++;
      if (check) unchecked++;
      if (r.rotation % 360 !== 0 && (done || (this.includeUnchecked && check))) turned++;
    }
    const n = ready + (this.includeUnchecked ? unchecked : 0);
    const p = store.exportProgress;
    const sum = store.exportSummary;
    return html`<div class="page">
      <div class="page-header"><div class="grow">
        <div class="headline-medium">Save dated copies</div>
        <div class="body-large muted">The date goes into the file (EXIF) and the file's own date, so photo libraries sort it right. A photo you turned is saved turned.</div>
      </div></div>
      <div class="grid">
        <div class="card">
          <div class="title-medium" style="margin-bottom:12px">Where</div>
          <div class="folder">
            <md-icon>${o.inPlace ? "edit_document" : "drive_folder_upload"}</md-icon>
            <span class="path body-large">${o.inPlace ? "Change the originals (each is backed up in a .emberstamp-backups folder first)" : o.outputDir ?? html`<span class="muted">Choose a folder for the copies</span>`}</span>
            <md-filled-tonal-button ?disabled=${store.exporting} @click=${this.chooseOut}>Choose</md-filled-tonal-button>
          </div>
          <div class="opt">
            <div class="text"><div class="body-large">File names</div><div class="body-medium muted">${o.inPlace ? "Not used while you change the originals: each keeps its own name (a renamed file would be a new file beside the untouched original)." : "Keep the scan's name, or put the date first so files sort by date."}</div></div>
            <md-outlined-select ?disabled=${o.inPlace} .value=${o.naming} @change=${(e: Event) => this.set({ naming: (e.target as HTMLSelectElement).value as Naming })}>
              <md-select-option value="keep"><div slot="headline">Keep the name</div></md-select-option>
              <md-select-option value="date_prefix"><div slot="headline">1998-07-15_name</div></md-select-option>
            </md-outlined-select>
          </div>
          <div class="opt">
            <div class="text"><div class="body-large">Saving the turn</div>
              <div class="body-medium muted">For photos you turned in Review. Automatic turns a PNG in the picture itself (lossless, shows right in every viewer) and tags a JPEG (lossless, every viewer and photo library honours it). Turning a JPEG's picture re-saves it at high quality, which loses a little.</div></div>
            <md-outlined-select .value=${o.rotationSave ?? "auto"} @change=${(e: Event) => this.set({ rotationSave: (e.target as HTMLSelectElement).value as RotationSave })}>
              <md-select-option value="auto"><div slot="headline">Automatic</div></md-select-option>
              <md-select-option value="pixels"><div slot="headline">Turn the picture itself</div></md-select-option>
              <md-select-option value="tag"><div slot="headline">Tag only</div></md-select-option>
            </md-outlined-select>
          </div>
          ${this.toggle("Write the date inside the file", "EXIF DateTimeOriginal for JPEG and PNG, without re-compressing the picture. (A tag-only turn needs this on.)", o.writeExif, (v) => this.set({ writeExif: v }))}
          ${this.toggle("Set the file's date", "Modified date = photo date (noon, one second apart to keep scan order).", o.setFileTime, (v) => this.set({ setFileTime: v }))}
          ${this.toggle(
            "A folder per year",
            o.inPlace ? "Not used while you change the originals: they stay where they are." : "Copies go into 1998\\, 1999\\ \u2026",
            o.yearFolders,
            (v) => this.set({ yearFolders: v }),
            o.inPlace,
          )}
          ${this.toggle("Change the originals instead", "Not recommended. Each original is backed up first, in one .emberstamp-backups folder beside the photos, and the backup is checked. A backup that is already there is never replaced.", o.inPlace, (v) => this.set({ inPlace: v }))}
        </div>
        <div class="card filled col">
          <div class="body-large muted">Ready to save</div>
          <div class="count">${n}</div>
          ${turned ? html`<div class="body-medium muted">${turned} of them ${turned === 1 ? "is" : "are"} turned and will be saved that way.</div>` : nothing}
          <label class="row body-medium">
            <md-checkbox ?checked=${this.includeUnchecked} @change=${(e: Event) => (this.includeUnchecked = (e.target as HTMLInputElement).checked)}></md-checkbox>
            Also save ${unchecked} photo${unchecked === 1 ? "" : "s"} still marked "check"
          </label>
          <md-filled-button ?disabled=${store.exporting || store.scanning || n === 0} @click=${this.go}
            title=${store.scanning ? "Wait for the folder to finish reading" : ""}>
            <md-icon slot="icon">save</md-icon>Save ${n} photo${n === 1 ? "" : "s"}
          </md-filled-button>
          ${store.exporting && p ? html`<md-linear-progress .value=${p.done / Math.max(1, p.total)}></md-linear-progress>
            <div class="body-small muted">${p.done} / ${p.total}</div>` : nothing}
          ${sum
            ? html`<div class="body-large">${sum.written} saved${sum.failed ? html`, <span class="err">${sum.failed} failed</span>` : ""}${sum.withNotes ? `, ${sum.withNotes} with notes` : ""}</div>
                ${sum.outputDir ? html`<md-outlined-button @click=${() => void api.reveal(sum.outputDir ?? "").catch((e) => store.fail(e))}><md-icon slot="icon">folder_open</md-icon>Open folder</md-outlined-button>` : nothing}
                <div>
                  ${sum.results.filter((r) => r.error || r.note).slice(0, 50).map(
                    (r) => html`<div class="result body-small"><b>${r.source.split(/[\\\\/]/).pop()}</b>
                      <span class=${r.error ? "err" : "muted"}>${r.error ?? r.note}</span></div>`,
                  )}
                </div>`
            : nothing}
        </div>
      </div>
    </div>`;
  }

  private toggle(title: string, help: string, value: boolean, onChange: (v: boolean) => void, disabled = false) {
    return html`<div class="opt">
      <div class="text"><div class="body-large">${title}</div><div class="body-medium muted">${help}</div></div>
      <md-switch ?selected=${value} ?disabled=${disabled} @change=${(e: Event) => onChange((e.target as Switchy).selected)}></md-switch>
    </div>`;
  }
}
customElements.define("export-page", ExportPage);
