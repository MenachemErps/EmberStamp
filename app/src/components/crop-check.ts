import { LitElement, css, html, nothing } from "lit";
import { errorText } from "../services/api";
import { revokeUrl, toBlobUrl } from "../services/blobs";
import { cropApi } from "../services/crop-api";
import type { PendingCrop } from "../services/crop-api";
import { pretty } from "../services/dates";
import { layout, typescale } from "../theme/shared-styles";

/** How many pictures are brought over at a time (they are small, but there is no reason to hold hundreds). */
const BATCH = 30;

/**
 * The crops the app was not sure about, one at a time: the picture of the stamp, what the app thinks it says, and the date
 * you confirmed. You fix the text if it is wrong and press *Looks right*, or press *Wrong spot* if the picture is not the
 * stamp. Nothing is trained on until you do (a label with a ? is left out), and nothing is changed by looking.
 * Lives inside the Teach the reader card; tells the page (`changed`) every time one is settled so its count stays right.
 */
export class CropCheck extends LitElement {
  static properties = {
    count: { type: Number },
    open: { state: true },
    items: { state: true },
    total: { state: true },
    draft: { state: true },
    url: { state: true },
    busy: { state: true },
    note: { state: true },
  };
  /** How many are waiting, as the page knows it (for the button before it is opened). */
  declare count: number;
  declare open: boolean;
  declare items: PendingCrop[];
  declare total: number;
  /** What is in the text box for the crop on screen. */
  declare draft: string;
  /** The picture on screen, as a `blob:` URL (released when it is replaced). */
  declare url: string | null;
  declare busy: boolean;
  declare note: { text: string; error: boolean } | null;

  constructor() {
    super();
    this.count = 0;
    this.open = false;
    this.items = [];
    this.total = 0;
    this.draft = "";
    this.url = null;
    this.busy = false;
    this.note = null;
  }

  disconnectedCallback() {
    revokeUrl(this.url);
    this.url = null;
    super.disconnectedCallback();
  }

  static styles = [
    typescale,
    layout,
    css`
      :host { display: block; }
      .panel { margin-top: 12px; background: var(--md-sys-color-surface-container); border-radius: var(--md-sys-shape-corner-large); padding: 14px 16px; display: flex; flex-direction: column; gap: 12px; }
      .pic { display: flex; justify-content: center; background: var(--md-sys-color-surface-container-highest); border-radius: var(--md-sys-shape-corner-medium); padding: 14px; min-height: 64px; align-items: center; }
      .pic img { width: min(100%, 520px); height: auto; display: block; }
      .btns { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }
      md-outlined-text-field { width: 100%; }
      .bad { color: var(--md-sys-color-error); }
    `,
  ];

  private async openIt() {
    this.open = true;
    this.note = null;
    await this.load();
  }

  private closeIt() {
    this.open = false;
    this.items = [];
    this.showCurrent();
  }

  private async load() {
    this.busy = true;
    try {
      const r = await cropApi.pending(BATCH);
      this.items = r.items;
      this.total = r.total;
      this.showCurrent();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = false;
    }
  }

  /** Put the first crop's picture and text on screen, and let the last picture go. */
  private showCurrent() {
    revokeUrl(this.url);
    const it = this.items[0];
    this.url = it && it.dataUrl ? toBlobUrl(it.dataUrl) : null;
    this.draft = it ? it.text : "";
  }

  /** One crop is settled (accepted or deleted): tell the page, and bring the next. */
  private async settled() {
    this.items = this.items.slice(1);
    this.total = Math.max(0, this.total - 1);
    this.dispatchEvent(new CustomEvent("changed"));
    if (this.items.length === 0 && this.total > 0) {
      await this.load();
    } else {
      this.showCurrent();
    }
  }

  private async accept() {
    const it = this.items[0];
    if (!it || this.busy) return;
    this.busy = true;
    this.note = null;
    try {
      await cropApi.accept(it.image, this.draft);
      await this.settled();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = false;
    }
  }

  private async deleteCrop() {
    const it = this.items[0];
    if (!it || this.busy) return;
    this.busy = true;
    this.note = null;
    try {
      await cropApi.remove(it.image);
      await this.settled();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = false;
    }
  }

  /** Leave this one for later: it goes to the back of the line. */
  private skip() {
    if (this.items.length < 2 || this.busy) return;
    this.items = [...this.items.slice(1), this.items[0]];
    this.note = null;
    this.showCurrent();
  }

  private onKey(e: KeyboardEvent) {
    if (e.key === "Enter") {
      e.preventDefault();
      void this.accept();
    }
  }

  render() {
    if (!this.open) {
      return html`<md-outlined-button style="margin-top:8px" @click=${() => void this.openIt()}>
        <md-icon slot="icon">fact_check</md-icon>Look at ${this.count} ${this.count === 1 ? "crop" : "crops"} that need a quick look
      </md-outlined-button>`;
    }
    const it = this.items[0];
    return html`<div class="panel" aria-live="polite">
      ${it
        ? html`
            <div class="body-medium muted">${this.total} waiting. Photo: ${it.name}. The date you confirmed: <b>${pretty(it.date)}</b></div>
            <div class="body-small muted">${it.why}</div>
            <div class="pic">
              ${this.url
                ? html`<img src=${this.url} alt="The stamp cut out of the photo" />`
                : html`<span class="body-medium bad">This picture is missing from the folder. You can only delete it.</span>`}
            </div>
            <md-outlined-text-field
              label="What the stamp says"
              supporting-text="Type it the way it is printed, like 7 15 '98. Enter saves."
              .value=${this.draft}
              ?disabled=${!this.url}
              @input=${(e: Event) => (this.draft = (e.target as HTMLInputElement).value)}
              @keydown=${(e: KeyboardEvent) => this.onKey(e)}
            ></md-outlined-text-field>
            <div class="btns">
              <md-filled-button ?disabled=${this.busy || !this.url} @click=${() => void this.accept()}><md-icon slot="icon">check</md-icon>Looks right</md-filled-button>
              <md-outlined-button ?disabled=${this.busy} @click=${() => void this.deleteCrop()}><md-icon slot="icon">delete</md-icon>Wrong spot - delete</md-outlined-button>
              <md-text-button ?disabled=${this.busy || this.items.length < 2} @click=${() => this.skip()}>Skip</md-text-button>
              <md-text-button @click=${() => this.closeIt()}>Close</md-text-button>
            </div>`
        : html`<div class="body-medium">${this.busy ? "Loading\u2026" : this.total > 0 ? "Nothing could be shown." : "All checked. Nothing is waiting."}</div>
            <div class="btns"><md-text-button @click=${() => this.closeIt()}>Close</md-text-button></div>`}
      ${this.note ? html`<div class="body-medium ${this.note.error ? "bad" : ""}" role="status">${this.note.text}</div>` : nothing}
    </div>`;
  }
}
customElements.define("crop-check", CropCheck);
