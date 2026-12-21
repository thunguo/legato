import type { AttentionItem } from "../generated/protocol.ts";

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
 * Resolve Linear-grade keyboard shortcuts for the unified Attention Inbox:
 * - `j` / `ArrowDown` -> select next item
 * - `k` / `ArrowUp` -> select previous item
 * - `Cmd+Enter` / `Ctrl+Enter` -> approve selected item
 * - `Shift+Cmd+Enter` / `Shift+Ctrl+Enter` -> approve selected + similar items in same thread
 * - `r` -> reject / deny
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

/** Move cursor deterministically across a list of inbox entry keys. */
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

/** Blocking items in `pending`, `asking`, `needs_redo`, or `awaiting_delivery` remain visible & actionable. */
export function isActionableAttention(item: AttentionItem): boolean {
  return (
    item.blocking &&
    (item.status === "pending" ||
      item.status === "asking" ||
      item.status === "needs_redo" ||
      item.status === "awaiting_delivery")
  );
}

/**
 * Sort actionable blocking items by `RankSeen` (unseen first, seen second) and within each
 * tier by `created_at ASC` (oldest waiting item first) so long-waiting agents are never buried.
 */
export function sortActionableAttention(items: AttentionItem[]): AttentionItem[] {
  return [...items].sort((a, b) => {
    const aSeen = a.seen_at != null ? 1 : 0;
    const bSeen = b.seen_at != null ? 1 : 0;
    if (aSeen !== bSeen) return aSeen - bSeen;
    if (a.created_at !== b.created_at) return a.created_at - b.created_at;
    return a.id.localeCompare(b.id);
  });
}

/** Return the single highest-priority blocking item (unseen + waiting longest) for `⇧⌘U`. */
export function findOldestBlockingItem(items: AttentionItem[]): AttentionItem | null {
  const actionable = sortActionableAttention(items.filter(isActionableAttention));
  return actionable[0] ?? null;
}

/** Count blocking items that need user attention (sidebar badge + macOS Dock badge). */
export function countActionableAttention(items: AttentionItem[]): number {
  let count = 0;
  for (const item of items) {
    if (
      item.blocking &&
      (item.status === "pending" || item.status === "asking" || item.status === "needs_redo")
    ) {
      count += 1;
    }
  }
  return count;
}

/** Count unread non-blocking activity items (shown separately from the actionable badge). */
export function countUnreadActivity(items: AttentionItem[]): number {
  let count = 0;
  for (const item of items) {
    if (!item.blocking && item.read_at == null) {
      count += 1;
    }
  }
  return count;
}

export interface InboxEntryGroup {
  key: string;
  primary: AttentionItem;
  items: AttentionItem[];
  isPermissionGroup: boolean;
}

/**
 * Group consecutive pending `permission` items sharing the same `group_key` (`run_id`)
 * into one list entry while keeping every other item standalone.
 * Preserves deterministic ordering (newest / highest urgency first).
 */
export function groupAttentionEntries(items: AttentionItem[]): InboxEntryGroup[] {
  const groups: InboxEntryGroup[] = [];
  const permGroupByKey = new Map<string, InboxEntryGroup>();

  for (const item of items) {
    const rawGroup = item.group_key || item.run_id;
    if (
      item.kind === "permission" &&
      item.blocking &&
      item.status === "pending" &&
      rawGroup
    ) {
      const gkey = `perm-group:${rawGroup}`;
      const existing = permGroupByKey.get(gkey);
      if (existing) {
        existing.items.push(item);
        continue;
      }
      const created: InboxEntryGroup = {
        key: gkey,
        primary: item,
        items: [item],
        isPermissionGroup: true,
      };
      permGroupByKey.set(gkey, created);
      groups.push(created);
    } else {
      groups.push({
        key: item.id,
        primary: item,
        items: [item],
        isPermissionGroup: false,
      });
    }
  }

  for (const group of groups) {
    if (group.isPermissionGroup && group.items.length < 2) {
      group.isPermissionGroup = false;
    }
  }

  return groups;
}
