import { LitElement, css, html } from "lit";
import { store } from "../state/store";

/** M3 snackbars, bottom centre. */
export class ToastHost extends LitElement {
  private unsub?: () => void;
  connectedCallback() {
    super.connectedCallback();
    this.unsub = store.subscribe(() => this.requestUpdate());
  }
  disconnectedCallback() {
    this.unsub?.();
    super.disconnectedCallback();
  }
  static styles = css`
    :host {
      position: fixed; left: 50%; bottom: 24px; transform: translateX(-50%);
      display: flex; flex-direction: column; gap: 8px; z-index: 10; pointer-events: none;
    }
    .snack {
      pointer-events: auto;
      display: flex; align-items: center; gap: 8px;
      min-width: 320px; max-width: 640px; min-height: 48px;
      padding: 4px 8px 4px 16px; border-radius: 4px;
      background: var(--md-sys-color-inverse-surface); color: var(--md-sys-color-inverse-on-surface);
      font: 400 14px/20px var(--md-ref-typeface-plain);
      box-shadow: 0 3px 6px rgb(0 0 0 / 0.2);
      animation: rise var(--md-sys-motion-duration-medium) var(--md-sys-motion-easing-emphasized);
    }
    .text { flex: 1; padding: 10px 0; }
    md-text-button { --md-text-button-label-text-color: var(--md-sys-color-inverse-primary); }
    md-icon-button { --md-icon-button-icon-color: var(--md-sys-color-inverse-on-surface); }
    @keyframes rise { from { transform: translateY(16px); opacity: 0; } to { transform: none; opacity: 1; } }
  `;
  render() {
    return html`${store.toasts.map(
      (t) => html`<div class="snack" role="status">
        <span class="text">${t.text}</span>
        ${t.action
          ? html`<md-text-button @click=${() => { t.action?.run(); store.dismiss(t.id); }}>${t.action.label}</md-text-button>`
          : ""}
        <md-icon-button aria-label="Close" @click=${() => store.dismiss(t.id)}><md-icon>close</md-icon></md-icon-button>
      </div>`,
    )}`;
  }
}
customElements.define("toast-host", ToastHost);
