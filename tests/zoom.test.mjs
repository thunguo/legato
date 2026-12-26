import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  buildScaledTheme,
  canZoomIn,
  canZoomOut,
  clampZoom,
  DEFAULT_ZOOM,
  formatZoomPercent,
  isDefaultZoom,
  MAX_ZOOM,
  MIN_OPTICAL_FONT_PX,
  MIN_ZOOM,
  nextZoomIn,
  nextZoomOut,
  opticalFontSize,
  parseStoredZoom,
  scalePx,
  ZOOM_STEPS,
} from "../ui/zoomLogic.ts";

const baseTheme = JSON.parse(readFileSync(new URL("../ui/theme.json", import.meta.url), "utf8"));

test("zoom stepping traverses calibrated macOS ZOOM_STEPS cleanly and respects bounds", () => {
  assert.equal(DEFAULT_ZOOM, 1);
  assert.equal(MIN_ZOOM, 0.85);
  assert.equal(MAX_ZOOM, 1.5);

  let z = DEFAULT_ZOOM;
  const visitedUp = [z];
  while (canZoomIn(z)) {
    z = nextZoomIn(z);
    visitedUp.push(z);
  }
  assert.deepEqual(visitedUp, [1, 1.05, 1.1, 1.2, 1.3, 1.4, 1.5]);
  assert.equal(nextZoomIn(MAX_ZOOM), MAX_ZOOM);
  assert.equal(canZoomIn(MAX_ZOOM), false);

  z = DEFAULT_ZOOM;
  const visitedDown = [z];
  while (canZoomOut(z)) {
    z = nextZoomOut(z);
    visitedDown.push(z);
  }
  assert.deepEqual(visitedDown, [1, 0.95, 0.9, 0.85]);
  assert.equal(nextZoomOut(MIN_ZOOM), MIN_ZOOM);
  assert.equal(canZoomOut(MIN_ZOOM), false);
});

test("clampZoom, parseStoredZoom, formatZoomPercent, and scalePx handle edge cases", () => {
  assert.equal(clampZoom(2.5), MAX_ZOOM);
  assert.equal(clampZoom(0.2), MIN_ZOOM);
  assert.equal(clampZoom(Number.NaN), DEFAULT_ZOOM);
  assert.equal(clampZoom(-1), DEFAULT_ZOOM);

  assert.equal(parseStoredZoom("1.2"), 1.2);
  assert.equal(parseStoredZoom(" 0.9 "), 0.9);
  assert.equal(parseStoredZoom("0.75"), MIN_ZOOM);
  assert.equal(parseStoredZoom("99"), MAX_ZOOM);
  assert.equal(parseStoredZoom("invalid"), DEFAULT_ZOOM);
  assert.equal(parseStoredZoom(null), DEFAULT_ZOOM);

  assert.equal(isDefaultZoom(1), true);
  assert.equal(isDefaultZoom(1.05), false);
  assert.equal(formatZoomPercent(1), "100%");
  assert.equal(formatZoomPercent(0.95), "95%");
  assert.equal(formatZoomPercent(0.85), "85%");

  assert.equal(scalePx(244, 1), 244);
  assert.equal(scalePx(244, 1.25), 305);
  assert.equal(scalePx(13, 1.1), 14.5);
  assert.equal(ZOOM_STEPS.length >= 9, true);
});

test("opticalFontSize snaps rendered text to 0.5pt stops and guards CJK/micro readability floor", () => {
  // Default zoom passes size through verbatim.
  assert.equal(opticalFontSize(13.5, 1), 13.5);
  assert.equal(opticalFontSize(10.5, 1), 10.5);

  // At 85%: 13.5 * 0.85 = 11.475 -> snaps to crisp 11.5pt rendered.
  const body85 = opticalFontSize(13.5, 0.85);
  assert.equal(Math.round(body85 * 0.85 * 2) / 2, 11.5);

  // At 85%: 11 * 0.85 = 9.35 -> soft-floored to MIN_OPTICAL_FONT_PX (10pt) rendered.
  const caption85 = opticalFontSize(11, 0.85);
  assert.equal(Math.round(caption85 * 0.85 * 2) / 2, MIN_OPTICAL_FONT_PX);

  // A label already smaller than 10pt (e.g. 9.5pt) never inflates above its own baseline size.
  const tiny85 = opticalFontSize(9.5, 0.85);
  assert.equal(Math.round(tiny85 * 0.85 * 2) / 2, 9.5);

  // At 120%: 13.5 * 1.2 = 16.2 -> snaps cleanly to 16pt rendered.
  const body120 = opticalFontSize(13.5, 1.2);
  assert.equal(Math.round(body120 * 1.2 * 2) / 2, 16);
});

test("buildScaledTheme respects calibrated 28px/9px/8px baseline and Longbridge line-box floors", () => {
  // Zoomed in (120%): scales proportionally over the calibrated 28px/9px/8px theme.json baseline.
  const scaled120 = buildScaledTheme(baseTheme, 1.2);
  const t120 = scaled120.cssVars.theme;

  assert.ok(t120, "scaled theme section exists");
  // Critical: `text-control` stays unscaled because NSH's `setFontScale(1.2)` scales all `<Text>` natively.
  assert.equal(t120["text-control"], "13px");
  assert.equal(t120.duration, "120");

  assert.equal(t120.spacing, "5px");
  assert.equal(t120["control-height"], "33.5px");
  assert.equal(t120["control-height-xs"], "24px");
  assert.equal(t120["control-height-sm"], "29px");
  assert.equal(t120["control-height-md"], "33.5px");
  assert.equal(t120["control-height-lg"], "38.5px");
  assert.equal(t120["icon-size-xs"], "14.5px");
  assert.equal(t120["icon-size-sm"], "17px");
  assert.equal(t120["icon-size-md"], "19px");
  assert.equal(t120["icon-size-lg"], "19px");
  assert.equal(t120.radius, "11px");
  assert.equal(t120["button-radius"], "9.5px");

  // Zoomed out (85%): control heights stay comfortably above Longbridge's internal line-box so text stays centered.
  const scaled85 = buildScaledTheme(baseTheme, 0.85);
  const t85 = scaled85.cssVars.theme;
  assert.ok(t85);
  assert.equal(t85["text-control"], "13px");
  assert.equal(t85["control-height-xs"], "19px");
  assert.equal(t85["control-height-sm"], "22px");
  assert.equal(t85["control-height-md"], "24.5px");
  assert.equal(t85["control-height-lg"], "28px");
  assert.equal(t85.spacing, "3.5px");
  assert.equal(t85["icon-size-xs"], "10.5px");
  assert.equal(t85["icon-size-sm"], "12px");
  assert.equal(t85["icon-size-md"], "13.5px");

  // Light and dark semantic color palettes remain intact.
  assert.deepEqual(scaled120.cssVars.light, baseTheme.cssVars.light);
  assert.deepEqual(scaled120.cssVars.dark, baseTheme.cssVars.dark);
});
