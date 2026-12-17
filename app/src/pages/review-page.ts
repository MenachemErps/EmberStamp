import { LitElement, css, html, nothing } from "lit";
import "../components/teach-card";
import { api, errorText } from "../services/api";
import { revokeUrl, toBlobUrl } from "../services/blobs";
import { normalizeDate, pretty } from "../services/dates";
import type { CropView, PhotoRecord, Preview, Rect, StampViews } from "../services/types";
import { store } from "../state/store";
import { layout, typescale } from "../theme/shared-styles";

type Filter = "todo" | "all" | "dated" | "none";

const FILTERS: Array<{ id: Filter; label: string; icon: string }> = [
  { id: "todo", label: "To check", icon: "visibility" },
  { id: "all", label: "All", icon: "photo_library" },
  { id: "dated", label: "Dated", icon: "event_available" },
  { id: "none", label: "No date", icon: "event_busy" },
];

/** Wait this long after you move to a photo before loading its pictures, so holding an arrow key does
 * not queue a full-size decode for every photo it passes. */
const LOAD_DELAY_MS = 120;

function matches(r: PhotoRecord, f: Filter): boolean {
  switch (f) {
    case "todo":
      return r.status === "check" || r.status === "no_stamp" || r.status === "error";
    case "dated":
      return (r.status === "ok" || r.status === "confirmed") && !!r.date;
    case "none":
      return !r.date;
    default:
      return true;
  }
}

/** A line under the date: what your box read, or why it could not. Never covers the photo. */
interface Note { text: string; error: boolean }

type Switchy = HTMLElement & { selected: boolean };

/** List-detail review: every photo, the stamp enlarged, and quick ways to fix a date. */
export class ReviewPage extends LitElement {
  static properties = {
    filter: { state: true },
    preview: { state: true },
    views: { state: true },
    marking: { state: true },
    busy: { state: true },
    draft: { state: true },
    lastMarked: { state: true },
    note: { state: true },
  };
  declare filter: Filter;
  declare preview: Preview | null;
  declare views: StampViews | null;
  declare marking: boolean;
  declare busy: string | null;
  declare draft: string;
  /** The box you last drew round a stamp (so it can be remembered as this camera's spot). */
  declare lastMarked: { id: number; rect: Rect } | null;
  declare note: Note | null;

  private unsub?: () => void;
  private loadedId: number | null = null;
  /** The file the pictures on screen are of. Ids restart at 0 for every folder read, so the id
   *  alone could keep showing the last folder's photo. */
  private loadedPath = "";
  private loadedKey = "";
  private token = 0;
  private loadTimer = 0;
  /** The blob: URLs on screen now, released when they are replaced. */
  private previewUrl: string | null = null;
  private viewUrls: string[] = [];
  private keyHandler = (e: KeyboardEvent) => this.onKey(e);

  constructor() {
    super();
    this.filter = "todo";
    this.preview = null;
    this.views = null;
    this.marking = false;
    this.busy = null;
    this.draft = "";
    this.lastMarked = null;
    this.note = null;
  }

  connectedCallback() {
    super.connectedCallback();
    this.unsub = store.subscribe(() => this.sync());
    window.addEventListener("keydown", this.keyHandler);
    if (store.count("check", "no_stamp", "error") === 0) this.filter = "all";
    this.sync();
  }

  disconnectedCallback() {
    this.unsub?.();
    window.removeEventListener("keydown", this.keyHandler);
    window.clearTimeout(this.loadTimer);
    this.token++;
    revokeUrl(this.previewUrl);
    this.viewUrls.forEach(revokeUrl);
    this.previewUrl = null;
    this.viewUrls = [];
    this.preview = null;
    this.views = null;
    // Coming back must load the pictures again.
    this.loadedId = null;
    this.loadedPath = "";
    super.disconnectedCallback();
  }

  private get list(): PhotoRecord[] {
    return store.records.filter((r) => r && matches(r, this.filter));
  }

  /** Photos "confirm all that agree" would take: two or more neighbours say the same date and the photo's own
   *  stamp reading was fairly sure (the app checks again before it confirms anything). */
  private get agreeing(): number {
    let n = 0;
    for (const r of store.records) {
      if (
        r && r.status === "check" && r.date && r.support >= 2 && (r.source === "stamp" || r.source === "stamp_ai") &&
        !r.enhanced && !r.hinted && (r.analysis?.best?.confidence ?? 0) >= 0.25
      ) n++;
    }
    return n;
  }

