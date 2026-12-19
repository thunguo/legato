// Native macOS system notification & Dock badge bridge built on NSH `Notifications`
// and `Window.get("main")`. Gracefully degrades in unsigned `nsh dev` builds where
// macOS reports `permission() === "unavailable"`.

import { Notifications, Storage, signal } from "nsh";
import { Window } from "nsh/desktop";
import type { AttentionItem } from "./generated/protocol.ts";
import { tr } from "./i18n/index.ts";

const NOTIFY_STORAGE_KEY = "legato.v2.system_notifications";
let pressListenerBound = false;
const notificationsEnabledSig = signal<boolean>(true);
const notifiedKeys = new Set<string>();
const pressCallbacks = new Set<(itemId: string) => void>();

// Hydrate persisted notification setting asynchronously from NSH Storage.
try {
  void Storage.getItem(NOTIFY_STORAGE_KEY)
    .then((raw) => {
      if (raw === "false" || raw === "0") {
        notificationsEnabledSig.set(false);
      }
    })
    .catch(() => {});
} catch {
  // Ignore storage unavailable in tests.
}

export function systemNotificationsEnabled(): boolean {
  return notificationsEnabledSig();
}

export function setSystemNotificationsEnabled(enabled: boolean): void {
  notificationsEnabledSig.set(enabled);
  try {
    void Storage.setItem(NOTIFY_STORAGE_KEY, enabled ? "true" : "false").catch(() => {});
  } catch {
    // Ignore storage unavailable in tests.
  }
  if (enabled) {
    try {
      void Notifications.permission()
        .then((perm) => {
          if (perm === "default") return Notifications.requestPermission();
        })
        .catch(() => {});
    } catch {
      // Ignore headless / test environment.
    }
  }
}

export function onSystemNotificationPress(cb: (itemId: string) => void): () => void {
  pressCallbacks.add(cb);
  if (!pressListenerBound) {
    pressListenerBound = true;
    try {
      Notifications.on("press", ({ id }) => {
        try {
          Window.get("main")?.focus();
        } catch {
          // Ignore headless / test window errors.
        }
        for (const fn of pressCallbacks) {
          try {
            fn(id);
          } catch {
            // Isolate callback errors.
          }
        }
      });
    } catch {
      // Notifications unavailable in headless test environments.
    }
  }
  return () => {
    pressCallbacks.delete(cb);
  };
}

/** Sync macOS Dock icon badge strictly with actionable blocking count (never activity count). */
export function syncAppDockBadge(actionableCount: number): void {
  const safe = Math.max(0, Math.floor(actionableCount));
  try {
    void Notifications.setBadge(safe).catch(() => {});
  } catch {
    // Ignore when notifications capability is unavailable.
  }
}

function isMainWindowFocused(): boolean {
  try {
    const state = Window.get("main")?.state();
    return state ? state.focused && state.visible && !state.minimized : false;
  } catch {
    return true;
  }
}

/**
 * Notify the user via macOS system notification when the app is in the background:
 * - New blocking items (`pending` / `needs_redo`)
 * - Completed / failed run notifications once model summary settles (or handoff_done)
 */
export async function maybeNotifyAttentionItem(item: AttentionItem): Promise<void> {
  if (!notificationsEnabledSig()) return;
  if (isMainWindowFocused()) return;

  const shouldNotifyBlocking =
    item.blocking && (item.status === "pending" || item.status === "needs_redo");
  const shouldNotifyActivity =
    !item.blocking &&
    item.read_at == null &&
    (item.kind === "handoff_done" ||
      item.summary_state === "ready" ||
      item.summary_state === "failed");

  if (!shouldNotifyBlocking && !shouldNotifyActivity) return;

  const dedupKey = `${item.id}:${item.blocking ? item.status : item.summary_state}`;
  if (notifiedKeys.has(dedupKey)) return;
  notifiedKeys.add(dedupKey);
  if (notifiedKeys.size > 400) {
    const first = notifiedKeys.values().next().value;
    if (first) notifiedKeys.delete(first);
  }

  const title = item.blocking
    ? tr(`需要你处理 · ${item.workspace_name}`, `Action needed · ${item.workspace_name}`)
    : item.summary?.headline || item.title;
  const body = item.blocking
    ? `${item.title}${item.question && item.question !== item.title ? ` — ${item.question}` : ""}`
    : item.summary?.summary || item.question || item.original_input;

  const formattedBody = item.thread_title
    ? `${item.thread_title} — ${body}`.slice(0, 220)
    : body.slice(0, 220);

  try {
    const perm = await Notifications.permission();
    if (perm === "granted") {
      await Notifications.show({
        id: item.id,
        title,
        body: formattedBody,
      });
      return;
    }
    if (perm === "default") {
      const asked = await Notifications.requestPermission();
      if (asked === "granted") {
        await Notifications.show({
          id: item.id,
          title,
          body: formattedBody,
        });
        return;
      }
    }
  } catch {
    // Unsigned `nsh dev` builds return "unavailable" or throw; fall through to Dock attention.
  }

  if (item.blocking) {
    try {
      Window.get("main")?.requestAttention({ critical: false });
    } catch {
      // Ignore in headless tests.
    }
  }
}

export function dismissItemNotification(itemId: string): void {
  try {
    void Notifications.close(itemId).catch(() => {});
  } catch {
    // Ignore when unavailable.
  }
}
