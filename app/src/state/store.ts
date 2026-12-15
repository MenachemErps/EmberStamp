// App-wide state in one small observable object. Pages read from it and call `api`; the
// store is updated from api results and from backend events. No framework needed.

import { api, errorText, events } from "../services/api";
import type { ExportProgress, ExportSummary, PhotoRecord, ReviewStatus, ScanProgress, Settings } from "../services/types";
import { applyTheme } from "../theme/theme";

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

  private emit() {
    this.dispatchEvent(new Event("change"));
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

  upsert(rec: PhotoRecord) {
    this.records[rec.id] = rec;
    this.records = [...this.records];
    this.emit();
  }

  get selected(): PhotoRecord | null {
    return this.selectedId == null ? null : this.records[this.selectedId] ?? null;
  }

  count(...statuses: ReviewStatus[]): number {
    return this.records.filter((r) => r && statuses.includes(r.status)).length;
  }

  toast(text: string, action?: Toast["action"]) {
    const t: Toast = { id: ++this.toastSeq, text, action };
    this.toasts = [...this.toasts, t];
    this.emit();
    window.setTimeout(() => this.dismiss(t.id), action ? 8000 : 4500);
  }

  dismiss(id: number) {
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
      void api.getRecords().then((r) => {
        this.records = r;
        this.selectedId = null;
        this.emit();
      });
    });
    void events.scanItem((rec) => this.upsert(rec));
    void events.scanProgress((p) => {
      this.progress = p;
      this.emit();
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
      this.emit();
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