  /** Keep the selection valid and load pictures when the photo (or its reading) changes. */
  private sync() {
    let sel = store.selected;
    if (!sel) {
      const first = store.records.find((r) => r && matches(r, this.filter));
      if (first) {
        store.selectedId = first.id;
        sel = first;
      }
    }
    if (sel) {
      const key = `${sel.id}|${sel.analysis?.best?.stamp?.x ?? "-"}|${sel.analysis?.best?.text ?? ""}|${sel.status}`;
      if (sel.id !== this.loadedId || sel.path !== this.loadedPath) {
        this.loadedId = sel.id;
        this.loadedPath = sel.path;
        this.loadedKey = key;
        this.draft = sel.date ?? "";
        this.note = null;
        this.queueLoad(sel.id);
      } else if (key !== this.loadedKey) {
        this.loadedKey = key;
        this.draft = sel.date ?? "";
        void this.load(sel.id, false);
      }
    }
    this.requestUpdate();
  }

  /** Release pictures once whatever showed them has been redrawn without them. */
  private retire(urls: Array<string | null>) {
    const list = urls.filter((u): u is string => !!u);
    if (list.length) void this.updateComplete.then(() => list.forEach(revokeUrl));
  }

  /** A new photo: drop the old pictures now, load the new ones once you stop moving. */
  private queueLoad(id: number) {
    window.clearTimeout(this.loadTimer);
    this.token++;
    this.retire([this.previewUrl, ...this.viewUrls]);
    this.previewUrl = null;
    this.viewUrls = [];
    this.preview = null;
    this.views = null;
    this.loadTimer = window.setTimeout(() => void this.load(id, true), LOAD_DELAY_MS);
  }

  private async load(id: number, withPreview: boolean) {
    const t = ++this.token;
    try {
      const pv = withPreview ? await api.photoPreview(id, 1800) : null;
      if (t !== this.token) return;
      // The preview call warms the Rust image cache; loading both at once makes each read the same
      // network photo independently before either one has populated it.
      const vw = await api.stampViews(id);
      if (t !== this.token) return;
      if (pv) {
        const old = this.previewUrl;
        this.previewUrl = toBlobUrl(pv.dataUrl);
        this.preview = { ...pv, dataUrl: this.previewUrl };
        this.retire([old]);
      }
      const urls: string[] = [];
      const own = (c: CropView): CropView => {
        const url = toBlobUrl(c.dataUrl);
        urls.push(url);
        return { ...c, dataUrl: url };
      };
      const views: StampViews = { stamp: vw.stamp ? own(vw.stamp) : null, corners: vw.corners.map(own) };
      const oldViews = this.viewUrls;
      this.viewUrls = urls;
      this.views = views;
      this.retire(oldViews);
    } catch (e) {
      if (t === this.token) store.fail(e);
    }
  }

  private step(delta: number) {
    const list = this.list;
    if (!list.length) return;
    const i = list.findIndex((r) => r.id === store.selectedId);
    const next = list[Math.max(0, Math.min(list.length - 1, (i < 0 ? 0 : i) + delta))];
    this.marking = false;
    store.select(next.id);
  }

  /** After an action, move on. `prevIndex` is where the photo sat in the list before the action (-1 when it was
   *  not in this list at all, e.g. its status had changed so it no longer matched the filter) and `fromId` is
   *  the photo itself. In "To check" a photo may have left the list, so then stay at the same place. */
  private advance(prevIndex: number, fromId: number) {
    const list = this.list;
    if (!list.length) return;
    let target: number;
    if (prevIndex >= 0) {
      const stillThere = list.some((r) => r.id === fromId);
      target = stillThere ? prevIndex + 1 : prevIndex;
    } else {
      // It was not in this list: go to the first listed photo after it, or the last one.
      const after = list.findIndex((r) => r.id > fromId);
      target = after >= 0 ? after : list.length - 1;
    }
    store.select(list[Math.max(0, Math.min(list.length - 1, target))].id);
  }

  private async act(label: string, fn: () => Promise<PhotoRecord>, moveOn = false) {
    // One action at a time. The buttons are greyed out while busy, but keys are not: a held-down or
    // double-pressed key would otherwise save the same photo twice and then move on twice, skipping one.
    if (this.busy) return;
    const sel = store.selected;
    if (!sel) return;
    const idx = this.list.findIndex((r) => r.id === sel.id);
    this.busy = label;
    try {
      const rec = await fn();
      if (rec && typeof rec.id === "number") {
        store.upsert(rec);
      } else {
        // The app did not send the photo back. Reload the list rather than fail on it, so what is on screen is right.
        const fresh = await api.getRecords();
        fresh.forEach((r) => store.upsert(r));
      }
      if (moveOn) this.advance(idx, sel.id);
    } catch (e) {
      store.fail(e);
    } finally {
      this.busy = null;
    }
  }

