import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { onBeforeUnmount, onMounted } from "vue";
import { useRouter } from "vue-router";
import { showNotice } from "../components/app-dialog-state";
import { snaptransSettingsLocation } from "../features/snaptrans/settings-anchor";
import { toMessage, useSnaptransStore } from "../stores/snaptrans";

/** 后端发给主窗口的未授权事件（规格 §7.5） */
const needPermissionEvent = "snaptrans://need-permission";

/** 后端发给主窗口的跳转事件，不带 payload（总架构 2026-10-17 定） */
const showMainEvent = "snaptrans://show-main";

/** 后端通知待取，事件本身不包含译文 */
const noticeEvent = "snaptrans://notice";

/**
 * 处理主窗口的截图翻译跳转、权限状态和应用内提示
 *
 * @returns void
 */
export function useSnaptransEvents(): void {
  const router = useRouter();
  const store = useSnaptransStore();
  const unlisteners: UnlistenFn[] = [];
  let disposed = false;
  let noticeRead = Promise.resolve();

  function readNotices(): void {
    noticeRead = noticeRead.then(async () => {
      if (disposed) return;
      const messages = await invoke<string[]>("settings_take_snaptrans_notices");
      if (disposed) return;
      for (const message of messages) showNotice("截图翻译", message);
    }).catch((cause) => {
      console.error(toMessage(cause, "读取截图翻译提示失败"));
    });
  }

  function keep(off: UnlistenFn): void {
    if (disposed) {
      off();
    } else {
      unlisteners.push(off);
    }
  }

  onMounted(async () => {
    // 用当前窗口的 listen，只收发给本窗口的事件；全局 listen 默认 target 为 Any，会收到发给任何窗口的事件
    const current = getCurrentWebviewWindow();
    void current.listen(noticeEvent, readNotices)
      .then(keep)
      .catch((cause) => console.error(toMessage(cause, "无法监听截图翻译提示")))
      .finally(readNotices);
    keep(
      await current.listen(needPermissionEvent, async () => {
        await router.push("/snaptrans");
        try {
          await store.checkPermission();
        } catch (cause) {
          console.error(toMessage(cause, "读取屏幕录制权限失败"));
        }
      }),
    );
    keep(await current.listen<string>("settings://open", ({ payload }) => {
      if (payload === "general") void router.push("/settings");
      if (payload === "snaptrans") void router.push(snaptransSettingsLocation);
    }));
    keep(
      await current.listen(showMainEvent, () => {
        void router.push(snaptransSettingsLocation);
      }),
    );
  });

  onBeforeUnmount(() => {
    disposed = true;
    unlisteners.splice(0).forEach((off) => off());
  });
}
