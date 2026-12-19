export type InboxKeyAction =
  | "next"
  | "prev"
  | "approve"
  | "approve_similar"
  | "reject"
  | "clear";

export interface KeyModifiers {
  metaKey?: boolean;
  ctrlKey?: boolean;
  shiftKey?: boolean;
}

/**
 * Resolve Linear-grade keyboard shortcuts for the unified Approval Inbox:
 * - `j` / `ArrowDown` -> select next pending item
 * - `k` / `ArrowUp` -> select previous pending item
 * - `Cmd+Enter` / `Ctrl+Enter` -> approve selected item
 * - `Shift+Cmd+Enter` / `Shift+Ctrl+Enter` -> approve selected + similar items in same thread
 * - `r` -> reject / request changes
 * - `Escape` -> clear selection
 */
export function resolveInboxShortcut(
  key: string,
  mods: KeyModifiers = {},
): InboxKeyAction | null {
  const cmd = Boolean(mods.metaKey || mods.ctrlKey);
  const shift = Boolean(mods.shiftKey);

  if (key === "Enter" && cmd) {
    return shift ? "approve_similar" : "approve";
  }
  if (cmd) return null;

  switch (key) {
    case "j":
    case "ArrowDown":
      return "next";
    case "k":
    case "ArrowUp":
      return "prev";
    case "r":
      return "reject";
    case "Escape":
      return "clear";
    default:
      return null;
  }
}

/** Move cursor deterministically across a list of pending approval IDs. */
export function moveInboxCursor(
  ids: string[],
  currentId: string | null,
  direction: "next" | "prev",
): string | null {
  if (ids.length === 0) return null;
  if (!currentId) {
    return direction === "next" ? ids[0] : ids[ids.length - 1];
  }
  const idx = ids.indexOf(currentId);
  if (idx === -1) return ids[0];
  if (direction === "next") {
    return ids[(idx + 1) % ids.length];
  }
  return ids[(idx - 1 + ids.length) % ids.length];
}
