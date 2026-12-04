import { onBeforeUnmount, onMounted } from "vue";

/**
 * 离开页面前同步执行一次：组件卸载（路由切换也是卸载，AppShell 的 router-view 没套 KeepAlive）、pagehide、beforeunload、
 * visibilitychange 变为 hidden
 *
 * 注：不用 getCurrentWindow().onCloseRequested：@tauri-apps/api 2.12.4 window.js 里它的包装在 handler 返回后
 * 只要没 preventDefault 就调 this.destroy()，会和后端「关窗只隐藏」的拦截冲突；所以只听浏览器事件
 *
 * @param task 要立即执行的任务，需同步发出写入
 * @returns void
 */
export function usePageLeave(task: () => void): void {
  function onPageLeave(): void {
    task();
  }

  function onVisibilityChange(): void {
    if (document.visibilityState === "hidden") {
      task();
    }
  }

  onMounted(() => {
    window.addEventListener("pagehide", onPageLeave);
    window.addEventListener("beforeunload", onPageLeave);
    document.addEventListener("visibilitychange", onVisibilityChange);
  });

  onBeforeUnmount(() => {
    window.removeEventListener("pagehide", onPageLeave);
    window.removeEventListener("beforeunload", onPageLeave);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    task();
  });
}
