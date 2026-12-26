/**
 * Pure UI zoom calculation & theme-token scaling logic.
 * Kept free of NSH runtime imports so it can be unit-tested directly under Node.
 */

export const ZOOM_STEPS = [0.85, 0.9, 0.95, 1, 1.05, 1.1, 1.2, 1.3, 1.4, 1.5] as const;
export const DEFAULT_ZOOM = 1;
export const MIN_ZOOM = ZOOM_STEPS[0];
export const MAX_ZOOM = ZOOM_STEPS[ZOOM_STEPS.length - 1];
/** Soft optical readability floor (pt) when zooming out so CJK/small labels never blur below 10pt. */
export const MIN_OPTICAL_FONT_PX = 10;

export interface ThemeCssVars {
  theme?: Record<string, string | number>;
  light?: Record<string, string | number>;
  dark?: Record<string, string | number>;
}

export interface ThemePayload {
  cssVars: ThemeCssVars;
}

const STEP_EPSILON = 0.005;

function round2(n: number): number {
  return Math.round(n * 100) / 100;
}

/** Clamp any candidate zoom ratio into `[MIN_ZOOM, MAX_ZOOM]` with 2-decimal precision. */
export function clampZoom(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return DEFAULT_ZOOM;
  const clamped = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, value));
  return round2(clamped);
}

/** Parse persisted zoom ratio from Storage (`"1.1"` -> `1.1`, invalid -> `1`). */
export function parseStoredZoom(raw: string | null | undefined): number {
  if (!raw) return DEFAULT_ZOOM;
  const n = Number(raw.trim());
  if (!Number.isFinite(n) || n <= 0) return DEFAULT_ZOOM;
  return clampZoom(n);
}

/** Next zoom-in stop above `current` (caps at `MAX_ZOOM`). */
export function nextZoomIn(current: number): number {
  const c = clampZoom(current);
  for (const step of ZOOM_STEPS) {
    if (step > c + STEP_EPSILON) return step;
  }
  return MAX_ZOOM;
}

/** Next zoom-out stop below `current` (floors at `MIN_ZOOM`). */
export function nextZoomOut(current: number): number {
  const c = clampZoom(current);
  for (let i = ZOOM_STEPS.length - 1; i >= 0; i--) {
    if (ZOOM_STEPS[i] < c - STEP_EPSILON) return ZOOM_STEPS[i];
  }
  return MIN_ZOOM;
}

export function canZoomIn(current: number): boolean {
  return clampZoom(current) < MAX_ZOOM - STEP_EPSILON;
}

export function canZoomOut(current: number): boolean {
  return clampZoom(current) > MIN_ZOOM + STEP_EPSILON;
}

export function isDefaultZoom(current: number): boolean {
  return Math.abs(clampZoom(current) - DEFAULT_ZOOM) < STEP_EPSILON;
}

/** Human-readable zoom percentage label (`1.1` -> `"110%"`). */
export function formatZoomPercent(scale: number): string {
  return `${Math.round(clampZoom(scale) * 100)}%`;
}

/**
 * Scale a layout point value with half-point snapping for crisp Retina rendering.
 * At default zoom (`1`), returns `px` verbatim.
 */
export function scalePx(px: number, scale: number): number {
  if (Math.abs(scale - 1) < STEP_EPSILON) return px;
  return Math.round(px * scale * 2) / 2;
}

/**
 * Compute an optically snapped pre-`fontScale` font size so that after NSH multiplies by `scale`:
 * 1. The rendered size lands on a crisp 0.5pt stop (avoiding fractional subpixel hinting jitter).
 * 2. When zooming out (`scale < 1`), small UI/CJK labels respect a soft readability floor
 *    (`min(size, MIN_OPTICAL_FONT_PX)`) instead of collapsing into blurry 8–9pt optical distortion.
 * 3. At default zoom (`1`), returns `size` verbatim.
 */
export function opticalFontSize(size: number, scale: number): number {
  if (Math.abs(scale - 1) < STEP_EPSILON) return size;
  const s = clampZoom(scale);
  let target = size * s;
  if (s < 1) {
    const floor = Math.min(size, MIN_OPTICAL_FONT_PX);
    if (target < floor) target = floor;
  }
  const snapped = Math.round(target * 2) / 2;
  return round2(snapped / s);
}

function parsePxToken(raw: string | number | undefined, fallback: number): number {
  if (typeof raw === "number" && Number.isFinite(raw)) return raw;
  if (typeof raw === "string") {
    const parsed = Number.parseFloat(raw);
    if (Number.isFinite(parsed)) return parsed;
  }
  return fallback;
}

function pxStr(value: number): string {
  const rounded = Math.round(value * 2) / 2;
  return `${rounded}px`;
}

/**
 * Derive a scaled NSH Theme from the base `ui/theme.json` for `nsh-longbridge`.
 *
 * Crucial invariants:
 * 1. NSH's `setFontScale(scale)` already scales every `<Text>` (including `nsh-longbridge` labels,
 *    `Terminal`, `DiffView`, `Editor`, `RichEditor`, and `TextView`). `text-control` therefore stays
 *    at its unscaled baseline so labels never double-scale (`scale²`).
 * 2. Because `nsh-longbridge` computes each control's internal `line_height(text-control)` without
 *    `fontScale`, shrinking `control-height-*` below that line box causes vertical cramping/misalignment.
 *    Minimum floors (`19 / 22 / 24.5 / 28`) keep button/input/badge text optically centered at 85–95%.
 */
export function buildScaledTheme(base: ThemePayload, scale: number): ThemePayload {
  const s = clampZoom(scale);
  const baseTheme = base.cssVars.theme ?? {};
  const baseRadius = parsePxToken(baseTheme.radius, 9);
  const baseButtonRadius = parsePxToken(baseTheme["button-radius"], 8);
  const baseControlHeight = parsePxToken(baseTheme["control-height"], 28);
  const baseSpacing = parsePxToken(baseTheme.spacing, 4);

  return {
    cssVars: {
      theme: {
        ...baseTheme,
        spacing: pxStr(Math.max(3, baseSpacing * s)),
        radius: pxStr(Math.max(6, baseRadius * s)),
        "button-radius": pxStr(Math.max(5.5, baseButtonRadius * s)),
        "control-height": pxStr(Math.max(24.5, baseControlHeight * s)),
        "control-height-xs": pxStr(Math.max(19, (baseControlHeight - 8) * s)),
        "control-height-sm": pxStr(Math.max(22, (baseControlHeight - 4) * s)),
        "control-height-md": pxStr(Math.max(24.5, baseControlHeight * s)),
        "control-height-lg": pxStr(Math.max(28, (baseControlHeight + 4) * s)),
        "icon-size-xs": pxStr(Math.max(10.5, 12 * s)),
        "icon-size-sm": pxStr(Math.max(12, 14 * s)),
        "icon-size-md": pxStr(Math.max(13.5, 16 * s)),
        "icon-size-lg": pxStr(Math.max(14, 16 * s)),
      },
      ...(base.cssVars.light ? { light: { ...base.cssVars.light } } : {}),
      ...(base.cssVars.dark ? { dark: { ...base.cssVars.dark } } : {}),
    },
  };
}