  private confirm() {
    const sel = store.selected;
    if (!sel) return;
    const typed = this.draft.trim();
    if (typed && typed !== sel.date) {
      const iso = normalizeDate(typed, store.settings?.engine.dateOrder ?? "auto");
      if (!iso) return store.toast(`"${typed}" is not a date - try 1998-07-15 or 7 15 98`);
      return this.act("Saving", () => api.setDate(sel.id, iso), true);
    }
    if (!sel.date) return store.toast("Type a date first, or press Delete for no date");
    return this.act("Saving", () => api.confirm(sel.id), true);
  }

  /** The date of the nearest earlier photo in the folder that has a date you can lean on: one you confirmed, or one the
   *  reader was sure of (whatever filter is showing). Only when there is none is the nearest earlier photo with ANY date
   *  used - an unconfirmed guess - and the message says so, because a wrong guess would otherwise be copied along from
   *  photo to photo without anyone noticing. */
  private sameAsPrevious() {
    if (this.busy) return;
    const sel = store.selected;
    if (!sel) return;
    let sure: PhotoRecord | null = null;
    let any: PhotoRecord | null = null;
    for (let i = sel.id - 1; i >= 0 && !sure; i--) {
      const r = store.records[i];
      if (!r || !r.date) continue;
      if (r.status === "confirmed" || r.status === "ok") sure = r;
      else if (!any) any = r;
    }
    const prev = sure ?? any;
    if (!prev?.date) return store.toast("No earlier photo has a date yet");
    const d = prev.date;
    const from = prev.name;
    const guess = !sure;
    return this.act(
      "Saving",
      async () => {
        const rec = await api.setDate(sel.id, d);
        // It moves straight on, so say what was used - you never see this photo's date otherwise.
        store.toast(`${sel.name}: ${pretty(d)} (same as ${from}${guess ? ", which is not confirmed yet" : ""})`);
        return rec;
      },
      true,
    );
  }

  private noDate() {
    const sel = store.selected;
    if (sel) void this.act("Saving", () => api.setDate(sel.id, null), true);
  }

  private rotate(by: number) {
    const sel = store.selected;
    if (sel) void this.act("Turning", () => api.setRotation(sel.id, sel.rotation + by));
  }

  /** Ask the AI to look at the picture and turn it the right way up. The date stamp cannot say which way up a photo is (cameras
   *  are held every way), so without the AI there is no auto-rotate; the app's message says so and the photo is left as it is. */
  private autoRotate() {
    const sel = store.selected;
    if (!sel) return;
    const before = sel.rotation;
    void this.act("Asking the AI which way is up", async () => {
      const rec = await api.autoRotate(sel.id);
      store.toast(
        rec.rotation === before ? "Already the right way up (the AI looked at the picture)" : `Turned to ${rec.rotation}\u00b0 - the AI looked at the picture`,
      );
      return rec;
    });
  }

  private async autoRotateAll() {
    if (this.busy) return;
    this.busy = "Asking the AI which way up every photo goes";
    try {
      const s = await api.autoRotateAll();
      const recs = await api.getRecords();
      recs.forEach((r) => store.upsert(r));
      const parts = [`Turned ${s.changed} photo${s.changed === 1 ? "" : "s"}`];
      if (s.alreadyRight) parts.push(`${s.alreadyRight} already the right way up`);
      if (s.unsure) parts.push(`${s.unsure} the AI was not sure about, left as they were - turn those with R`);
      if (s.aiFailed) parts.push(`${s.aiFailed} the AI could not answer${s.firstError ? ` (${s.firstError})` : ""}, left as they were`);
      if (s.notAsked) parts.push(`${s.notAsked} not asked because the AI call limit was reached`);
      store.toast(`${parts.join("; ")}. Photos you turned yourself were left alone.`);
    } catch (e) {
      store.fail(e);
    } finally {
      this.busy = null;
    }
  }

