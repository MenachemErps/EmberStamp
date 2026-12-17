import { LitElement, css, html, nothing } from "lit";
import { undoApi, undoEvents } from "../services/undo-api";
import type { DecisionNotice } from "../services/undo-api";
import { store } from "../state/store";
import { typescale } from "../theme/shared-styles";

/** How long the bar stays after a decision. Ctrl+Z keeps working for as long as the program remembers the decision. */
const SHOW_MS = 25000;

/**
 * Undo for what you decide in Review. After a confirm, a typed date, "no date", or "confirm all that agree", a bar at the
 * bottom says what was just saved and offers Undo; Ctrl+Z on the Review page does the same, even after the bar is gone.
 * Undo puts the photo back as it was - waiting for a check, with the reader's date - and never touches what you did to it
 * afterwards. The memory is in the app (services/undo.rs); this only asks it to undo and shows the answer.
 */
export class UndoBar extends LitElement {
  static properties = { notice: { state: true }, busy: { state: true } };
  declare notice: DecisionNotice | null;
  declare busy: boolean;

  private timer = 0;
  private unlisten: Array<() => void> = [];
  private gone = false;
  private keyHandler = (e: KeyboardEvent) => this.onKey(e);

  constructor() {
    super();
    this.notice = null;
    this.busy = false;
  }

  connectedCallback() {
    super.connectedCallback();
    this.gone = false;
    window.addEventListener("keydown", this.keyHandler);
    void undoEvents.decision((n) => this.show(n)).then((u) => this.hold(u));
  }

  disconnectedCallback() {
    this.gone = true;
    window.removeEventListener("keydown", this.keyHandler);
    window.clearTimeout(this.timer);
    this.unlisten.forEach((u) => u());
    this.unlisten = [];
    super.disconnectedCallback();
  }

  private hold(u: () => void) {
    if (this.gone) u();
    else this.unlisten.push(u);
  }

  private show(n: DecisionNotice) {
    this.notice = n;
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => (this.notice = null), SHOW_MS);
  }

  private hide() {
    window.clearTimeout(this.timer);
    this.notice = null;
  }

  private async undo() {
    if (this.busy) return;
    this.busy = true;
    try {
      const done = await undoApi.undo();
      done.records.forEach((r) => store.upsert(r));
      // Show the photo that was put back (the most recent one, when several were).
      const first = done.records[0];
      if (first) store.select(first.id);
      this.hide();
      store.toast(done.message);
    } catch (e) {
      store.fail(e);
    } finally {
      this.busy = false;
    }
  }

  /** Ctrl+Z on the Review page. The date box keeps the focus after Enter, so it must still work there - unless you are in the
   *  middle of typing a date, when Ctrl+Z is the text box's own undo and is left to it. */
  private onKey(e: KeyboardEvent) {
    if (store.page !== "review") return;
    if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== "z") return;
    const els = e.composedPath().filter((el): el is HTMLElement => el instanceof HTMLElement);
    const field = els.find((el) => el.tagName === "MD-OUTLINED-TEXT-FIELD") as (HTMLElement & { value?: string }) | undefined;
    if (field) {
      const typed = (field.value ?? "").trim();
      if (typed !== "" && typed !== (store.selected?.date ?? "")) return;
    } else if (els.some((el) => el.tagName === "INPUT" || el.tagName === "TEXTAREA")) {
      return;
    }
    e.preventDefault();
    if (!e.repeat) void this.undo();
  }

  static styles = [
    typescale,
    css`
      :host { position: fixed; left: 104px; bottom: 16px; z-index: 20; }
      .bar {
        display: flex; align-items: center; gap: 4px; padding: 4px 4px 4px 16px;
        max-width: min(560px, calc(100vw - 140px)); border-radius: 4px;
        background: var(--md-sys-color-inverse-surface); color: var(--md-sys-color-inverse-on-surface);
        box-shadow: 0 3px 10px rgba(0, 0, 0, 0.3);
      }
      .text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      md-text-button {
        --md-text-button-label-text-color: var(--md-sys-color-inverse-primary);
        --md-text-button-hover-label-text-color: var(--md-sys-color-inverse-primary);
        --md-text-button-focus-label-text-color: var(--md-sys-color-inverse-primary);
        --md-text-button-pressed-label-text-color: var(--md-sys-color-inverse-primary);
      }
      md-icon-button {
        --md-icon-button-icon-color: var(--md-sys-color-inverse-on-surface);
        --md-icon-button-hover-icon-color: var(--md-sys-color-inverse-on-surface);
        --md-icon-button-focus-icon-color: var(--md-sys-color-inverse-on-surface);
        --md-icon-button-pressed-icon-color: var(--md-sys-color-inverse-on-surface);
      }
    `,
  ];

  render() {
    if (!this.notice) return nothing;
    return html`<div class="bar" role="status" aria-live="polite">
      <span class="text body-medium" title=${this.notice.text}>${this.notice.text}</span>
      <md-text-button ?disabled=${this.busy} title="Put it back as it was (Ctrl+Z)" @click=${() => void this.undo()}>Undo</md-text-button>
      <md-icon-button aria-label="Dismiss" title="Dismiss" @click=${() => this.hide()}><md-icon>close</md-icon></md-icon-button>
    </div>`;
  }
}
customElements.define("undo-bar", UndoBar);
