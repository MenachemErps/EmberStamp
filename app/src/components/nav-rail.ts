import { LitElement, css, html } from "lit";
import { store, type Page } from "../state/store";

const DESTINATIONS: Array<{ page: Page; icon: string; label: string }> = [
  { page: "scan", icon: "document_scanner", label: "Scan" },
  { page: "review", icon: "rate_review", label: "Review" },
  { page: "export", icon: "save", label: "Save" },
  { page: "settings", icon: "settings", label: "Settings" },
];

/** M3 navigation rail: FAB on top, destinations with a pill-shaped active indicator. */
export class NavRail extends LitElement {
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
      display: flex; flex-direction: column; align-items: center;
      width: 88px; padding: 20px 0; gap: 4px;
      background: var(--md-sys-color-surface);
    }
    .brand {
      width: 56px; height: 56px; margin-bottom: 8px;
      display: grid; place-items: center;
    }
    md-fab { margin-bottom: 28px; }
    nav { display: flex; flex-direction: column; gap: 12px; }
    button {
      all: unset; cursor: pointer;
      display: flex; flex-direction: column; align-items: center; gap: 4px;
      width: 80px;
      color: var(--md-sys-color-on-surface-variant);
      font: 500 12px/16px var(--md-ref-typeface-plain); letter-spacing: 0.5px;
    }
    .indicator {
      position: relative;
      width: 56px; height: 32px; border-radius: 16px;
      display: grid; place-items: center;
      transition: background-color var(--md-sys-motion-duration-short) var(--md-sys-motion-easing-standard);
    }
    button:hover .indicator { background: color-mix(in srgb, var(--md-sys-color-on-surface) 8%, transparent); }
    button:focus-visible .indicator { outline: 2px solid var(--md-sys-color-secondary); outline-offset: 2px; }
    button[aria-current="page"] { color: var(--md-sys-color-on-surface); }
    button[aria-current="page"] .indicator {
      background: var(--md-sys-color-secondary-container);
      color: var(--md-sys-color-on-secondary-container);
    }
    button[aria-current="page"] md-icon { font-variation-settings: "FILL" 1; }
    .badge {
      position: absolute; top: -2px; right: 6px;
      min-width: 16px; height: 16px; padding: 0 4px; border-radius: 8px;
      background: var(--md-sys-color-error); color: var(--md-sys-color-on-error);
      font: 500 11px/16px var(--md-ref-typeface-plain); text-align: center;
    }
    .grow { flex: 1; }
  `;

  render() {
    const toCheck = store.count("check", "no_stamp");
    return html`
      <div class="brand" title="Emberstamp">${logo()}</div>
      <md-fab size="medium" variant="primary" aria-label="Open a folder" title="Open a folder"
        @click=${() => store.go("scan")}>
        <md-icon slot="icon">folder_open</md-icon>
      </md-fab>
      <nav>
        ${DESTINATIONS.map(
          (d) => html`<button aria-current=${store.page === d.page ? "page" : "false"} @click=${() => store.go(d.page)}>
            <span class="indicator">
              <md-icon>${d.icon}</md-icon>
              ${d.page === "review" && toCheck > 0 ? html`<span class="badge">${toCheck > 99 ? "99+" : toCheck}</span>` : ""}
            </span>
            ${d.label}
          </button>`,
        )}
      </nav>
      <div class="grow"></div>
    `;
  }
}

/** The Emberstamp mark: a glowing seven-segment "8" on a rounded square. */
export function logo(size = 40) {
  return html`<svg width=${size} height=${size} viewBox="0 0 48 48" aria-hidden="true">
    <defs>
      <radialGradient id="glow" cx="50%" cy="50%" r="60%">
        <stop offset="0%" stop-color="#ffb26b" />
        <stop offset="100%" stop-color="#e8590c" />
      </radialGradient>
    </defs>
    <rect x="2" y="2" width="44" height="44" rx="14" fill="var(--md-sys-color-inverse-surface)" />
    <g fill="url(#glow)">
      <rect x="17" y="9" width="14" height="3.4" rx="1.7" />
      <rect x="17" y="22.3" width="14" height="3.4" rx="1.7" />
      <rect x="17" y="35.6" width="14" height="3.4" rx="1.7" />
      <rect x="13" y="12.6" width="3.4" height="9" rx="1.7" />
      <rect x="31.6" y="12.6" width="3.4" height="9" rx="1.7" />
      <rect x="13" y="26" width="3.4" height="9" rx="1.7" />
      <rect x="31.6" y="26" width="3.4" height="9" rx="1.7" />
    </g>
  </svg>`;
}
customElements.define("nav-rail", NavRail);
