// Native macOS Menu Bar Status Island & Global `⇧⌘U` Urgent-Blocking Jump
// built on NSH `Tray`, `GlobalShortcut`, and `Window` from `nsh/desktop`.
// Quiet monochrome icon while idle; lights up cleanly ONLY when blocking items await decision.

import { effect, platform } from "nsh";
import { GlobalShortcut, Tray, Window, type MenuItem, type TrayTitleRun } from "nsh/desktop";
import type { Client } from "./client";
import { locale, tr } from "./i18n/index.ts";
import {
  isActionableAttention,
  sortActionableAttention,
} from "./stores/inboxLogic.ts";
import {
  setSystemNotificationsEnabled,
  systemNotificationsEnabled,
  withdrawAllDeliveredNotifications,
} from "./systemNotify.ts";
import { theme as t } from "./common";

const GLOBAL_JUMP_KEY = "mod+shift+u";

function focusMainWindow(): void {
  try {
    const win = Window.get("main");
    if (win) {
      win.show();
      win.focus();
    }
  } catch {
    // Ignore in headless / test environments.
  }
  withdrawAllDeliveredNotifications();
}

function formatWaitMinutes(createdAtMs: number): string {
  const mins = Math.max(0, Math.floor((Date.now() - createdAtMs) / 60_000));
  if (mins < 1) return tr("刚刚", "just now");
  if (mins < 60) return tr(`已等 ${mins}m`, `${mins}m`);
  const hrs = Math.floor(mins / 60);
  return tr(`已等 ${hrs}h`, `${hrs}h`);
}

/**
 * Mounts the live macOS Menu Bar Status Island (`Tray.set`) and registers the global
 * `⇧⌘U` urgent-blocking jump shortcut (`GlobalShortcut.register`). Returns a disposer.
 */
export function mountDesktopStatusIsland(c: Client): () => void {
  if (!platform.desktop) return () => {};

  let registeredGlobal = false;
  try {
    void GlobalShortcut.register(GLOBAL_JUMP_KEY, () => {
      focusMainWindow();
      c.jumpToOldestBlocking();
    })
      .then((ok) => {
        registeredGlobal = ok;
      })
      .catch(() => {});
  } catch {
    // Ignore when GlobalShortcut is unavailable in tests.
  }

  effect(() => {
    locale();
    const allItems = c.attentionItems();
    const blocking = sortActionableAttention(allItems.filter(isActionableAttention));
    const activeRuns = c.data().active.length;
    const notifyOn = systemNotificationsEnabled();

    const title: TrayTitleRun[] | undefined =
      blocking.length > 0
        ? [
            { text: "● ", color: t().warning },
            { text: String(blocking.length) },
          ]
        : activeRuns > 0
          ? [{ text: `· ${activeRuns}` }]
          : undefined;

    const tooltip =
      blocking.length > 0
        ? tr(
            `Legato · ${blocking.length} 项阻塞等待你的决定`,
            `Legato · ${blocking.length} blocking item(s) awaiting decision`,
          )
        : activeRuns > 0
          ? tr(`Legato · ${activeRuns} 个任务运行中`, `Legato · ${activeRuns} active run(s)`)
          : tr("Legato · 全部就绪", "Legato · All clear");

    const blockingMenuItems: MenuItem[] = blocking.slice(0, 5).map((item) => ({
      label: `${item.workspace_name} · ${item.title.slice(0, 42)} (${formatWaitMinutes(item.created_at)})`,
      onSelect: () => {
        focusMainWindow();
        c.inboxWorkspace.set("__all__");
        c.inboxLane.set("actionable");
        c.inboxKey.set(item.id);
        c.go("inbox");
      },
    }));

    const menu: (MenuItem | null | undefined | false)[] = [
      blocking.length > 0
        ? {
            label: tr(
              `跳到最久等待阻塞项 (${blocking.length})`,
              `Jump to Oldest Blocking (${blocking.length})`,
            ),
            shortcut: GLOBAL_JUMP_KEY,
            onSelect: () => {
              focusMainWindow();
              c.jumpToOldestBlocking();
            },
          }
        : {
            label: tr("全部处理完毕", "All caught up"),
            disabled: true,
          },
      blockingMenuItems.length > 0 && { type: "separator" as const },
      ...blockingMenuItems,
      { type: "separator" as const },
      {
        label: tr("打开收件箱", "Open Inbox"),
        onSelect: () => {
          focusMainWindow();
          c.go("inbox");
        },
      },
      {
        label: tr("显示 Legato 主窗口", "Show Legato Window"),
        onSelect: () => focusMainWindow(),
      },
      { type: "separator" as const },
      {
        label: tr("后台系统通知", "Background Notifications"),
        checked: notifyOn,
        onSelect: () => setSystemNotificationsEnabled(!notifyOn),
      },
    ];

    try {
      Tray.set({
        tooltip,
        title,
        menu,
        onClick: () => {
          focusMainWindow();
          if (blocking.length > 0) {
            c.jumpToOldestBlocking();
          }
        },
      });
    } catch {
      // Ignore in headless tests where Tray is unavailable.
    }
  });

  return () => {
    if (registeredGlobal) {
      try {
        GlobalShortcut.unregister(GLOBAL_JUMP_KEY);
      } catch {
        // ignore
      }
    }
    try {
      Tray.set(null);
    } catch {
      // ignore
    }
  };
}
