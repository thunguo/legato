export type ShortcutGroup = "navigation" | "session" | "workspace" | "inbox";

export interface ShortcutEntry {
  id: string;
  zh: string;
  en: string;
  /** Default platform-agnostic keymap binding string (e.g. `mod+k`, `ctrl+\``). Undefined for fixed contextual gestures. */
  binding?: string;
  /** Default human-readable macOS keycap string shown in Settings & menus. */
  kbd: string;
  group: ShortcutGroup;
  /** Whether this shortcut can be customized / cleared by the user. */
  configurable: boolean;
}

export type ShortcutOverrides = Record<string, string>;

export const DEFAULT_SHORTCUTS: readonly ShortcutEntry[] = [
  { id: "new_chat", zh: "新会话", en: "New Chat", binding: "mod+n", kbd: "⌘ N", group: "navigation", configurable: true },
  { id: "open_project", zh: "打开项目目录", en: "Open Project…", binding: "mod+o", kbd: "⌘ O", group: "navigation", configurable: true },
  { id: "command_palette", zh: "命令面板", en: "Command Palette", binding: "mod+k", kbd: "⌘ K", group: "navigation", configurable: true },
  { id: "search_chats", zh: "全文搜索会话", en: "Search Chats", binding: "mod+shift+f", kbd: "⇧ ⌘ F", group: "navigation", configurable: true },
  { id: "quick_file", zh: "快速打开文件", en: "Quick Open File", binding: "mod+p", kbd: "⌘ P", group: "navigation", configurable: true },
  { id: "inbox", zh: "打开收件箱", en: "Open Inbox", binding: "mod+i", kbd: "⌘ I", group: "navigation", configurable: true },
  { id: "memory", zh: "规则与记忆", en: "Rules & Memory", binding: "mod+shift+m", kbd: "⇧ ⌘ M", group: "navigation", configurable: true },
  { id: "settings", zh: "设置与偏好", en: "Settings…", binding: "mod+,", kbd: "⌘ ,", group: "navigation", configurable: true },

  { id: "overview", zh: "会话脉络面板", en: "Session Overview", binding: "mod+shift+o", kbd: "⇧ ⌘ O", group: "session", configurable: true },
  { id: "models", zh: "模型与推理强度", en: "Models & Effort", binding: "alt+m", kbd: "⌥ M", group: "session", configurable: true },
  { id: "agent_codex", zh: "切换到 Codex", en: "Switch to Codex", binding: "mod+1", kbd: "⌘ 1", group: "session", configurable: true },
  { id: "agent_claude", zh: "切换到 Claude Code", en: "Switch to Claude Code", binding: "mod+2", kbd: "⌘ 2", group: "session", configurable: true },
  { id: "steer_run", zh: "运行中立即中途引导", en: "Steer Active Run", kbd: "⌘ ↵", group: "session", configurable: false },
  { id: "accept_shape", zh: "采纳内联形态建议", en: "Accept Shape Suggestion", kbd: "Tab", group: "session", configurable: false },

  { id: "git", zh: "Git 工作树与变更", en: "Git Worktree & Diff", binding: "mod+shift+g", kbd: "⇧ ⌘ G", group: "workspace", configurable: true },
  { id: "terminal", zh: "切换交互式终端", en: "Toggle Terminal", binding: "ctrl+`", kbd: "⌃ `", group: "workspace", configurable: true },
  { id: "sidebar", zh: "切换侧栏", en: "Toggle Sidebar", binding: "mod+b", kbd: "⌘ B", group: "workspace", configurable: true },
  { id: "zoom_in", zh: "放大界面", en: "Zoom In", binding: "mod+plus", kbd: "⌘ +", group: "workspace", configurable: true },
  { id: "zoom_out", zh: "缩小界面", en: "Zoom Out", binding: "mod+minus", kbd: "⌘ −", group: "workspace", configurable: true },
  { id: "zoom_reset", zh: "重置界面缩放", en: "Actual Size", binding: "mod+0", kbd: "⌘ 0", group: "workspace", configurable: true },

  { id: "inbox_nav", zh: "收件箱上下切换", en: "Inbox Navigate", kbd: "J / K", group: "inbox", configurable: false },
  { id: "inbox_resolve", zh: "收件箱快速审批", en: "Inbox Quick Actions", kbd: "⌘ ↵ · ⇧ ⌘ ↵ · R", group: "inbox", configurable: false },
] as const;

