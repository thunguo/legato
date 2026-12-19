import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const ROOT = new URL("..", import.meta.url).pathname;
const COMPONENTS_DIR = join(ROOT, "ui/components");
const STORES_DIR = join(ROOT, "ui/stores");

function listFiles(dir, exts) {
  return readdirSync(dir)
    .filter((name) => exts.some((ext) => name.endsWith(ext)))
    .map((name) => join(dir, name));
}

const componentFiles = listFiles(COMPONENTS_DIR, [".tsx"]);
const storeFiles = listFiles(STORES_DIR, [".ts", ".tsx"]);
const allUiFiles = [join(ROOT, "App.tsx"), ...componentFiles, ...storeFiles];

test("design audit: zero setInterval polling anywhere in frontend", () => {
  for (const file of allUiFiles) {
    const src = readFileSync(file, "utf8");
    assert.ok(
      !src.includes("setInterval("),
      `Forbidden setInterval polling found in ${file}`,
    );
  }
});

test("design audit: zero raw hex color literals in screens and stores", () => {
  const hexRe = /["']#[0-9a-fA-F]{3,8}["']/;
  for (const file of allUiFiles) {
    const src = readFileSync(file, "utf8");
    assert.ok(
      !hexRe.test(src),
      `Raw hex color literal found in ${file}; use semantic palette() tokens from ui/theme.json`,
    );
  }
});

test("design audit: strict 5-size typography, 3-weight scale, and 4px spacing tokens", () => {
  const designSrc = readFileSync(join(ROOT, "ui/design.ts"), "utf8");
  // Verify exact 5 font sizes (11/12/13/15/20) and 3 font weights (400/500/600)
  for (const size of ["xs: 11", "sm: 12", "body: 13", "title: 15", "display: 20"]) {
    assert.ok(designSrc.includes(size), `ui/design.ts missing fontSize token ${size}`);
  }
  for (const weight of ['regular: "400"', 'medium: "500"', 'semibold: "600"']) {
    assert.ok(designSrc.includes(weight), `ui/design.ts missing fontWeight token ${weight}`);
  }
  // Verify components never hardcode numeric fontSize/padding/gap literals
  const rawFontRe = /fontSize:\s*\d+/;
  const rawWeightRe = /fontWeight:\s*["']\d+["']/;
  const rawSpacingRe = /\b(?:gap|padding|paddingHorizontal|paddingVertical|paddingTop|paddingBottom|paddingLeft|paddingRight):\s*\d+/;
  for (const file of componentFiles) {
    const src = readFileSync(file, "utf8");
    assert.ok(!rawFontRe.test(src), `Hardcoded numeric fontSize found in ${file}; use fontSize.*`);
    assert.ok(!rawWeightRe.test(src), `Hardcoded fontWeight found in ${file}; use fontWeight.*`);
    assert.ok(!rawSpacingRe.test(src), `Hardcoded numeric spacing found in ${file}; use space.*`);
  }
});

function extractOpeningTags(src, tagNames) {
  const results = [];
  const startRe = new RegExp(`<(${tagNames.join("|")})(?=[\\s/>])`, "g");
  for (const match of src.matchAll(startRe)) {
    const tagName = match[1];
    let i = match.index + match[0].length;
    let braceDepth = 0;
    let inQuote = null;
    while (i < src.length) {
      const ch = src[i];
      if (inQuote) {
        if (ch === "\\" && i + 1 < src.length) {
          i += 2;
          continue;
        }
        if (ch === inQuote) inQuote = null;
      } else if (ch === '"' || ch === "'" || ch === "`") {
        inQuote = ch;
      } else if (ch === "{") {
        braceDepth += 1;
      } else if (ch === "}") {
        braceDepth = Math.max(0, braceDepth - 1);
      } else if (ch === ">" && braceDepth === 0) {
        results.push({ tagName, attrs: src.slice(match.index, i + 1) });
        break;
      }
      i += 1;
    }
  }
  return results;
}

test("design audit: zero hover-only traps and full VoiceOver accessibilityLabel on form controls", () => {
  const hoverTrapRe = /\bonMouseEnter\b|\bonHover\b/;

  for (const file of componentFiles) {
    const src = readFileSync(file, "utf8");
    assert.ok(!hoverTrapRe.test(src), `Hover-only handler found in ${file}; use click-first Popover`);

    for (const { tagName, attrs } of extractOpeningTags(src, [
      "Input",
      "Textarea",
      "Select",
      "ToggleGroup",
    ])) {
      assert.ok(
        attrs.includes("accessibilityLabel="),
        `<${tagName}> in ${file} is missing accessibilityLabel for VoiceOver / keyboard a11y`,
      );
    }
  }
});
