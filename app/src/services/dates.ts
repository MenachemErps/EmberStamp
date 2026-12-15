// Helpers for dates typed in Review.

import type { DateOrder } from "./types";

/** A two-digit year: the latest year ending in those digits that is not in the future (so '69 is
 *  1969, not 2069 - these are film prints). */
function twoDigitYear(yy: number): number {
  const now = new Date().getFullYear();
  const y = 2000 + yy;
  return y <= now ? y : 1900 + yy;
}

/** Accepts 1998-07-15, 1998/7/15, 7/15/1998, 7 15 98, '98 7 15, 15.7.98. A year written first (four
 *  digits, or with an apostrophe) means year-month-day. Otherwise month and day follow `order` (the
 *  Date order setting: Day Month Year puts the day first; anything else puts the month first),
 *  except that a first number above 12 can only be a day. Returns YYYY-MM-DD or null. */
export function normalizeDate(input: string, order: DateOrder = "auto"): string | null {
  const s = input.trim();
  if (!s) return null;
  const apostropheFirst = /^['`’]/.test(s);
  const parts = s.replace(/['`’]/g, "").split(/[^0-9]+/).filter(Boolean);
  if (parts.length !== 3) return null;
  const year = (y: string) => (y.length === 4 ? +y : y.length === 2 ? twoDigitYear(+y) : NaN);
  let y: number, m: number, d: number;
  if (parts[0].length === 4 || apostropheFirst || order === "ymd") {
    [y, m, d] = [year(parts[0]), +parts[1], +parts[2]];
  } else if (+parts[0] > 12 || (order === "dmy" && +parts[1] <= 12)) {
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