const NAMED_KEYS = new Set([
  "plus",
  "minus",
  "space",
  "enter",
  "escape",
  "tab",
  "backspace",
  "delete",
  "insert",
  "up",
  "down",
  "left",
  "right",
  "home",
  "end",
  "pageup",
  "pagedown",
]);

const PUNCTUATION_KEYS = new Set([",", ".", "/", ";", "'", "[", "]", "\\", "`"]);

const CODE_TO_KEY: Record<string, string> = {
  Comma: ",",
  Period: ".",
  Slash: "/",
  Semicolon: ";",
  Quote: "'",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Backquote: "`",
  Minus: "minus",
  Equal: "plus",
  NumpadAdd: "plus",
  NumpadSubtract: "minus",
  Numpad0: "0",
  Space: "space",
  Enter: "enter",
  NumpadEnter: "enter",
  Escape: "escape",
  Tab: "tab",
  Backspace: "backspace",
  Delete: "delete",
  Insert: "insert",
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
  Home: "home",
  End: "end",
  PageUp: "pageup",
  PageDown: "pagedown",
};

const SHIFTED_SYMBOL_TO_BASE: Record<string, string> = {
  "!": "1",
  "@": "2",
  "#": "3",
  "$": "4",
  "%": "5",
  "^": "6",
  "&": "7",
  "*": "8",
  "(": "9",
  ")": "0",
  _: "minus",
  "+": "plus",
  "{": "[",
  "}": "]",
  "|": "\\",
  ":": ";",
  '"': "'",
  "<": ",",
  ">": ".",
  "?": "/",
  "~": "`",
};

const MODIFIER_ONLY_KEYS = new Set([
  "Meta",
  "Control",
  "Alt",
  "Shift",
  "Super",
  "Hyper",
  "AltGraph",
  "CapsLock",
  "NumLock",
  "ScrollLock",
  "Fn",
  "FnLock",
  "Dead",
  "Process",
  "Unidentified",
]);

/** System / OS / standard text-editing shortcuts that must never be overridden globally. */
export const RESERVED_BINDINGS = new Set([
  "mod+q",
  "mod+h",
  "mod+m",
  "mod+ctrl+f",
  "mod+w",
  "mod+tab",
  "alt+f4",
  "f11",
  "mod+c",
  "mod+v",
  "mod+x",
  "mod+a",
  "mod+z",
  "mod+shift+z",
]);

export function isFunctionKey(key: string): boolean {
  return /^f(?:[1-9]|1\d|2[0-4])$/.test(key);
}

function normalizeMainKey(raw: string): string | null {
  const k = raw.trim().toLowerCase();
  if (!k) return null;
  if (k === "=" || k === "+") return "plus";
  if (k === "-") return "minus";
  if (k === " ") return "space";
  if (k === "return") return "enter";
  if (k === "esc") return "escape";
  if (k === "arrowup") return "up";
  if (k === "arrowdown") return "down";
  if (k === "arrowleft") return "left";
  if (k === "arrowright") return "right";
  if (/^[a-z0-9]$/.test(k)) return k;
  if (PUNCTUATION_KEYS.has(k)) return k;
  if (NAMED_KEYS.has(k)) return k;
  if (isFunctionKey(k)) return k;
  return null;
}

/**
 * Canonicalize any binding string (e.g. `"Shift+Cmd+F"` -> `"mod+shift+f"`).
 * Returns `null` if invalid.
 */
