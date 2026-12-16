import { LitElement, css, html, nothing } from "lit";
import { api, errorText } from "../services/api";
import { workApi, workEvents } from "../services/work-api";
import type { SavedWorkOffer } from "../services/work-api";
import { store } from "../state/store";
import { layout, typescale } from "../theme/shared-styles";

/**
 * After a folder has been read: "you already did some review work on photos in this folder - bring it back?"
 * The program remembers the dates you confirmed, the photos you left without a date and the turns you gave (see
 * services/saved_work.rs). Nothing is brought back without your yes, and a photo you have already decided about in
 * this session keeps what you decided. Lives in the app shell, so it shows on whichever page you are on; it is never shown when
 * remembering is switched off (Settings > Your work).
 */
export class WorkOfferBanner extends LitElement {
  static properties = {
    offer: { state: true },
    busy: { state: true },
    note: { state: true },
  };
  declare offer: SavedWorkOffer | null;
  declare busy: boolean;
  declare note: string | null;

  private unlisten: Array<() => void> = [];
  private gone = false;

  constructor() {
    super();
    this.offer = null;
    this.busy = false;
    this.note = null;
  }

  connectedCallback() {
    super.connectedCallback();
    this.gone = false;
    void workEvents
      .scanStarted(() => {
        this.offer = null;
        this.note = null;
      })
      .then((u) => this.hold(u));
    void workEvents
      .scanFinished((f) => {
        if (!f.cancelled) void this.look();
      })
      .then((u) => this.hold(u));
  }

  disconnectedCallback() {
    this.gone = true;
    this.unlisten.forEach((u) => u());
    this.unlisten = [];
    super.disconnectedCallback();
  }

  private hold(u: () => void) {
    if (this.gone) u();
    else this.unlisten.push(u);
  }

  /** Ask whether there is anything to bring back (it also answers "no" when remembering is off). */
  private async look() {
    try {
      this.offer = await workApi.check();
      this.note = null;
    } catch {
      // an offer is a courtesy: if it cannot be worked out, the folder is simply read fresh, as before
      this.offer = null;
    }
  }

  private async bring() {
    if (this.busy) return;
    this.busy = true;
    this.note = null;
    try {
      const done = await workApi.restore();
      // the photos changed in the backend: take the new list
      const recs = await api.getRecords();
      recs.forEach((r) => store.upsert(r));
      this.offer = null;
      store.toast(`Brought back your work on ${done.total} ${done.total === 1 ? "photo" : "photos"}.`);
    } catch (e) {
      this.note = errorText(e);
    } finally {
      this.busy = false;
    }
  }

  private notNow() {
    this.offer = null;
    this.note = null;
  }

  private describe(o: SavedWorkOffer): string {
    const parts: string[] = [];
    if (o.confirmed) parts.push(`${o.confirmed} confirmed ${o.confirmed === 1 ? "date" : "dates"}`);
    if (o.skipped) parts.push(`${o.skipped} ${o.skipped === 1 ? "photo" : "photos"} you left without a date`);
    if (o.turned) parts.push(`${o.turned} ${o.turned === 1 ? "turn" : "turns"}`);
    return parts.join(", ");
  }

  static styles = [
    typescale,
    layout,
    css`
      :host { position: fixed; right: 16px; bottom: 16px; z-index: 40; max-width: min(460px, calc(100vw - 32px)); }
      .box {
        background: var(--md-sys-color-secondary-container); color: var(--md-sys-color-on-secondary-container);
        border-radius: var(--md-sys-shape-corner-large); padding: 16px 18px; display: flex; flex-direction: column; gap: 10px;
        box-shadow: 0 2px 14px rgb(0 0 0 / 0.28);
      }
      .r { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
      .bad { color: var(--md-sys-color-error); }
    `,
  ];

  render() {
    const o = this.offer;
    if (!o) return nothing;
    return html`<div class="box" role="alert" aria-live="polite">
      <div class="title-small">You already reviewed some of these photos</div>
      <div class="body-medium">
        Emberstamp remembers your work: ${this.describe(o)} on ${o.total} of the photos in this folder. Bring it back?
        Photos you had not decided about are read fresh, and nothing is changed in your photo files.
      </div>
      ${this.note ? html`<div class="body-small bad" role="status">${this.note}</div>` : nothing}
      <div class="r">
        <md-filled-button ?disabled=${this.busy} @click=${() => void this.bring()}><md-icon slot="icon">history</md-icon>Bring it back</md-filled-button>
        <md-text-button ?disabled=${this.busy} @click=${() => this.notNow()}>Not now</md-text-button>
      </div>
      <div class="body-small">You can switch this off in Settings > Your work.</div>
    </div>`;
  }
}
customElements.define("work-offer", WorkOfferBanner);
