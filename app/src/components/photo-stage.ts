import { LitElement, css, html, svg, nothing, type PropertyValues } from "lit";
import type { PhotoRecord, Preview, Rect } from "../services/types";

/**
 * The scan with what the reader did drawn on top: the search windows (dashed), the stamp it
 * chose (ember outline) and the AI helper's pick. In marking mode you drag a box round the
 * stamp; the box is reported in full-scan pixels whatever way the photo is turned.
 */
export class PhotoStage extends LitElement {
  static properties = {
    record: { attribute: false },
    preview: { attribute: false },
    marking: { type: Boolean },
    drag: { state: true },
  };
  declare record: PhotoRecord | null;
  declare preview: Preview | null;
  declare marking: boolean;
  declare drag: { x0: number; y0: number; x1: number; y1: number } | null;

  constructor() {
    super();
    this.record = null;
    this.preview = null;
    this.marking = false;
    this.drag = null;
  }

  /** A box half-drawn when marking is cancelled (Esc) or the photo changes is thrown away, so it
   *  can never be read against the wrong photo. */
  protected willUpdate(changed: PropertyValues<this>) {
    if (this.drag && (changed.has("marking") || changed.has("preview")) && (!this.marking || changed.has("preview"))) {
      this.drag = null;
    }
    if (this.drag && changed.has("record")) {
      const before = changed.get("record") as PhotoRecord | null | undefined;
      if (before && this.record && (before.id !== this.record.id || before.path !== this.record.path)) this.drag = null;
    }
  }

  static styles = css`
    :host { display: block; position: relative; min-height: 200px; }
    .frame {
      position: absolute; inset: 0;
      display: grid; place-items: center;
      background: var(--md-sys-color-surface-container-lowest);
      border-radius: var(--md-sys-shape-corner-large);
      overflow: hidden;
    }
    svg { width: 100%; height: 100%; display: block; touch-action: none; }
    svg.marking { cursor: crosshair; }
    .window { fill: none; stroke: var(--md-sys-color-outline); stroke-width: 1.5; stroke-dasharray: 6 5; }
    .print { fill: none; stroke: var(--md-sys-color-outline-variant); stroke-width: 1; }
    .stamp { fill: rgb(255 138 42 / 0.12); stroke: var(--ember-ink); stroke-width: 3; }
    .alt { fill: none; stroke: var(--ember-ink); stroke-width: 1.5; stroke-dasharray: 3 4; opacity: 0.7; }
    .ai { fill: none; stroke: var(--md-sys-color-tertiary); stroke-width: 3; stroke-dasharray: 10 6; }
    .dragbox { fill: color-mix(in srgb, var(--md-sys-color-primary) 18%, transparent); stroke: var(--md-sys-color-primary); stroke-width: 2; }
    .placeholder { color: var(--md-sys-color-on-surface-variant); display: flex; flex-direction: column; align-items: center; gap: 12px; }
    .hint {
      position: absolute; top: 12px; left: 50%; transform: translateX(-50%);
      padding: 6px 14px; border-radius: 16px;
      background: var(--md-sys-color-inverse-surface); color: var(--md-sys-color-inverse-on-surface);
      font: 500 12px/16px var(--md-ref-typeface-plain); pointer-events: none;
    }
  `;

  private toImage(ev: PointerEvent): { x: number; y: number } | null {
    const g = this.renderRoot.querySelector("g.content") as SVGGElement | null;
    const m = g?.getScreenCTM();
    if (!g || !m || !this.preview) return null;
    const p = new DOMPoint(ev.clientX, ev.clientY).matrixTransform(m.inverse());
    const clamp = (v: number, hi: number) => Math.max(0, Math.min(hi, v));
    return { x: clamp(p.x, this.preview.width), y: clamp(p.y, this.preview.height) };
  }

  private down(ev: PointerEvent) {
    if (!this.marking || ev.button !== 0) return;
    const p = this.toImage(ev);
    if (!p) return;
    (ev.currentTarget as Element).setPointerCapture(ev.pointerId);
    this.drag = { x0: p.x, y0: p.y, x1: p.x, y1: p.y };
  }

  private move(ev: PointerEvent) {
    if (!this.drag) return;
    const p = this.toImage(ev);
    if (p) this.drag = { ...this.drag, x1: p.x, y1: p.y };
  }

  private up(ev: PointerEvent) {
    if (!this.drag) return;
    const d = this.drag;
    this.drag = null;
    if (ev.type === "pointercancel" || !this.marking) return;
    const rect: Rect = {
      x: Math.round(Math.min(d.x0, d.x1)),
      y: Math.round(Math.min(d.y0, d.y1)),
      w: Math.round(Math.abs(d.x1 - d.x0)),
      h: Math.round(Math.abs(d.y1 - d.y0)),
    };
    if (rect.w < 8 || rect.h < 8) return;
    this.dispatchEvent(new CustomEvent<{ rect: Rect }>("area-selected", { detail: { rect }, bubbles: true, composed: true }));
  }

  private box(r: Rect, cls: string) {
    return svg`<rect class=${cls} x=${r.x} y=${r.y} width=${r.w} height=${r.h} rx="4" vector-effect="non-scaling-stroke" />`;
  }

  render() {
    const rec = this.record;
    const pv = this.preview;
    if (!rec || !pv) {
      return html`<div class="frame"><div class="placeholder">
        <md-circular-progress indeterminate></md-circular-progress>
      </div></div>`;
    }
    const W = pv.width;
    const H = pv.height;
    const rot = ((rec.rotation % 360) + 360) % 360;
    const sideways = rot === 90 || rot === 270;
    const vw = sideways ? H : W;
    const vh = sideways ? W : H;
    const transform =
      rot === 90 ? `translate(${H},0) rotate(90)` : rot === 180 ? `translate(${W},${H}) rotate(180)` : rot === 270 ? `translate(0,${W}) rotate(270)` : "";
    const a = rec.analysis;
    const best = a?.best ?? null;
    const others = (a?.candidates ?? []).slice(1, 4);
    const aiWin = rec.ai?.corner ? a?.windows.find((w) => w.corner === rec.ai?.corner) ?? null : null;
    const d = this.drag;
    return html`<div class="frame">
      <svg class=${this.marking ? "marking" : ""} viewBox="0 0 ${vw} ${vh}" preserveAspectRatio="xMidYMid meet"
        @pointerdown=${this.down} @pointermove=${this.move} @pointerup=${this.up} @pointercancel=${this.up}>
        <g class="content" transform=${transform}>
          <image href=${pv.dataUrl} x="0" y="0" width=${W} height=${H} preserveAspectRatio="none" />
          ${a ? this.box(a.printRect, "print") : nothing}
          ${a ? a.windows.map((w) => this.box(w.rect, "window")) : nothing}
          ${others.map((c) => this.box(c.stamp, "alt"))}
          ${aiWin ? this.box(aiWin.rect, "ai") : nothing}
          ${best ? this.box(best.stamp, "stamp") : nothing}
          ${d
            ? this.box({ x: Math.min(d.x0, d.x1), y: Math.min(d.y0, d.y1), w: Math.abs(d.x1 - d.x0), h: Math.abs(d.y1 - d.y0) }, "dragbox")
            : nothing}
        </g>
      </svg>
      ${this.marking ? html`<div class="hint">Drag a box round the date</div>` : nothing}
    </div>`;
  }
}
customElements.define("photo-stage", PhotoStage);