  /** Confirm every photo whose date neighbouring photos back up. Only on your say-so. */
  private async confirmAgreeing() {
    if (this.busy) return;
    this.busy = "Confirming the photos that agree";
    try {
      const n = await api.confirmAgreeing();
      const recs = await api.getRecords();
      recs.forEach((r) => store.upsert(r));
      store.toast(`Confirmed ${n} photo${n === 1 ? "" : "s"} whose date neighbouring photos back up.`);
    } catch (e) {
      store.fail(e);
    } finally {
      this.busy = null;
    }
  }

  /** Read the unsure photos again with their confident neighbours' dates. Each stays "check". */
  private async rereadNeighbors() {
    if (this.busy) return;
    this.busy = "Reading the unsure photos again with their neighbours";
    try {
      const n = await api.rereadWithNeighbors();
      const recs = await api.getRecords();
      recs.forEach((r) => store.upsert(r));
      store.toast(n ? `${n} photo${n === 1 ? "" : "s"} read better with the help of their neighbours - check them.` : "Nothing changed.");
    } catch (e) {
      store.fail(e);
    } finally {
      this.busy = null;
    }
  }

  private setNeighbors(on: boolean) {
    const s = store.settings;
    if (s) void store.saveSettings({ ...s, neighbors: on });
  }

  private setRotateAi(on: boolean) {
    const s = store.settings;
    if (s) void store.saveSettings({ ...s, ai: { ...s.ai, rotateWithAi: on } });
  }

  /** Put the date neighbouring photos share in the date box; Enter uses it. */
  private useSuggestion() {
    const sel = store.selected;
    if (!sel?.suggested) return;
    this.draft = sel.suggested;
    this.note = { text: `${pretty(sel.suggested)} is what the photos either side say. Check the print, then Enter confirms.`, error: false };
    const field = this.renderRoot.querySelector("md-outlined-text-field") as (HTMLElement & { value: string; focus(): void }) | null;
    if (field) {
      field.value = sel.suggested;
      field.focus();
    }
  }

  private askAi() {
    const sel = store.selected;
    if (!sel) return;
    void this.act("Asking the AI", async () => {
      const rec = await api.aiRead(sel.id);
      // A date you confirmed, or a photo you left undated, is not changed by the AI. Its reading is
      // offered instead: it goes in the date box, and Enter uses it.
      if ((rec.status === "skipped" || rec.status === "confirmed") && store.selectedId === sel.id) {
        const d = rec.ai?.date ?? null;
        if (d && d !== rec.date) {
          this.draft = d;
          this.note = { text: `The AI read ${pretty(d)}. Your choice is kept - press Enter to use the AI's date.`, error: false };
        } else if (d) {
          this.note = { text: `The AI read ${pretty(d)}, the same as your date.`, error: false };
        } else {
          this.note = { text: "The AI found no date. Your choice is kept.", error: false };
        }
      }
      return rec;
    });
  }

  /** Read a brightened copy of the stamp box: the box you last marked on this photo, else the current best
   *  one. An explicit action, so it works even with the setting off. The result goes in the line under the
   *  date (no pop-up over the photo) and always waits for you to check it. */
  private async tryBrightened() {
    const sel = store.selected;
    if (!sel || this.busy) return;
    const rect = this.lastMarked?.id === sel.id ? this.lastMarked.rect : undefined;
    this.busy = "Trying a brightened read";
    this.note = null;
    try {
      const rec = await api.readEnhanced(sel.id, rect);
      store.upsert(rec);
      if (store.selectedId === sel.id && rec.date) {
        this.note = { text: `The brightened copy read ${pretty(rec.date)}. Check it against the photo, then Enter confirms.`, error: false };
      }
    } catch (err) {
      if (store.selectedId === sel.id) this.note = { text: errorText(err), error: true };
    } finally {
      this.busy = null;
    }
  }

  /** Remember the box you last drew round a stamp as where this camera prints its date. */
  private async rememberSpot() {
    const m = this.lastMarked;
    if (!m) {
      this.note = { text: "Mark the stamp first (M), then press S to remember where it is.", error: true };
      return;
    }
    if (this.busy) return;
    this.busy = "Remembering the spot";
    try {
      const r = await api.rememberSpot(m.id, m.rect);
      store.applySettings(r.settings);
      this.note = { text: r.message, error: false };
    } catch (e) {
      this.note = { text: errorText(e), error: true };
    } finally {
      this.busy = null;
    }
  }

