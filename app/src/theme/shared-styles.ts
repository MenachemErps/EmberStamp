// Styles shared by every component (shadow DOM does not inherit classes, only custom properties).
import { css } from "lit";

export const typescale = css`
  .display-small { font: 400 36px/44px var(--md-ref-typeface-brand); letter-spacing: 0; }
  .headline-large { font: 400 32px/40px var(--md-ref-typeface-brand); }
  .headline-medium { font: 400 28px/36px var(--md-ref-typeface-brand); }
  .headline-small { font: 400 24px/32px var(--md-ref-typeface-brand); }
  .title-large { font: 400 22px/28px var(--md-ref-typeface-brand); }
  .title-medium { font: 500 16px/24px var(--md-ref-typeface-plain); letter-spacing: 0.15px; }
  .title-small { font: 500 14px/20px var(--md-ref-typeface-plain); letter-spacing: 0.1px; }
  .body-large { font: 400 16px/24px var(--md-ref-typeface-plain); letter-spacing: 0.5px; }
  .body-medium { font: 400 14px/20px var(--md-ref-typeface-plain); letter-spacing: 0.25px; }
  .body-small { font: 400 12px/16px var(--md-ref-typeface-plain); letter-spacing: 0.4px; }
  .label-large { font: 500 14px/20px var(--md-ref-typeface-plain); letter-spacing: 0.1px; }
  .label-medium { font: 500 12px/16px var(--md-ref-typeface-plain); letter-spacing: 0.5px; }
  .label-small { font: 500 11px/16px var(--md-ref-typeface-plain); letter-spacing: 0.5px; }
  .muted { color: var(--md-sys-color-on-surface-variant); }
  .mono { font-family: "Cascadia Mono", "Consolas", ui-monospace, monospace; }
`;

export const layout = css`
  :host { display: block; }
  .page {
    height: 100%;
    overflow: auto;
    padding: 24px 28px 32px;
  }
  .page-header {
    display: flex;
    align-items: center;
    gap: 16px;
    margin-bottom: 20px;
  }
  .page-header .grow { flex: 1; }
  .card {
    background: var(--md-sys-color-surface-container-low);
    border-radius: var(--md-sys-shape-corner-extra-large);
    padding: 24px;
  }
  .card.filled { background: var(--md-sys-color-surface-container); }
  .card.outlined {
    background: var(--md-sys-color-surface);
    border: 1px solid var(--md-sys-color-outline-variant);
  }
  .row { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
  .col { display: flex; flex-direction: column; gap: 12px; }
  .spacer { flex: 1; }
  md-filled-button, md-filled-tonal-button, md-outlined-button, md-text-button { --md-sys-typescale-label-large-font: var(--md-ref-typeface-plain); }
  .icon-inline { font-size: 20px; vertical-align: -4px; }
`;