export function normalizeBinding(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const parts = trimmed.split("+").map((p) => p.trim()).filter(Boolean);
  if (!parts.length) return null;

  let mod = false;
  let ctrl = false;
  let alt = false;
  let shift = false;
  let mainKey: string | null = null;

  for (let i = 0; i < parts.length; i++) {
    const token = parts[i].toLowerCase();
    const isLast = i === parts.length - 1;
    if (!isLast || ["mod", "cmd", "command", "meta", "super", "win", "cmdorctrl", "ctrl", "control", "alt", "opt", "option", "shift"].includes(token)) {
      if (token === "mod" || token === "cmd" || token === "command" || token === "meta" || token === "super" || token === "win" || token === "cmdorctrl") {
        mod = true;
        continue;
      }
      if (token === "ctrl" || token === "control") {
        ctrl = true;
        continue;
      }
      if (token === "alt" || token === "opt" || token === "option") {
        alt = true;
        continue;
      }
      if (token === "shift") {
        shift = true;
        continue;
      }
    }
    if (mainKey !== null) return null;
    mainKey = normalizeMainKey(parts[i]);
    if (!mainKey) return null;
  }

  if (!mainKey) return null;
  const mods: string[] = [];
  if (mod) mods.push("mod");
  if (ctrl) mods.push("ctrl");
  if (alt) mods.push("alt");
  if (shift) mods.push("shift");
  return [...mods, mainKey].join("+");
}

function formatKeyGlyph(key: string, os: "macos" | "other"): string {
  switch (key) {
    case "plus":
      return "+";
    case "minus":
      return os === "macos" ? "−" : "-";
    case "space":
      return os === "macos" ? "Space" : "Space";
    case "enter":
      return os === "macos" ? "↵" : "Enter";
    case "escape":
      return "Esc";
    case "tab":
      return os === "macos" ? "⇥" : "Tab";
    case "backspace":
      return os === "macos" ? "⌫" : "Backspace";
    case "delete":
      return os === "macos" ? "⌦" : "Del";
    case "up":
      return "↑";
    case "down":
      return "↓";
    case "left":
      return "←";
    case "right":
      return "→";
    case "pageup":
      return "PgUp";
    case "pagedown":
      return "PgDn";
    case "home":
      return "Home";
    case "end":
      return "End";
    default:
      return key.length === 1 ? key.toUpperCase() : key.toUpperCase();
  }
}

/**
 * Format a canonical binding string into human-readable keycaps (e.g. `"mod+shift+f"` -> `"⇧ ⌘ F"` on macOS).
 */
export function formatBindingToKbd(binding: string, os: "macos" | "other" = "macos", compact = false): string {
  const norm = normalizeBinding(binding);
  if (!norm) return "";
  const parts = norm.split("+");
  const main = parts[parts.length - 1];
  const mods = new Set(parts.slice(0, -1));

  if (os === "macos") {
    // Apple HIG modifier order: Control (⌃), Option (⌥), Shift (⇧), Command (⌘)
    const glyphs: string[] = [];
    if (mods.has("ctrl")) glyphs.push("⌃");
    if (mods.has("alt")) glyphs.push("⌥");
    if (mods.has("shift")) glyphs.push("⇧");
    if (mods.has("mod")) glyphs.push("⌘");
    glyphs.push(formatKeyGlyph(main, "macos"));
    return glyphs.join(compact ? "" : " ");
  }

  const tokens: string[] = [];
  if (mods.has("mod") || mods.has("ctrl")) tokens.push("Ctrl");
  if (mods.has("alt")) tokens.push("Alt");
  if (mods.has("shift")) tokens.push("Shift");
  tokens.push(formatKeyGlyph(main, "other"));
  return tokens.join("+");
}

export interface RecorderKeyEvent {
  key: string;
  code?: string;
  modifiers: {
    control: boolean;
    alt: boolean;
    shift: boolean;
    platform: boolean;
  };
}

export type RecordKeyOutcome =
  | { kind: "cancel" }
  | { kind: "clear" }
  | { kind: "ignore" }
  | { kind: "invalid"; reason: "need_modifier" | "reserved" | "unsupported"; label?: string }
  | { kind: "binding"; binding: string };

function resolveKeyFromEvent(e: RecorderKeyEvent): string | null {
  const code = e.code || "";
  if (/^Key[A-Z]$/.test(code)) return code.slice(3).toLowerCase();
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F(?:[1-9]|1\d|2[0-4])$/.test(code)) return code.toLowerCase();
  if (code && CODE_TO_KEY[code]) return CODE_TO_KEY[code];

  // Fallback to logical key (e.g. synthetic test events where `code === ""`)
  const key = e.key || "";
  if (SHIFTED_SYMBOL_TO_BASE[key]) return SHIFTED_SYMBOL_TO_BASE[key];
  return normalizeMainKey(key);
}

