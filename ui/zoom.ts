import { setFontScale, setTheme, signal, Storage, type Theme } from "nsh";
import baseThemeTokens from "./theme.json";
import {
  buildScaledTheme,
  canZoomIn,
  canZoomOut,
  clampZoom,
  DEFAULT_ZOOM,
  formatZoomPercent,
  isDefaultZoom,
  MAX_ZOOM,
  MIN_ZOOM,
  nextZoomIn,
  nextZoomOut,
  opticalFontSize,
  parseStoredZoom,
  scalePx,
  ZOOM_STEPS,
} from "./zoomLogic.ts";

export {
  canZoomIn,
  canZoomOut,
  DEFAULT_ZOOM,
  formatZoomPercent,
  isDefaultZoom,
  MAX_ZOOM,
  MIN_ZOOM,
  ZOOM_STEPS,
};

const ZOOM_STORAGE_KEY = "legato.v2.uiZoom";
const HUD_DURATION_MS = 1400;

/** Reactive current in-app UI zoom ratio (`1` = 100%). */
export const uiZoom = signal<number>(DEFAULT_ZOOM);

/** Transient zoom HUD indicator shown briefly after keyboard/menu zoom changes. */
export const zoomHud = signal<{ scale: number; percent: string; seq: number } | null>(null);

let hudTimer: ReturnType<typeof setTimeout> | undefined;
let hudSeq = 0;

function syncNativeZoom(scale: number): void {
  const isDefault = isDefaultZoom(scale);
  try {
    setFontScale(isDefault ? "system" : scale);
  } catch (e) {
    console.warn("无法设置界面文字缩放", scale, e);
  }
  try {
    setTheme(isDefault ? null : (buildScaledTheme(baseThemeTokens as Theme, scale) as Theme));
  } catch (e) {
    console.warn("无法设置界面主题缩放", scale, e);
  }
}

function persistZoom(scale: number): void {
  if (isDefaultZoom(scale)) {
    void Storage.removeItem(ZOOM_STORAGE_KEY).catch(() => {});
  } else {
    void Storage.setItem(ZOOM_STORAGE_KEY, String(scale)).catch(() => {});
  }
}

function flashZoomHud(scale: number): void {
  if (hudTimer !== undefined) {
    clearTimeout(hudTimer);
  }
  const seq = ++hudSeq;
  zoomHud.set({ scale, percent: formatZoomPercent(scale), seq });
  hudTimer = setTimeout(() => {
    if (zoomHud()?.seq === seq) {
      zoomHud.set(null);
    }
    hudTimer = undefined;
  }, HUD_DURATION_MS);
}

export function dismissZoomHud(): void {
  if (hudTimer !== undefined) {
    clearTimeout(hudTimer);
    hudTimer = undefined;
  }
  zoomHud.set(null);
}

/** Apply a new UI zoom ratio across NSH fontScale, Longbridge tokens, and Legato layout primitives. */
export function setUiZoom(scale: number, options?: { hud?: boolean; persist?: boolean }): number {
  const clamped = clampZoom(scale);
  uiZoom.set(clamped);
  syncNativeZoom(clamped);
  if (options?.persist !== false) {
    persistZoom(clamped);
  }
  if (options?.hud !== false) {
    flashZoomHud(clamped);
  }
  return clamped;
}

export function zoomIn(showHud = true): number {
  return setUiZoom(nextZoomIn(uiZoom()), { hud: showHud });
}

export function zoomOut(showHud = true): number {
  return setUiZoom(nextZoomOut(uiZoom()), { hud: showHud });
}

export function resetUiZoom(showHud = true): number {
  return setUiZoom(DEFAULT_ZOOM, { hud: showHud });
}

/** Reactive layout size helper: scales `px` proportionally to `uiZoom()`. */
export function sz(px: number): number {
  return scalePx(px, uiZoom());
}

/** Reactive optical font size helper: snaps rendered text to 0.5pt stops with a soft 10pt floor. */
export function fontPx(size: number): number {
  return opticalFontSize(size, uiZoom());
}

// Hydrate persisted zoom preference on launch (silent — no startup HUD flash).
void Storage.getItem(ZOOM_STORAGE_KEY)
  .then((raw) => {
    const saved = parseStoredZoom(raw);
    if (!isDefaultZoom(saved)) {
      setUiZoom(saved, { hud: false, persist: false });
    }
  })
  .catch(() => {});
