import { notify } from "../utils/notify";
import { onBeforeUnmount } from "vue";
import { toMessage, useSettingsStore } from "../stores/settings";
import type { HotkeyStatus } from "../types/snaptrans";

/**
 * 改键 / 恢复默认成功返回后的提示，两页共用
 *
 * 注：命令返回 Err（格式不对、没有修饰键、和别的槽位重复）由调用方 catch 后 notify.error 显示后端文字；
 * registered = false 且有 error（系统注册失败，后端已回滚）由 SnaptransHotkey 的红色 Alert 显示，这里不另弹；
 * registered = false 且 error 为空（暂停期间等正常状态）只给中性提示，不当错误
 *
 * @param next 该槽位读回
 * @param action 改键还是恢复默认
 * @returns void
 */
export function notifyHotkeyResult(next: HotkeyStatus, action: "set" | "reset"): void {
  if (!next.accelerator) {
    notify.success(action === "reset" ? "已恢复默认：未设置" : "已取消快捷键");
    return;
  }
  if (next.registered) {
    notify.success(`${action === "reset" ? "已恢复默认，" : ""}快捷键已生效：${next.accelerator}`);
    return;
  }
  if (!next.error) {
    notify.info(`快捷键 ${next.accelerator} 已保存，暂未生效`);
  }
}

/**
 * 录快捷键时暂停 / 恢复全局快捷键，截图翻译页设置部分的 SettingsHotkeys 用（settings.md §5 settings_suspend_hotkeys【提案】）
 *
 * 注：暂停、恢复和用 enqueue 包起来的改键按顺序发，前一次结束才发下一次；「另一个槽位在录键就拦下」只在本页内有效
 *
 * @returns enqueue 排队执行；beforeRecord 传给 SnaptransHotkey 的 before-record；onRecording 接它的 recording 事件
 */
export function useHotkeyRecording(): {
  enqueue: <T>(task: () => Promise<T>) => Promise<T>;
  beforeRecord: () => Promise<boolean>;
  onRecording: (active: boolean) => void;
} {
  const store = useSettingsStore();
  let queue: Promise<void> = Promise.resolve();
  /** suspending = 正在等暂停结果，suspended = 已暂停、某个槽位在录键 */
  let phase: "idle" | "suspending" | "suspended" = "idle";
  let disposed = false;

  function enqueue<T>(task: () => Promise<T>): Promise<T> {
    const run = queue.then(task);
    queue = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  /**
   * 录键前先暂停全局快捷键，暂停成功才允许录键
   *
   * @returns 是否可以开始录键
   */
  async function beforeRecord(): Promise<boolean> {
    if (phase !== "idle") {
      notify.warning("请先完成正在录入的快捷键");
      return false;
    }
    phase = "suspending";
    try {
      await enqueue(() => store.suspendHotkeys(true));
    } catch {
      phase = "idle";
      notify.error("无法暂停全局快捷键，暂不能改键");
      return false;
    }
    phase = "suspended";
    if (disposed) {
      resume();
      return false;
    }
    return true;
  }

  /**
   * 恢复全局快捷键，失败用 notify.error 提示
   *
   * @returns void
   */
  function resume(): void {
    phase = "idle";
    void enqueue(async () => {
      try {
        await store.suspendHotkeys(false);
      } catch (cause) {
        notify.error(`恢复全局快捷键失败：${toMessage(cause)}`);
      }
    });
  }

  /**
   * 录完、取消、SnaptransHotkey 卸载时它发 recording(false)，这时恢复
   *
   * @param active 是否在录键
   * @returns void
   */
  function onRecording(active: boolean): void {
    if (!active && phase === "suspended") {
      resume();
    }
  }

  // 使用方先于子组件 SnaptransHotkey 卸载（Vue 先调父组件 beforeUnmount），这里先恢复；正在等暂停结果的，由 beforeRecord 收尾
  onBeforeUnmount(() => {
    disposed = true;
    if (phase === "suspended") {
      resume();
    }
  });

  return { enqueue, beforeRecord, onRecording };
}
