// Helpers for dates typed in Review.

/** Accepts 1998-07-15, 1998/7/15, 7/15/1998, 7 15 98, '98 7 15, 15.7.98 (day first when the
 *  first number cannot be a month). Returns YYYY-MM-DD or null. */
export function normalizeDate(input: string): string | null {
  const s = input.trim();
  if (!s) return null;
  const apostropheFirst = /^['`’]/.test(s);
  const parts = s.replace(/['`’]/g, "").split(/[^0-9]+/).filter(Boolean);
  if (parts.length !== 3) return null;
  const year = (y: string) => (y.length === 4 ? +y : y.length === 2 ? (+y >= 70 ? 1900 + +y : 2000 + +y) : NaN);
  let y: number, m: number, d: number;
  if (parts[0].length === 4 || apostropheFirst) {
    [y, m, d] = [year(parts[0]), +parts[1], +parts[2]];
  } else if (+parts[0] > 12) {
    [d, m, y] = [+parts[0], +parts[1], year(parts[2])];
  } else {
    [m, d, y] = [+parts[0], +parts[1], year(parts[2])];
  }
  return valid(y, m, d) ? iso(y, m, d) : null;
}

export function valid(y: number, m: number, d: number): boolean {
  if (!Number.isInteger(y) || !Number.isInteger(m) || !Number.isInteger(d)) return false;
  if (m < 1 || m > 12 || d < 1) return false;
  const dt = new Date(Date.UTC(y, m - 1, d));
  return dt.getUTCFullYear() === y && dt.getUTCMonth() === m - 1 && dt.getUTCDate() === d;
}

export function iso(y: number, m: number, d: number): string {
  return `${String(y).padStart(4, "0")}-${String(m).padStart(2, "0")}-${String(d).padStart(2, "0")}`;
}

/** 1998-07-15 -> "15 Jul 1998" */
export function pretty(isoDate: string | null | undefined): string {
  if (!isoDate) return "No date";
  const [y, m, d] = isoDate.split("-").map(Number);
  const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  return `${d} ${months[m - 1] ?? "?"} ${y}`;
}
