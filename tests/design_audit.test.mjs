import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const ROOT = new URL("..", import.meta.url).pathname;
const STORES_DIR = join(ROOT, "ui/stores");

function listFiles(dir, exts) {
  return readdirSync(dir)
    .filter((name) => exts.some((ext) => name.endsWith(ext)))
    .map((name) => join(dir, name));
}

const storeFiles = listFiles(STORES_DIR, [".ts", ".tsx"]);

test("design audit: PR #7 Longbridge UI boundary (scripts/check-ui.py) passes", () => {
  const output = execFileSync("python3", [join(ROOT, "scripts/check-ui.py")], {
    cwd: ROOT,
    encoding: "utf8",
  });
  assert.match(output, /Longbridge UI checks passed/);
});

test("design audit: zero setInterval polling in v2 domain stores", () => {
  for (const file of storeFiles) {
    const src = readFileSync(file, "utf8");
    assert.ok(
      !src.includes("setInterval("),
      `Forbidden setInterval polling found in ${file}`,
    );
  }
});

test("design audit: zero raw hex color literals in v2 domain stores", () => {
  const hexRe = /["']#[0-9a-fA-F]{3,8}["']/;
  for (const file of storeFiles) {
    const src = readFileSync(file, "utf8");
    assert.ok(
      !hexRe.test(src),
      `Raw hex color literal found in ${file}; use semantic theme tokens from ui/theme.json`,
    );
  }
});
