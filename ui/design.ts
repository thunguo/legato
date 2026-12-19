// Legato Studio v2 design tokens.
// Strictly enforces the 4px spacing grid, 5 font sizes, and 3 font weights,
// resolving all surfaces from semantic variables in `ui/theme.json`.

import { colorScheme } from "nsh";
import themeFile from "./theme.json";

/** Strict 4px spacing grid. */
export const space = {
  xs: 4,
  sm: 8,
  md: 12,
  lg: 16,
  xl: 24,
  xxl: 32,
} as const;

/** Strictly 5 typographic sizes across the entire application. */
export const fontSize = {
  xs: 11,
  sm: 12,
  body: 13,
  title: 15,
  display: 20,
} as const;

/** Strictly 3 font weights across the entire application. */
export const fontWeight = {
  regular: "400" as const,
  medium: "500" as const,
  semibold: "600" as const,
};

export const radius = {
  sm: 6,
  md: 10,
  lg: 14,
  pill: 999,
} as const;

/** Markdown renderer options — always allow clickable links & inline images. */
export const MARKDOWN_OPTIONS = {
  links: true,
  images: true,
} as const;

export type SemanticColors = typeof themeFile.cssVars.light;

/** Current semantic palette resolved from `ui/theme.json` for the active NSH color scheme. */
export function palette(): SemanticColors {
  return colorScheme() === "dark" ? themeFile.cssVars.dark : themeFile.cssVars.light;
}

export function isDarkScheme(): boolean {
  return colorScheme() === "dark";
}
