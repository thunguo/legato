import { signal } from "nsh";
import { setTranslator } from "nsh-longbridge";
import { type ErrorCode } from "../generated/protocol.ts";
import {
  type Locale,
  type MessageKey,
  translate,
  translateErrorCode,
} from "./dictionary.ts";

export type { Locale, MessageKey };

const currentLocale = signal<Locale>("zh-CN");

const longbridgeZh: Record<string, string> = {
  Cancel: "取消",
  Close: "关闭",
  Clear: "清除",
  Search: "搜索",
  Loading: "加载中",
  "No results": "无匹配结果",
};

function syncLongbridgeTranslator(next: Locale): void {
  if (next === "zh-CN") {
    setTranslator((text: string) => longbridgeZh[text] ?? text);
  } else {
    setTranslator((text: string) => text);
  }
}

syncLongbridgeTranslator("zh-CN");

export function locale(): Locale {
  return currentLocale();
}

export function setLocale(next: Locale): void {
  currentLocale.set(next);
  syncLongbridgeTranslator(next);
}

export function t(key: MessageKey, params?: Record<string, string | number>): string {
  return translate(currentLocale(), key, params);
}

export function errorMessage(code: ErrorCode): string {
  return translateErrorCode(currentLocale(), code);
}
