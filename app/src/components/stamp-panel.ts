import { LitElement, css, html, nothing } from "lit";
import type { PhotoRecord, StampViews } from "../services/types";

/** The stamp enlarged and upright, what each reader said, and the four corners to pick from. */
export class StampPanel extends LitElement {
  static properties = {
    record: { attribute: false },
    views: { attribute: false },
    loading: { type: Boolean },
  };
  declare record: PhotoRecord | null;
  declare views: StampViews | null;
  declare loading: boolean;

  constructor() {
    super();
    this.record = null;
    this.views = null;
    this.loading = false;
  }

  static styles = css`
    :host { display: block; }
    .stamp {
      border-radius: var(--md-sys-shape-corner-large);
      background: #111; overflow: hidden;
      display: grid; place-items: center; min-height: 96px;
    }
    .stamp img { display: block; max-width: 100%; max-height: 180px; image-rendering: auto; }
    .empty { color: #bbb; font: 400 14px/20px var(--md-ref-typeface-plain); padding: 24px; text-align: center; }
    .reads { display: flex; flex-wrap: wrap; gap: 8px; margin: 12px 0 4px; }
    .read {
      display: inline-flex; align-items: center; gap: 8px;
      padding: 6px 12px; border-radius: 8px;
      background: var(--md-sys-color-surface-container-high);
      font: 400 13px/18px var(--md-ref-typeface-plain);
    }
    .read b { font-weight: 600; }
    .mono { font-family: "Cascadia Mono", Consolas, ui-monospace, monospace; letter-spacing: 1px; }
    .bar { width: 48px; height: 4px; border-radius: 2px; background: var(--md-sys-color-surface-container-highest); overflow: hidden; }
    .bar > i { display: block; height: 100%; background: var(--md-sys-color-primary); }
    .why {
      display: flex; align-items: flex-start; gap: 8px; margin: 8px 0 4px; padding: 8px 12px; border-radius: 8px;
      background: var(--md-sys-color-secondary-container); color: var(--md-sys-color-on-secondary-container);
      font: 400 13px/18px var(--md-ref-typeface-plain);
    }
    .why md-icon { flex: none; --md-icon-size: 18px; font-size: 18px; }
    h3 { font: 500 14px/20px var(--md-ref-typeface-plain); letter-spacing: 0.1px; margin: 16px 0 8px; color: var(--md-sys-color-on-surface-variant); }
    .corners { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
    .corner {
      position: relative; border-radius: var(--md-sys-shape-corner-medium); overflow: hidden;
      background: #111; border: 2px solid transparent; cursor: pointer; padding: 0;
    }
    .corner:hover { border-color: var(--md-sys-color-outline); }
    .corner.chosen { border-color: var(--ember-ink); }
    .corner img { display: block; width: 100%; }
    .corner span {
      position: absolute; left: 6px; top: 6px; padding: 2px 8px; border-radius: 6px;
      background: rgb(0 0 0 / 0.6); color: #fff; font: 500 11px/16px var(--md-ref-typeface-plain);
    }
  `;

  private pickCorner(index: number) {
    this.dispatchEvent(new CustomEvent<{ index: number }>("read-corner", { detail: { index }, bubbles: true, composed: true }));
  }

  render() {
    const rec = this.record;
    const v = this.views;
    const best = rec?.analysis?.best ?? null;
    const ai = rec?.ai ?? null;
    // Why the photo is waiting in Review, in the engine's own words (the same sentence the log's `verdict:` line has).
    const why = rec && rec.status === "check" ? (rec as PhotoRecord & { why?: string | null }).why ?? null : null;
    return html`
      <div class="stamp">
        ${v?.stamp
          ? html`<img src=${v.stamp.dataUrl} alt="The date stamp, enlarged" />`
          : html`<div class="empty">${this.loading ? "Loading…" : "No stamp found - pick a corner below or drag a box on the photo"}</div>`}
      </div>
      <div class="reads">
        ${best
          ? html`<span class="read" title="Stamp reader">
              <md-icon>memory</md-icon><span class="mono">${best.text || "—"}</span>
              ${best.date ? html`<b>${best.date}</b>` : nothing}
              <span class="bar" title="confidence ${Math.round(best.confidence * 100)}%"><i style="width:${Math.round(best.confidence * 100)}%"></i></span>
            </span>`
          : nothing}
        ${best && best.alternatives.length
          ? html`<span class="read" title="Other dates the same text could mean"><md-icon>swap_horiz</md-icon>${best.alternatives.join(" · ")}</span>`
          : nothing}
        ${ai
          ? html`<span class="read" title=${ai.raw}>
              <md-icon>auto_awesome</md-icon>
              ${ai.error ? html`<span>${ai.error}</span>` : html`<span class="mono">${ai.text ?? "nothing"}</span>${ai.date ? html`<b>${ai.date}</b>` : nothing}`}
            </span>`
          : nothing}
      </div>
      ${why
        ? html`<div class="why" role="note"><md-icon>help</md-icon><span>Why it is waiting for you: ${why}.</span></div>`
        : nothing}
      ${v && v.corners.length
        ? html`<h3>Corners</h3>
            <div class="corners">
              ${v.corners.map(
                (c, i) => html`<button class="corner ${best && best.corner === c.corner ? "chosen" : ""}" title="Read this corner"
                  @click=${() => this.pickCorner(i)}>
                  <img src=${c.dataUrl} alt=${c.label} /><span>${c.label}</span>
                </button>`,
              )}
            </div>`
        : nothing}
    `;
  }
}
customElements.define("stamp-panel", StampPanel);
