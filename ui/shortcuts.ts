import { platform, signal, Storage } from "nsh";
import { tr } from "./i18n/index.ts";
import {
  DEFAULT_SHORTCUTS,
  effectiveBinding,
  findShortcutConflict,
  formatBindingToKbd,
  hasAnyCustomShortcut,
  isShortcutCustomized,
  keyEventToBinding,
  normalizeBinding,
  parseStoredOverrides,
  RESERVED_BINDINGS,
  type RecorderKeyEvent,
  type RecordKeyOutcome,
  type ShortcutEntry,
  type ShortcutGroup,
  type ShortcutOverrides,
} from "./shortcutLogic.ts";

export {
  DEFAULT_SHORTCUTS,
  formatBindingToKbd,
  keyEventToBinding,
  normalizeBinding,
  RESERVED_BINDINGS,
  type RecorderKeyEvent,
  type RecordKeyOutcome,
  type ShortcutEntry,
  type ShortcutGroup,
  type ShortcutOverrides,
};

export const SHORTCUTS: readonly ShortcutEntry[] = DEFAULT_SHORTCUTS;

const SHORTCUTS_STORAGE_KEY = "legato.v2.shortcuts";

const customOverrides = signal<ShortcutOverrides>({});

/**
 * Non-null while the user is actively recording a new keystroke in Settings -> Shortcuts.
 * `ui/navigation.tsx` suspends global `keymap.bind` & menu shortcuts while recording so pressing
 * an existing binding (like `⌘K`) gets captured by the recorder instead of triggering the command.
 */
export const recordingShortcut = signal<string | null>(null);

/**
 * Tracks whether an embedded `<Terminal>` or `<Editor>` currently holds keyboard focus so
 * `ui/navigation.tsx` avoids intercepting editor/terminal keys via `overFocused: true`.
 */
const codeSurfaceFocusDepth = signal(0);
export function codeSurfaceFocused(): boolean {
  return codeSurfaceFocusDepth() > 0;
}
export function setCodeSurfaceFocused(focused: boolean): void {
  codeSurfaceFocusDepth.update((n) => (focused ? n + 1 : Math.max(0, n - 1)));
}

void Storage.getItem(SHORTCUTS_STORAGE_KEY)
  .then((raw) => {
    const parsed = parseStoredOverrides(raw);
    if (Object.keys(parsed).length > 0) {
      customOverrides.set(parsed);
    }
  })
  .catch(() => {});

function persistOverrides(next: ShortcutOverrides): void {
  if (Object.keys(next).length === 0) {
    void Storage.removeItem(SHORTCUTS_STORAGE_KEY).catch(() => {});
  } else {
    void Storage.setItem(SHORTCUTS_STORAGE_KEY, JSON.stringify(next)).catch(() => {});
  }
}

export function isMacPlatform(): boolean {
  return platform.os === "macos";
}

export function shortcutById(id: string): ShortcutEntry | undefined {
  return SHORTCUTS.find((s) => s.id === id);
}

/** Reactive current canonical keymap binding for `id` (`""` when unbound or non-configurable). */
export function shortcutBinding(id: string): string {
  return effectiveBinding(id, customOverrides());
}

/** Reactive formatted keycap string (`"⌘ K"`, `"⇧ ⌘ F"`) for `id`, or `""` if unbound. */
export function shortcutKbd(id: string, compact = false): string {
  const entry = shortcutById(id);
  if (!entry) return "";
  if (!entry.configurable) return entry.kbd;
  const binding = shortcutBinding(id);
  if (!binding) return "";
  return formatBindingToKbd(binding, isMacPlatform() ? "macos" : "other", compact);
}

/** Reactive tooltip suffix like `"  ⌘K"` (or `""` if unbound). */
export function shortcutTipSuffix(id: string): string {
  const kbd = shortcutKbd(id, true);
  return kbd ? `  ${kbd}` : "";
}

export function shortcutCustomized(id: string): boolean {
  return isShortcutCustomized(id, customOverrides());
}

export function anyShortcutCustomized(): boolean {
  return hasAnyCustomShortcut(customOverrides());
}

export function shortcutConflictFor(id: string, binding: string): ShortcutEntry | null {
  return findShortcutConflict(id, binding, customOverrides());
}

/**
 * Save a custom binding (or `""` to unbind) for `id`.
 * Pass `replaceConflictId` to atomically unbind a conflicting shortcut in one update.
 */
export function setShortcutBinding(id: string, binding: string, replaceConflictId?: string): boolean {
  const entry = shortcutById(id);
  if (!entry?.configurable) return false;
  const trimmed = binding.trim();
  const normalized = trimmed === "" ? "" : normalizeBinding(trimmed);
  if (trimmed !== "" && (!normalized || RESERVED_BINDINGS.has(normalized))) {
    return false;
  }

  const next: ShortcutOverrides = { ...customOverrides() };
  if (replaceConflictId && replaceConflictId !== id) {
    next[replaceConflictId] = "";
  }
  const defaultVal = entry.binding ?? "";
  if (normalized === defaultVal) {
    delete next[id];
  } else {
    next[id] = normalized ?? "";
  }
  customOverrides.set(next);
  persistOverrides(next);
  return true;
}

export function resetShortcut(id: string): void {
  const entry = shortcutById(id);
  if (!entry?.configurable) return;
  const current = customOverrides();
  if (!Object.prototype.hasOwnProperty.call(current, id)) return;
  const next: ShortcutOverrides = { ...current };
  const defaultVal = entry.binding ?? "";
  // If another shortcut currently hijacked our default, unbind that one so resetting never creates duplicates.
  if (defaultVal) {
    const conflict = findShortcutConflict(id, defaultVal, next);
    if (conflict) {
      next[conflict.id] = "";
    }
  }
  delete next[id];
  customOverrides.set(next);
  persistOverrides(next);
}

export function resetAllShortcuts(): void {
  customOverrides.set({});
  persistOverrides({});
}

export function shortcutGroupTitle(group: ShortcutGroup): string {
  switch (group) {
    case "navigation":
      return tr("全局导航", "Navigation");
    case "session":
      return tr("会话与执行者", "Session & Agents");
    case "workspace":
      return tr("工作区与面板", "Workspace & Panels");
    case "inbox":
      return tr("收件箱操作", "Inbox Triage");
  }
}
