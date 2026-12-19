import { signal, Storage } from "nsh";
import { setTranslator } from "nsh-longbridge";
import { type ErrorCode } from "../generated/protocol.ts";
import {
  type Locale,
  type MessageKey,
  translate,
  translateErrorCode,
} from "./dictionary.ts";

export type { Locale, MessageKey };

const LOCALE_STORAGE_KEY = "legato.v2.locale";
const currentLocale = signal<Locale>("zh-CN");

const longbridgeZh: Record<string, string> = {
  loading: "加载中",
  close: "关闭",
  back: "返回",
  search: "搜索",
  clear: "清除",
  remove: "移除",
  "no-items": "没有符合条件的选项",
  cancel: "取消",
  apply: "应用",
  done: "完成",
  create: "创建",
  "select-all": "全选",
  "clear-selection": "清除选择",
  "command-palette": "命令面板",
  "more-tabs": "更多标签页",
  previous: "上一项",
  next: "下一项",
};

function syncLongbridgeTranslator(next: Locale): void {
  if (next === "zh-CN") {
    setTranslator((key: string) => longbridgeZh[key] ?? null);
  } else {
    setTranslator(() => null);
  }
}

syncLongbridgeTranslator("zh-CN");

void Storage.getItem(LOCALE_STORAGE_KEY)
  .then((saved) => {
    if (saved === "zh-CN" || saved === "en-US") {
      currentLocale.set(saved);
      syncLongbridgeTranslator(saved);
    }
  })
  .catch(() => {});

export function locale(): Locale {
  return currentLocale();
}

export function setLocale(next: Locale): void {
  currentLocale.set(next);
  syncLongbridgeTranslator(next);
  void Storage.setItem(LOCALE_STORAGE_KEY, next).catch(() => {});
}

export function toggleLocale(): void {
  setLocale(currentLocale() === "zh-CN" ? "en-US" : "zh-CN");
}

export function t(key: MessageKey, params?: Record<string, string | number>): string {
  return translate(currentLocale(), key, params);
}

export function tr(zh: string, en: string): string {
  return currentLocale() === "en-US" ? en : zh;
}

export function errorMessage(code: ErrorCode): string {
  return translateErrorCode(currentLocale(), code);
}