  /** You drew a box round the stamp. What it read goes in the line under the date - no pop-up over
   * the photo. Remembering the spot stays one press away (S, or the button under the photo). */
  private async onArea(e: CustomEvent<{ rect: Rect }>) {
    const sel = store.selected;
    this.marking = false;
    if (!sel || this.busy) return;
    this.lastMarked = { id: sel.id, rect: e.detail.rect };
    this.busy = "Searching your box";
    this.note = null;
    try {
      const rec = await api.readArea(sel.id, e.detail.rect);
      store.upsert(rec);
      if (store.selectedId === sel.id && rec.date) {
        this.note = {
          text: `Read ${pretty(rec.date)} from your box${rec.source === "ai" ? " (AI)" : ""}. Enter confirms \u00b7 S remembers this spot.`,
          error: false,
        };
      }
    } catch (err) {
      if (store.selectedId === sel.id) this.note = { text: errorText(err), error: true };
    } finally {
      this.busy = null;
    }
  }

  private onCorner(e: CustomEvent<{ index: number }>) {
    const sel = store.selected;
    if (sel) void this.act("Reading that corner", () => api.readCorner(sel.id, e.detail.index));
  }

  private onKey(e: KeyboardEvent) {
    if (store.page !== "review") return;
    // Ctrl+B works wherever the focus is - including the date field, which keeps the focus after
    // you type a date and press Enter (so the next Ctrl+B used to do nothing).
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "b") {
      e.preventDefault();
      if (!e.repeat) void this.sameAsPrevious();
      return;
    }
    const path = e.composedPath();
    // The "bring your work back?" box belongs to the whole app: Enter or Space on one of its buttons must press that
    // button, not confirm the photo on screen.
    if (path.some((el) => el instanceof HTMLElement && el.tagName === "WORK-OFFER")) return;
    const inField = path.some((el) => el instanceof HTMLElement && (el.tagName === "INPUT" || el.tagName === "MD-OUTLINED-TEXT-FIELD"));
    if (inField) {
      if (e.key === "Enter") {
        e.preventDefault();
        void this.confirm();
      } else if (e.key === "Escape") {
        (path[0] as HTMLElement).blur?.();
      }
      return;
    }
    const k = e.key;
    if (e.ctrlKey || e.metaKey || e.altKey) {
      return;
    } else if (k === "ArrowDown" || k === "j") {
      e.preventDefault();
      this.step(1);
    } else if (k === "ArrowUp" || k === "k") {
      e.preventDefault();
      this.step(-1);
    } else if (k === "Enter") {
      e.preventDefault();
      void this.confirm();
    } else if (k === "r") {
      void this.rotate(90);
    } else if (k === "R") {
      void this.rotate(-90);
    } else if (k === "m") {
      this.marking = !this.marking;
    } else if (k === "s") {
      void this.rememberSpot();
    } else if (k === "o") {
      void this.autoRotate();
    } else if (k === "a") {
      void this.askAi();
    } else if (k === "Delete" || k === "x") {
      void this.noDate();
    } else if (k === "Escape") {
      this.marking = false;
    } else if (/^[0-9]$/.test(k)) {
      // Start typing a date straight away.
      const field = this.renderRoot.querySelector("md-outlined-text-field") as (HTMLElement & { value: string; focus(): void }) | null;
      if (field) {
        e.preventDefault();
        this.draft = k;
        field.value = k;
        field.focus();
      }
    }
  }

  static styles = [
    typescale,
    layout,
    css`
      :host { height: 100%; }
      .wrap { display: grid; grid-template-columns: 320px 1fr; height: 100%; gap: 12px; padding: 12px 12px 12px 0; }
      .pane { background: var(--md-sys-color-surface-container-low); border-radius: var(--md-sys-shape-corner-extra-large); overflow: hidden; display: flex; flex-direction: column; min-height: 0; }
      .list-head { padding: 20px 16px 8px 20px; }
      .rotate-all { margin: 4px 0 0 -12px; }
      .switches { display: flex; flex-direction: column; gap: 6px; padding: 6px 0 2px; }
      .sw { display: flex; align-items: center; gap: 10px; color: var(--md-sys-color-on-surface-variant); cursor: pointer; }
      md-chip-set { padding: 4px 12px 12px; }
      .list { overflow: auto; flex: 1; padding: 0 8px 12px; }
      .li {
        all: unset; box-sizing: border-box; cursor: pointer;
        display: grid; grid-template-columns: 1fr auto; gap: 2px 8px; align-items: center;
        width: 100%; padding: 10px 12px; border-radius: var(--md-sys-shape-corner-large);
        /* Rows scrolled out of sight are not laid out or painted - hundreds of them cost nothing. */
        content-visibility: auto; contain-intrinsic-size: auto 60px;
      }
      .li:hover { background: color-mix(in srgb, var(--md-sys-color-on-surface) 6%, transparent); }
      .li[aria-selected="true"] { background: var(--md-sys-color-secondary-container); color: var(--md-sys-color-on-secondary-container); }
      .li .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      .li .sub { grid-column: 1; }
      .li status-chip { grid-row: 1 / span 2; grid-column: 2; }
      .detail { display: grid; grid-template-columns: 1fr 400px; gap: 12px; min-height: 0; }
      .stage-pane { padding: 12px; }
      .stage-head { display: flex; align-items: center; gap: 8px; padding: 4px 4px 12px 8px; }
      .stage-head .name { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      photo-stage { flex: 1; min-height: 0; }
      .tools { display: flex; gap: 4px; align-items: center; padding-top: 10px; flex-wrap: wrap; }
      .side { overflow: auto; padding: 20px; gap: 16px; }
      .date-card { background: var(--md-sys-color-surface-container); border-radius: var(--md-sys-shape-corner-large); padding: 16px; display: flex; flex-direction: column; gap: 12px; }
      .big-date { font: 400 28px/36px var(--md-ref-typeface-brand); }
      .note { font: 400 13px/18px var(--md-ref-typeface-plain); color: var(--md-sys-color-on-surface-variant); }
      .note.error { color: var(--md-sys-color-error); }
      .note.good { color: var(--md-sys-color-primary); }
      .suggest { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
      md-outlined-text-field { width: 100%; }
      .btns { display: flex; gap: 8px; flex-wrap: wrap; }
      .keys { font: 400 12px/18px var(--md-ref-typeface-plain); color: var(--md-sys-color-on-surface-variant); }
      kbd {
        font: 500 11px/16px "Cascadia Mono", Consolas, monospace; padding: 1px 6px; border-radius: 4px;
        background: var(--md-sys-color-surface-container-highest); border: 1px solid var(--md-sys-color-outline-variant);
      }
      .empty { display: grid; place-items: center; height: 100%; text-align: center; padding: 40px; }
      .empty md-icon { font-size: 48px; --md-icon-size: 48px; color: var(--md-sys-color-primary); }
      .busy { display: inline-flex; align-items: center; gap: 8px; }
      md-circular-progress { --md-circular-progress-size: 20px; }
    `,
  ];

  private renderList(list: PhotoRecord[]) {
    const s = store.settings;
    const agreeing = this.agreeing;
    return html`<div class="pane">
      <div class="list-head">
        <div class="title-large">Review</div>
        <div class="body-medium muted">${store.count("check", "no_stamp", "error")} to check · ${store.count("ok", "confirmed")} dated</div>
        <md-text-button class="rotate-all" ?disabled=${!!this.busy} title="The AI looks at each picture and turns it the right way up. Needs an AI key; the date stamp cannot tell which way up a photo is." @click=${() => this.autoRotateAll()}>
          <md-icon slot="icon">screen_rotation</md-icon>Auto-rotate all
        </md-text-button>
        ${agreeing > 0
          ? html`<md-text-button class="rotate-all" ?disabled=${!!this.busy}
              title="Photos whose own stamp was read fairly surely and whose date two or more neighbouring photos share"
              @click=${() => this.confirmAgreeing()}><md-icon slot="icon">done_all</md-icon>Confirm ${agreeing} that agree with their neighbours</md-text-button>`
          : nothing}
        ${s?.neighbors
          ? html`<md-text-button class="rotate-all" ?disabled=${!!this.busy} title="Read the unsure photos again, using their confident neighbours' dates as a hint. Each stays 'check'."
              @click=${() => this.rereadNeighbors()}><md-icon slot="icon">travel_explore</md-icon>Re-read unsure ones with neighbours</md-text-button>`
          : nothing}
        ${s
          ? html`<div class="switches">
              <label class="sw body-small" title="A roll is mostly shot on a few days, so photos next to each other help each other. Nothing is ever accepted without you.">
                <md-switch ?selected=${s.neighbors} @change=${(e: Event) => this.setNeighbors((e.target as Switchy).selected)}></md-switch>
                Use neighbouring photos
              </label>
              <label class="sw body-small" title="Auto-rotate looks at the picture to see which way up it is, so it shows the AI a small copy of the whole photo - the only feature that does. Off: auto-rotate does nothing (the date stamp cannot tell which way up a photo is), and only stamp close-ups ever leave this PC.">
                <md-switch ?selected=${s.ai.rotateWithAi} @change=${(e: Event) => this.setRotateAi((e.target as Switchy).selected)}></md-switch>
                Auto-rotate may show the AI the whole photo
              </label>
            </div>`
          : nothing}
        ${!store.scanning && store.records.length > 0 && store.count("check", "no_stamp", "error") === 0
          ? html`<teach-card compact></teach-card>`
          : nothing}
      </div>
      <md-chip-set>
        ${FILTERS.map(
          (f) => html`<md-filter-chip label=${f.label} ?selected=${this.filter === f.id}
            @click=${(e: Event) => {
              e.preventDefault();
              this.filter = f.id;
              store.selectedId = null;
              this.sync();
            }}></md-filter-chip>`,
        )}
      </md-chip-set>
      <div class="list" role="listbox">
        ${list.map(
          (r) => html`<button class="li" role="option" aria-selected=${r.id === store.selectedId ? "true" : "false"}
            @click=${() => { this.marking = false; store.select(r.id); }}>
            <span class="name title-small">${r.name}</span>
            <status-chip compact .status=${r.status} .source=${r.source}></status-chip>
            <span class="sub body-small muted">${r.date ? pretty(r.date) : r.suggested ? `${pretty(r.suggested)}?` : r.analysis?.best?.text || "\u2014"}${r.support > 0 && r.status !== "confirmed" ? ` · +${r.support}` : ""}</span>
          </button>`,
        )}
        ${list.length === 0 ? html`<div class="body-medium muted" style="padding:16px">Nothing here.</div>` : nothing}
      </div>
    </div>`;
  }

  private renderDetail(sel: PhotoRecord, list: PhotoRecord[]) {
    const i = list.findIndex((r) => r.id === sel.id);
    const note = this.note;
    const unconfirmed = sel.status !== "confirmed" && sel.status !== "skipped";
    return html`<div class="detail">
      <div class="pane stage-pane">
        <div class="stage-head">
          <span class="name title-medium" title=${sel.path}>${sel.name}</span>
          <span class="body-small muted">${i >= 0 ? `${i + 1} / ${list.length}` : ""}</span>
          <md-icon-button title="Previous (↑)" @click=${() => this.step(-1)}><md-icon>keyboard_arrow_up</md-icon></md-icon-button>
          <md-icon-button title="Next (↓)" @click=${() => this.step(1)}><md-icon>keyboard_arrow_down</md-icon></md-icon-button>
        </div>
        <photo-stage .record=${sel} .preview=${this.preview} ?marking=${this.marking}
          @area-selected=${this.onArea}></photo-stage>
        <div class="tools">
          <md-filled-tonal-button ?disabled=${!!this.busy} @click=${() => (this.marking = !this.marking)}>
            <md-icon slot="icon">${this.marking ? "close" : "highlight_alt"}</md-icon>${this.marking ? "Cancel" : "Mark the stamp"}
          </md-filled-tonal-button>
          <md-text-button ?disabled=${!!this.busy || this.lastMarked?.id !== sel.id} title="Use the box you just marked as where this camera prints its date (S)"
            @click=${() => this.rememberSpot()}><md-icon slot="icon">push_pin</md-icon>Remember spot</md-text-button>
          <md-text-button ?disabled=${!!this.busy} @click=${() => this.askAi()}><md-icon slot="icon">auto_awesome</md-icon>Ask AI</md-text-button>
          <md-text-button ?disabled=${!!this.busy} title="Read a brightened copy of the stamp box - for faint stamps the normal read can't see"
            @click=${() => void this.tryBrightened()}><md-icon slot="icon">light_mode</md-icon>Try brightened read</md-text-button>
          <span class="spacer"></span>
          <md-icon-button title="Auto-rotate (O) - the AI looks at the picture and turns it the right way up (needs an AI key)" ?disabled=${!!this.busy}
            @click=${() => this.autoRotate()}><md-icon>screen_rotation</md-icon></md-icon-button>
          <md-icon-button title="Turn left (Shift+R)" @click=${() => this.rotate(-90)}><md-icon>rotate_left</md-icon></md-icon-button>
          <md-icon-button title="Turn right (R)" @click=${() => this.rotate(90)}><md-icon>rotate_right</md-icon></md-icon-button>
        </div>
      </div>
      <div class="pane side">
        <div class="date-card">
          <div class="row">
            <status-chip .status=${sel.status} .source=${sel.source}></status-chip>
            <span class="spacer"></span>
            ${this.busy ? html`<span class="busy body-small muted"><md-circular-progress indeterminate></md-circular-progress>${this.busy}…</span>` : nothing}
          </div>
          <div class="big-date">${pretty(sel.date)}</div>
          ${sel.enhanced && sel.status === "check"
            ? html`<div class="note" role="status">Read from a brightened copy (${sel.enhanced}) - check it against the photo.</div>`
            : nothing}
          ${sel.hinted && unconfirmed
            ? html`<div class="note" role="status">The neighbouring photos' dates helped read this one - check it against the print.</div>`
            : nothing}
          ${sel.swapped && unconfirmed
            ? html`<div class="note" role="status">Day and month were swapped to match the neighbouring photos (the stamp could mean either).</div>`
            : nothing}
          ${sel.date && sel.support > 0 && unconfirmed
            ? html`<div class="note good" role="status">${sel.support} neighbouring photo${sel.support === 1 ? " has" : "s have"} the same date.</div>`
            : nothing}
          ${sel.note ? html`<div class="note error" role="status">${sel.note}</div>` : nothing}
          ${!sel.date && sel.suggested
            ? html`<div class="suggest">
                <span class="note">The photos either side both say ${pretty(sel.suggested)}.</span>
                <md-text-button ?disabled=${!!this.busy} @click=${() => this.useSuggestion()}>Use it</md-text-button>
              </div>`
            : nothing}
          ${note ? html`<div class="note ${note.error ? "error" : ""}" role="status">${note.text}</div>` : nothing}
          ${sel.error ? html`<div class="body-medium" style="color:var(--md-sys-color-error)">${sel.error}</div>` : nothing}
          <md-outlined-text-field label="Date" placeholder=${store.settings?.engine.dateOrder === "dmy" ? "1998-07-15 or 15 7 98" : "1998-07-15 or 7 15 98"} .value=${this.draft}
            supporting-text="Enter saves and moves on"
            @input=${(e: Event) => (this.draft = (e.target as HTMLInputElement).value)}>
            <md-icon slot="leading-icon">event</md-icon>
          </md-outlined-text-field>
          <div class="btns">
            <md-filled-button ?disabled=${!!this.busy} @click=${() => this.confirm()}><md-icon slot="icon">check</md-icon>Confirm</md-filled-button>
            <md-outlined-button ?disabled=${!!this.busy} title="Use the date of the nearest earlier photo whose date is confirmed or was read with confidence (Ctrl+B)"
              @click=${() => this.sameAsPrevious()}><md-icon slot="icon">content_copy</md-icon>Same as before</md-outlined-button>
            <md-text-button ?disabled=${!!this.busy} @click=${() => this.noDate()}>No date</md-text-button>
          </div>
        </div>
        <stamp-panel .record=${sel} .views=${this.views} ?loading=${!this.views} @read-corner=${this.onCorner}></stamp-panel>
        <div class="keys">
          <kbd>Enter</kbd> confirm · <kbd>↑</kbd><kbd>↓</kbd> move · <kbd>0-9</kbd> type a date · <kbd>Ctrl+B</kbd> same as before · <kbd>Ctrl+Z</kbd> undo ·
          <kbd>M</kbd> mark · <kbd>S</kbd> remember spot · <kbd>A</kbd> ask AI · <kbd>R</kbd> turn · <kbd>O</kbd> auto-rotate (AI) · <kbd>Del</kbd> no date
        </div>
      </div>
    </div>`;
  }

  render() {
    if (!store.records.length) {
      return html`<div class="empty"><div class="col" style="align-items:center">
        <md-icon>photo_library</md-icon>
        <div class="headline-small">Nothing to review yet</div>
        <div class="body-large muted">Read a folder of scans first.</div>
        <md-filled-button @click=${() => store.go("scan")}><md-icon slot="icon">document_scanner</md-icon>Go to Scan</md-filled-button>
      </div></div>`;
    }
    const list = this.list;
    const sel = store.selected;
    return html`<div class="wrap">
      ${this.renderList(list)}
      ${sel ? this.renderDetail(sel, list) : html`<div class="pane empty"><div class="body-large muted">Pick a photo.</div></div>`}
    </div>`;
  }
}
customElements.define("review-page", ReviewPage);
