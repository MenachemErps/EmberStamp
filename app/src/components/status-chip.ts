import { LitElement, css, html } from "lit";
import type { DateSource, ReviewStatus } from "../services/types";

const LOOK: Record<ReviewStatus, { icon: string; label: string; tone: string }> = {
  pending: { icon: "hourglass_empty", label: "Waiting", tone: "neutral" },
  ok: { icon: "check_circle", label: "Read", tone: "good" },
  check: { icon: "visibility", label: "Check", tone: "warn" },
  no_stamp: { icon: "block", label: "No stamp", tone: "neutral" },
  confirmed: { icon: "verified", label: "Confirmed", tone: "good" },
  skipped: { icon: "do_not_disturb_on", label: "No date", tone: "neutral" },
  error: { icon: "error", label: "Error", tone: "bad" },
};

const SOURCE: Record<DateSource, string> = {
  none: "",
  stamp: "stamp",
  ai: "AI",
  stamp_ai: "stamp + AI",
  manual: "typed",
};

/** A small M3-style status pill. */
export class StatusChip extends LitElement {
  static properties = { status: {}, source: {}, compact: { type: Boolean } };
  declare status: ReviewStatus;
  declare source: DateSource;
  declare compact: boolean;

  constructor() {
    super();
    this.status = "pending";
    this.source = "none";
    this.compact = false;
  }

  static styles = css`
    :host { display: inline-flex; }
    .chip {
      display: inline-flex; align-items: center; gap: 6px;
      height: 28px; padding: 0 12px 0 8px;
      border-radius: 8px;
      font: 500 12px/16px var(--md-ref-typeface-plain); letter-spacing: 0.4px;
      white-space: nowrap;
      background: var(--md-sys-color-surface-container-high);
      color: var(--md-sys-color-on-surface-variant);
    }
    .chip.compact { height: 24px; padding: 0 6px; gap: 0; }
    .good { background: var(--md-sys-color-primary-container); color: var(--md-sys-color-on-primary-container); }
    .warn { background: var(--md-sys-color-tertiary-container); color: var(--md-sys-color-on-tertiary-container); }
    .bad { background: var(--md-sys-color-error-container); color: var(--md-sys-color-on-error-container); }
    md-icon { font-size: 18px; --md-icon-size: 18px; }
    .src { opacity: 0.75; font-weight: 400; }
  `;

  render() {
    const l = LOOK[this.status] ?? LOOK.pending;
    const src = SOURCE[this.source];
    return html`<span class="chip ${l.tone} ${this.compact ? "compact" : ""}" title=${l.label}>
      <md-icon>${l.icon}</md-icon>
      ${this.compact ? "" : html`${l.label}${src ? html`<span class="src">· ${src}</span>` : ""}`}
    </span>`;
  }
}
customElements.define("status-chip", StatusChip);
