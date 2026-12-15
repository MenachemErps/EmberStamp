// Material 3 colour roles from one seed colour.
//
// The palettes come from Google's material-color-utilities (HCT tonal palettes, the same maths
// as m3.material.io's theme builder). Each role is then a fixed tone of a palette, following the
// M3 colour-role spec, and written to the `--md-sys-color-*` custom properties that both
// @material/web and our own components read.

import { argbFromHex, hexFromArgb, themeFromSourceColor, TonalPalette } from "@material/material-color-utilities";

export type ThemeMode = "system" | "light" | "dark";

type PaletteName = "primary" | "secondary" | "tertiary" | "neutral" | "neutralVariant" | "error";

// [role, palette, tone in light, tone in dark]
const ROLES: Array<[string, PaletteName, number, number]> = [
  ["primary", "primary", 40, 80],
  ["on-primary", "primary", 100, 20],
  ["primary-container", "primary", 90, 30],
  ["on-primary-container", "primary", 10, 90],
  ["inverse-primary", "primary", 80, 40],
  ["secondary", "secondary", 40, 80],
  ["on-secondary", "secondary", 100, 20],
  ["secondary-container", "secondary", 90, 30],
  ["on-secondary-container", "secondary", 10, 90],
  ["tertiary", "tertiary", 40, 80],
  ["on-tertiary", "tertiary", 100, 20],
  ["tertiary-container", "tertiary", 90, 30],
  ["on-tertiary-container", "tertiary", 10, 90],
  ["error", "error", 40, 80],
  ["on-error", "error", 100, 20],
  ["error-container", "error", 90, 30],
  ["on-error-container", "error", 10, 90],
  ["background", "neutral", 98, 6],
  ["on-background", "neutral", 10, 90],
  ["surface", "neutral", 98, 6],
  ["on-surface", "neutral", 10, 90],
  ["surface-dim", "neutral", 87, 6],
  ["surface-bright", "neutral", 98, 24],
  ["surface-container-lowest", "neutral", 100, 4],
  ["surface-container-low", "neutral", 96, 10],
  ["surface-container", "neutral", 94, 12],
  ["surface-container-high", "neutral", 92, 17],
  ["surface-container-highest", "neutral", 90, 22],
  ["surface-variant", "neutralVariant", 90, 30],
  ["on-surface-variant", "neutralVariant", 30, 80],
  ["outline", "neutralVariant", 50, 60],
  ["outline-variant", "neutralVariant", 80, 30],
  ["inverse-surface", "neutral", 20, 90],
  ["inverse-on-surface", "neutral", 95, 20],
  ["shadow", "neutral", 0, 0],
  ["scrim", "neutral", 0, 0],
  ["surface-tint", "primary", 40, 80],
];

const media = window.matchMedia("(prefers-color-scheme: dark)");
let current: { seed: string; mode: ThemeMode } = { seed: "#E8590C", mode: "system" };

function isDark(mode: ThemeMode): boolean {
  return mode === "dark" || (mode === "system" && media.matches);
}

export function applyTheme(seed: string, mode: ThemeMode): void {
  current = { seed, mode };
  let argb: number;
  try {
    argb = argbFromHex(seed);
  } catch {
    argb = argbFromHex("#E8590C");
  }
  const theme = themeFromSourceColor(argb);
  const palettes = theme.palettes as unknown as Record<PaletteName, TonalPalette>;
  const dark = isDark(mode);
  const root = document.documentElement;
  for (const [role, palette, light, darkTone] of ROLES) {
    root.style.setProperty(`--md-sys-color-${role}`, hexFromArgb(palettes[palette].tone(dark ? darkTone : light)));
  }
  root.style.colorScheme = dark ? "dark" : "light";
  root.dataset.theme = dark ? "dark" : "light";
}

media.addEventListener("change", () => {
  if (current.mode === "system") applyTheme(current.seed, current.mode);
});

/** Seed colours offered in Settings (the first is Emberstamp's own). */
export const SEEDS: Array<{ name: string; hex: string }> = [
  { name: "Ember", hex: "#E8590C" },
  { name: "Film red", hex: "#C62828" },
  { name: "Kodak gold", hex: "#F2B705" },
  { name: "Darkroom teal", hex: "#00796B" },
  { name: "Cyanotype", hex: "#1565C0" },
  { name: "Lavender", hex: "#6750A4" },
];
