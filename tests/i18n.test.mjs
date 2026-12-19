import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  enUS,
  translate,
  translateErrorCode,
  zhCN,
} from "../ui/i18n/dictionary.ts";

test("zh-CN and en-US dictionaries have identical keys and non-empty translations", () => {
  const zhKeys = Object.keys(zhCN).sort();
  const enKeys = Object.keys(enUS).sort();
  assert.deepEqual(zhKeys, enKeys);

  for (const key of zhKeys) {
    assert.ok(zhCN[key].trim().length > 0, `empty zh-CN copy for ${key}`);
    assert.ok(enUS[key].trim().length > 0, `empty en-US copy for ${key}`);
  }
});

test("every ErrorCode in ui/generated/protocol.ts has zh-CN and en-US copy", () => {
  const protocolSrc = readFileSync(
    new URL("../ui/generated/protocol.ts", import.meta.url),
    "utf8",
  );
  const blockMatch = protocolSrc.match(/export type ErrorCode =([\s\S]*?);/);
  assert.ok(blockMatch, "ErrorCode union must exist in generated protocol.ts");

  const codes = [...blockMatch[1].matchAll(/"([A-Z0-9_]+)"/g)].map((m) => m[1]);
  assert.ok(codes.length >= 15, `expected >= 15 error codes, found ${codes.length}`);

  for (const code of codes) {
    const zh = translateErrorCode("zh-CN", code);
    const en = translateErrorCode("en-US", code);
    assert.notEqual(zh, `error.${code}`, `missing zh-CN translation for ${code}`);
    assert.notEqual(en, `error.${code}`, `missing en-US translation for ${code}`);
  }
});

test("parameter interpolation works in both locales", () => {
  assert.equal(
    translate("zh-CN", "composer.agentsSelected", { count: 3 }),
    "已选 3 个 Agent",
  );
  assert.equal(
    translate("en-US", "composer.agentsSelected", { count: 3 }),
    "3 agents",
  );
});
