import { LitElement, css, html } from "lit";
import { store } from "./state/store";
import "./components/nav-rail";
import "./components/status-chip";
import "./components/photo-stage";
import "./components/stamp-panel";
import "./components/toast-host";
import "./components/undo-bar";
import "./components/work-offer";
import "./pages/scan-page";
import "./pages/review-page";
import "./pages/export-page";
import "./pages/settings-page";

/** Root layout: navigation rail + the current page. */
export class RetroApp extends LitElement {
  private unsub?: () => void;

  connectedCallback() {
    super.connectedCallback();
    this.unsub = store.subscribe(() => this.requestUpdate());
    void store.init();
  }
  disconnectedCallback() {
    this.unsub?.();
    super.disconnectedCallback();
  }

  static styles = css`
    :host { display: grid; grid-template-columns: 88px 1fr; height: 100vh; background: var(--md-sys-color-surface); }
    main { min-width: 0; min-height: 0; overflow: hidden; }
    main > * { height: 100%; animation: enter var(--md-sys-motion-duration-medium) var(--md-sys-motion-easing-emphasized); }
    @keyframes enter { from { opacity: 0; transform: translateY(8px); } to { opacity: 1; transform: none; } }
  `;

  render() {
    let page;
    switch (store.page) {
      case "review":
        page = html`<review-page></review-page>`;
        break;
      case "export":
        page = html`<export-page></export-page>`;
        break;
      case "settings":
        page = html`<settings-page></settings-page>`;
        break;
      default:
        page = html`<scan-page></scan-page>`;
    }
    return html`<nav-rail></nav-rail><main>${page}</main><toast-host></toast-host><undo-bar></undo-bar><work-offer></work-offer>`;
  }
}
customElements.define("retro-app", RetroApp);
