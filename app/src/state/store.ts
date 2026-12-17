// App-wide state in one small observable object. Pages read from it and call `api`; the
// store is updated from api results and from backend events. No framework needed.
//
// While a folder is read, two events arrive for every photo. Telling every page to redraw for each
// one (and copying the whole list each time) made the work grow with the square of the number of
// photos, so the app got slower and slower the further a big scan went. Records are now updated in
// place straight away, and the pages are told at most once per frame.

import { api, errorText, events, setPhotoPathResolver } from "../services/api";
import type { ExportProgress, ExportSummary, PhotoRecord, ReviewStatus, ScanProgress, Settings } from "../services/types";
import { applyTheme } from "../theme/theme";

const MAX_TOASTS = 3;

export type Page = "scan" | "review" | "export" | "settings";

export interface Toast { id: number; text: string; action?: { label: string; run: () => void } }

class Store extends EventTarget {
  page: Page = "scan";
  settings: Settings | null = null;
  records: PhotoRecord[] = [];
  selectedId: number | null = null;
  scanning = false;
  progress: ScanProgress = { done: 0, total: 0, aiCalls: 0 };
  lastFinishedCancelled = false;
  exporting = false;
  exportProgress: ExportProgress | null = null;
  exportSummary: ExportSummary | null = null;
  toasts: Toast[] = [];
  private toastSeq = 0;
  private frame = 0;
  private recordsChanged = false;

  private emit() {
    if (this.frame) {
      cancelAnimationFrame(this.frame);
      this.frame = 0;
    }
    this.flush();
  }

  private flush() {
    // A new list (once per redraw, not once per photo) so anything comparing lists sees the change.
    if (this.recordsChanged) {
      this.recordsChanged = false;
      this.records = this.records.slice();
    }
    this.dispatchEvent(new Event("change"));
  }

  /** Tell the pages on the next frame; any number of calls before then make one redraw. */
  private emitSoon() {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.flush();
    });
  }

  subscribe(fn: () => void): () => void {
    const h = () => fn();
    this.addEventListener("change", h);
    return () => this.removeEventListener("change", h);
  }

  go(page: Page) {
    this.page = page;
    this.emit();
  }

  select(id: number | null) {
    this.selectedId = id;
    this.emit();
  }

  /** Take a changed photo. The list is updated at once (code right after this sees it); pages redraw on the next frame. */
  upsert(rec: PhotoRecord) {
    this.records[rec.id] = rec;
    this.recordsChanged = true;
    this.emitSoon();
  }

  get selected(): PhotoRecord | null {
    return this.selectedId == null ? null : this.records[this.selectedId] ?? null;
  }

  count(...statuses: ReviewStatus[]): number {
    let n = 0;
    for (const r of this.records) if (r && statuses.includes(r.status)) n++;
    return n;
  }

  toast(text: string, action?: Toast["action"]) {
    const t: Toast = { id: ++this.toastSeq, text, action };
    // At most three at once, newest kept: a burst (say, Ctrl+B through a roll) must not stack a
    // column of messages up over the photo.
    this.toasts = [...this.toasts.filter((x) => x.text !== text), t].slice(-MAX_TOASTS);
    this.emit();
    window.setTimeout(() => this.dismiss(t.id), action ? 8000 : 4500);
  }

  dismiss(id: number) {
    if (!this.toasts.some((t) => t.id === id)) return;
    this.toasts = this.toasts.filter((t) => t.id !== id);
    this.emit();
  }

  /** Report a failed call to the user. */
  fail(e: unknown) {
    this.toast(errorText(e));
  }

  async init() {
    try {
      this.settings = await api.getSettings();
      applyTheme(this.settings.appearance.seed, this.settings.appearance.theme);
      this.records = await api.getRecords();
    } catch (e) {
      this.fail(e);
    }
    void events.scanStarted((total) => {
      this.scanning = true;
      this.lastFinishedCancelled = false;
      this.progress = { done: 0, total, aiCalls: 0 };
      // A new read replaces the whole list in the app, so nothing from the last one may stay. Reading the SAME folder again
      // gives the same paths, so the path check below is not enough to tell last time's records from this time's: one that
      // said "confirmed" would have been kept on screen although the app's own list had been reset to "pending".
      this.records = [];
      this.selectedId = null;
      this.recordsChanged = false;
      this.emit();
      void api.getRecords().then((fresh) => {
        // Photos read while this list was on its way already arrived as scan-item events (the list was emptied above, so
        // anything in it now is from THIS read); keep those rather than going back to "pending" (they were shown as
        // never read before).
        const merged = fresh.map((f) => {
          const have = this.records[f.id];
          return have && have.path === f.path && have.status !== "pending" && f.status === "pending" ? have : f;
        });
        this.records = merged;
        this.selectedId = null;
        this.emit();
      });
    });
    void events.scanItem((rec) => this.upsert(rec));
    void events.scanProgress((p) => {
      this.progress = p;
      this.emitSoon();
    });
    void events.scanFinished((f) => {
      this.scanning = false;
      this.lastFinishedCancelled = f.cancelled;
      this.toast(
        f.cancelled ? `Stopped after ${f.done} of ${f.total} scans` : `Finished reading ${f.total} scans`,
        { label: "Review", run: () => this.go("review") },
      );
      this.emit();
    });
    void events.exportProgress((p) => {
      this.exportProgress = p;
      this.emitSoon();
    });
    void events.exportFinished((s) => {
      this.exporting = false;
      this.exportSummary = s;
      void api.getRecords().then((r) => {
        this.records = r;
        this.emit();
      });
      this.toast(`Saved ${s.written} photo${s.written === 1 ? "" : "s"}${s.failed ? `, ${s.failed} failed` : ""}`);
      this.emit();
    });
    void events.trainingError((message) => this.toast(message));
    this.emit();
  }

  async saveSettings(next: Settings) {
    this.settings = next;
    applyTheme(next.appearance.seed, next.appearance.theme);
    this.emit();
    try {
      this.settings = await api.saveSettings(next);
    } catch (e) {
      this.fail(e);
    }
  }

  /** Take settings the backend has just changed (remembered stamp spots) without saving them again. */
  applySettings(next: Settings) {
    this.settings = next;
    applyTheme(next.appearance.seed, next.appearance.theme);
    this.emit();
  }
}

export const store = new Store();

// A change to photo `id` (a date, a confirm, a turn) is sent with the file the window shows under that number, so the app can
// refuse it if the number belongs to another photo by then (see `setPhotoPathResolver` in api.ts).
setPhotoPathResolver((id) => store.records[id]?.path ?? null);