/**
 * Convert a hardware keydown event in the Settings Shortcut Recorder into a validated binding outcome.
 */
export function keyEventToBinding(e: RecorderKeyEvent, isMac = true): RecordKeyOutcome {
  if (MODIFIER_ONLY_KEYS.has(e.key)) return { kind: "ignore" };

  const hasAnyMod = e.modifiers.platform || e.modifiers.control || e.modifiers.alt || e.modifiers.shift;
  if (!hasAnyMod && (e.key === "Escape" || e.code === "Escape")) {
    return { kind: "cancel" };
  }
  if (!hasAnyMod && (e.key === "Backspace" || e.key === "Delete" || e.code === "Backspace" || e.code === "Delete")) {
    return { kind: "clear" };
  }

  const mainKey = resolveKeyFromEvent(e);
  if (!mainKey) {
    return { kind: "invalid", reason: "unsupported" };
  }

  const mod = isMac ? e.modifiers.platform : e.modifiers.control;
  const ctrl = isMac ? e.modifiers.control : false;
  const alt = e.modifiers.alt;
  const shift = e.modifiers.shift;

  if (!isFunctionKey(mainKey) && !mod && !ctrl && !alt) {
    return { kind: "invalid", reason: "need_modifier" };
  }

  const parts: string[] = [];
  if (mod) parts.push("mod");
  if (ctrl) parts.push("ctrl");
  if (alt) parts.push("alt");
  if (shift) parts.push("shift");
  parts.push(mainKey);
  const canonical = normalizeBinding(parts.join("+"));
  if (!canonical) {
    return { kind: "invalid", reason: "unsupported" };
  }

  if (RESERVED_BINDINGS.has(canonical)) {
    return {
      kind: "invalid",
      reason: "reserved",
      label: formatBindingToKbd(canonical, isMac ? "macos" : "other"),
    };
  }

  return { kind: "binding", binding: canonical };
}

export function effectiveBinding(id: string, overrides: ShortcutOverrides): string {
  if (Object.prototype.hasOwnProperty.call(overrides, id)) {
    return overrides[id] ?? "";
  }
  return DEFAULT_SHORTCUTS.find((s) => s.id === id)?.binding ?? "";
}

export function findShortcutConflict(
  id: string,
  binding: string,
  overrides: ShortcutOverrides,
): ShortcutEntry | null {
  const norm = normalizeBinding(binding);
  if (!norm) return null;
  for (const entry of DEFAULT_SHORTCUTS) {
    if (!entry.configurable || entry.id === id) continue;
    if (effectiveBinding(entry.id, overrides) === norm) {
      return entry;
    }
  }
  return null;
}

export function isShortcutCustomized(id: string, overrides: ShortcutOverrides): boolean {
  if (!Object.prototype.hasOwnProperty.call(overrides, id)) return false;
  const def = DEFAULT_SHORTCUTS.find((s) => s.id === id)?.binding ?? "";
  return (overrides[id] ?? "") !== def;
}

export function hasAnyCustomShortcut(overrides: ShortcutOverrides): boolean {
  return DEFAULT_SHORTCUTS.some((s) => s.configurable && isShortcutCustomized(s.id, overrides));
}

export function parseStoredOverrides(raw: string | null | undefined): ShortcutOverrides {
  if (!raw) return {};
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const validIds = new Set(DEFAULT_SHORTCUTS.filter((s) => s.configurable).map((s) => s.id));
    const clean: ShortcutOverrides = {};
    for (const [id, val] of Object.entries(parsed as Record<string, unknown>)) {
      if (!validIds.has(id) || typeof val !== "string") continue;
      if (val === "") {
        clean[id] = "";
      } else {
        const norm = normalizeBinding(val);
        if (norm && !RESERVED_BINDINGS.has(norm)) {
          clean[id] = norm;
        }
      }
    }
    return clean;
  } catch {
    return {};
  }
}
