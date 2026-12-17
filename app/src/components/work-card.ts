import { LitElement, css, html, nothing } from "lit";
import { api, errorText } from "../services/api";
import { workApi } from "../services/work-api";
import type { WorkStatus } from "../services/work-api";
import { layout, typescale } from "../theme/shared-styles";

type Switchy = HTMLElement & { selected: boolean };

/**
 * Settings > Your work: whether RetroDate remembers the dates you confirm, the photos you leave without a date and the turns
 * you give, so that reading a folder again can offer to bring them back. On by default; this is where it is switched off, and
 * where what was kept is forgotten. It is also where everything RetroDate keeps can be copied to a folder you choose.
 */
export class WorkCard extends LitElement {
  static properties = {
    status: { state: true },
    note: { state: true },
    sure: { state: true },
    busy: { state: true },
  };
  declare status: WorkStatus | null;
  declare note: { text: string; error: boolean } | null;
  /** The risky action waiting for a second click. */
  declare sure: boolean;
  declare busy: boolean;

  constructor() {
    super();
    this.status = null;
    this.note = null;
    this.sure = false;
    this.busy = false;
  }

  connectedCallback() {
    super.connectedCallback();
    void this.refresh();
  }

  private async refresh() {
    try {
      this.status = await workApi.status();
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    }
  }

  /** The switch is "remember my review work": on = remembered and offered back, off = neither. */
  private async switchRemember(ev: Event) {
    const sw = ev.target as Switchy;
    const on = sw.selected;
    try {
      await workApi.setOff(!on);
      this.note = {
        text: on
          ? "On. From now on your confirmed dates, photos left without a date and turns are remembered."
          : "Off. Nothing new is remembered and nothing is offered. What was kept before is still there until you forget it.",
        error: false,
      };
    } catch (e) {
      sw.selected = !on;
      this.note = { text: errorText(e), error: true };
    }
    await this.refresh();
  }

  private async forgetAll() {
    if (this.busy) return;
    if (!this.sure) {
      this.sure = true;
      return;
    }
    this.sure = false;
    this.busy = true;
    try {
      await workApi.forget();
      this.note = { text: "Forgotten. Nothing is kept about the photos you reviewed.", error: false };
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = false;
      await this.refresh();
    }
  }

  /** Copy everything RetroDate keeps into a new folder inside one you choose. Nothing is changed or removed. */
  private async backUp() {
    if (this.busy) return;
    const dest = await api.pickFolder("Choose a folder for the backup (not inside RetroDate's own data folder)");
    if (!dest) return;
    this.busy = true;
    this.sure = false;
    this.note = { text: "Copying\u2026", error: false };
    try {
      const b = await workApi.backup(dest);
      this.note = { text: `Saved ${b.files} ${b.files === 1 ? "file" : "files"} to ${b.folder}`, error: false };
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = false;
    }
  }

  static styles = [
    typescale,
    layout,
    css`
      :host { display: block; }
      h2 { margin: 0 0 4px; }
      .opt { display: flex; align-items: center; gap: 16px; padding: 14px 0; border-bottom: 1px solid var(--md-sys-color-outline-variant); }
      .opt:last-child { border-bottom: 0; }
      .opt .text { flex: 1; min-width: 0; }
      .r { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
      .bad { color: var(--md-sys-color-error); }
    `,
  ];

  render() {
    const s = this.status;
    return html`<div class="card">
      <h2 class="title-large">Remember my review work</h2>
      <div class="body-medium muted">
        When you read a folder again, or come back another day, the photos start from scratch. With this on, RetroDate keeps the
        dates you confirmed, the photos you left without a date and the turns you gave them. After you read a folder it asks whether
        to bring them back - nothing returns without your yes, a photo you have already decided about this time keeps what you
        decided, and a photo whose file has changed since is left alone. Photos you had not decided about are read fresh, so a better
        reader or new settings still help them. Only where on which scan and what you decided is kept - no pictures - and your photo
        files are never touched.
      </div>
      ${s
        ? html`<div class="opt">
            <div class="text">
              <div class="body-large">Remember my review work and offer to bring it back</div>
              <div class="body-medium muted">${s.saved} ${s.saved === 1 ? "photo has" : "photos have"} a remembered decision.${s.off ? " Remembering is off." : ""}</div>
            </div>
            <md-switch ?selected=${!s.off} @change=${(ev: Event) => void this.switchRemember(ev)}></md-switch>
          </div>`
        : html`<div class="body-medium muted" style="padding-top:12px">Loading\u2026</div>`}
      <div class="r" style="padding-top:12px">
        <md-outlined-button ?disabled=${this.busy || !s || s.saved === 0} @click=${() => void this.forgetAll()}>
          <md-icon slot="icon">delete_sweep</md-icon>${this.sure ? "Really forget all of it?" : "Forget what was kept"}
        </md-outlined-button>
        ${this.sure ? html`<md-text-button @click=${() => (this.sure = false)}>No</md-text-button>` : nothing}
      </div>
      <div class="opt" style="margin-top:12px">
        <div class="text">
          <div class="body-large">Back up everything RetroDate keeps</div>
          <div class="body-medium muted">
            Copies your settings, the readers and finders you taught, your remembered review work and the pictures of your confirmed
            stamps into a new folder inside one you choose. Nothing is changed or removed, and the log and the finder's training set
            are left out. A teaching folder you chose yourself, outside RetroDate's own folder, is not part of it - copy that one
            yourself. To go back to a backup, close RetroDate and copy the files from the backup folder into RetroDate's data
            folder (your settings folder, named io.github.menachemerps.retrodate).
          </div>
        </div>
        <md-outlined-button ?disabled=${this.busy} @click=${() => void this.backUp()}><md-icon slot="icon">backup</md-icon>Back up\u2026</md-outlined-button>
      </div>
      ${this.note ? html`<div class="body-medium ${this.note.error ? "bad" : ""}" style="padding-top:8px" role="status">${this.note.text}</div>` : nothing}
    </div>`;
  }
}
customElements.define("work-card", WorkCard);
