import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { defineStore } from "pinia";
import { ref } from "vue";
import type {
  GeneralSettings,
  HotkeySlot,
  HotkeyStatusSet,
  LoginItemStatus,
  SettingsSnapshot,
  SnaptransSettings,
} from "../types/settings";
import type { HotkeyStatus } from "../types/snaptrans";

/** 后端改完设置后发的事件，payload 是 SettingsSnapshot（settings.md §5） */
const changedEvent = "settings://changed";

/** 通用设置操作键；login 和 open 分别对应开机启动和系统登录项面板 */
export type GeneralSettingsAction = keyof GeneralSettings | "login" | "open";

/**
 * 错误转成可展示的中文消息
 *
 * @param cause 调用抛出的错误
 * @param fallback 没有可用文字时的消息
 * @returns 消息
 */
export function toMessage(cause: unknown, fallback = "设置操作失败"): string {
  if (typeof cause === "string" && cause.trim()) {
    return cause;
  }
  if (cause instanceof Error && cause.message.trim()) {
    return cause.message;
  }
  return fallback;
}

/**
 * 设置（截图翻译 18 项 + 4 个快捷键）
 *
 * 注：显示值全部来自后端读回，这里不放默认值表；写失败时状态不变，错误抛给组件显示
 */
export const useSettingsStore = defineStore("settings", () => {
  /** 后端读回，未加载时为空 */
  const snapshot = ref<SettingsSnapshot | null>(null);
  /** 4 个槽位的快捷键读回，截图翻译页的快捷键行也读这里，只有这一份；未加载时为空 */
  const hotkeys = ref<HotkeyStatusSet | null>(null);
  /** 当前在途的通用设置操作，离开页面后仍保留 */
  const generalPending = ref<GeneralSettingsAction | null>(null);
  /** 是否正在读取 */
  const loading = ref(false);
  const error = ref<string | null>(null);
  let listening: Promise<void> | null = null;
  /** 进行中的快照读取；窗口恢复焦点和手动刷新共用同一次请求 */
  let reading: Promise<SettingsSnapshot | null> | null = null;
  /** 截图翻译设置写入队列的队尾，空闲时为空 */
  let writeTail: Promise<void> | null = null;
  /** 收到 settings://changed 的次数，用来判断命令返回后事件是否已经先到 */
  let changedSeq = 0;

  function applySnapshot(next: SettingsSnapshot): void {
    snapshot.value = next;
    hotkeys.value = next.hotkeys;
    error.value = null;
  }

  function applyHotkeys(next: HotkeyStatusSet): void {
    hotkeys.value = next;
    if (snapshot.value) {
      snapshot.value = { ...snapshot.value, hotkeys: next };
    }
  }

  /**
   * 读取设置快照并合并并发读取
   *
   * 注：读取时收到原生更新则保留事件中的新值
   *
   * @returns 读回，失败时为空，错误写进 error
   */
  function load(): Promise<SettingsSnapshot | null> {
    if (reading) return reading;
    loading.value = true;
    error.value = null;
    const seq = changedSeq;
    reading = invoke<SettingsSnapshot>("settings_load")
      .then((next) => {
        if (seq === changedSeq) applySnapshot(next);
        return snapshot.value;
      })
      .catch((cause: unknown) => {
        if (seq !== changedSeq) return snapshot.value;
        error.value = toMessage(cause, "读取设置失败");
        return null;
      })
      .finally(() => {
        reading = null;
        loading.value = false;
      });
    return reading;
  }

  /**
   * 写截图翻译设置（settings_set_snaptrans），快捷键字段后端会忽略
   *
   * @param settings 整份截图翻译设置
   * @returns 读回
   */
  async function setSnaptrans(settings: SnaptransSettings): Promise<SettingsSnapshot> {
    const next = await invoke<SettingsSnapshot>("settings_set_snaptrans", { settings });
    applySnapshot(next);
    return next;
  }

  /**
   * 执行单项通用设置操作
   *
   * 注：通用配置整份提交；切页不能重置写入锁
   *
   * @param key 设置字段或登录项操作
   * @param enabled 是否启用；打开面板时忽略
   * @returns void
   */
  async function saveGeneral(key: GeneralSettingsAction, enabled: boolean): Promise<void> {
    if (!snapshot.value || generalPending.value !== null) return;
    generalPending.value = key;
    const seq = changedSeq;
    try {
      if (key === "open") {
        await invoke<null>("settings_open_login_items");
      } else if (key === "login") {
        const loginItem = await invoke<LoginItemStatus>("settings_set_launch_at_login", { enabled });
        if (seq === changedSeq && snapshot.value) {
          snapshot.value = { ...snapshot.value, loginItem };
        }
      } else {
        const general = { ...snapshot.value.general, [key]: enabled };
        const next = await invoke<SettingsSnapshot>("settings_set_general", { general });
        if (seq === changedSeq) applySnapshot(next);
      }
    } finally {
      generalPending.value = null;
    }
  }

  /**
   * 改截图翻译设置里的几个字段：排队逐次写，轮到时才用当时最新的读回拼整份，前一次失败不影响后一次
   *
   * 注：队列空闲时同步发出 invoke（不经过微任务），离开页面、关窗前的立即写入靠这一点尽量赶在页面卸掉前发出
   *
   * @param patch 要改的字段
   * @returns 这一次的读回
   */
  function patchSnaptrans(patch: Partial<SnaptransSettings>): Promise<SettingsSnapshot> {
    const run = (): Promise<SettingsSnapshot> => {
      if (!snapshot.value) {
        return Promise.reject(new Error("设置还没读取，无法保存"));
      }
      return setSnaptrans({ ...snapshot.value.snaptrans, ...patch });
    };
    const task = writeTail ? writeTail.then(run) : run();
    const tail = task.then(
      () => undefined,
      () => undefined,
    );
    writeTail = tail;
    void tail.then(() => {
      if (writeTail === tail) {
        writeTail = null;
      }
    });
    return task;
  }

  /**
   * 改一个槽位的快捷键，空表示取消（settings_set_hotkey，后端 52f1120 lib.rs L259–263、mod.rs L490–531）
   *
   * 注：格式不对、没有修饰键、和别的槽位重复时命令返回 Err（抛给调用方显示后端文字）；
   * 系统注册失败时返回 Ok，该槽位 registered = false 且 error 有内容，后端已回滚
   *
   * @param slot 槽位
   * @param accelerator 例："Shift+Command+2"
   * @returns 该槽位的读回
   */
  async function setHotkey(slot: HotkeySlot, accelerator: string | null): Promise<HotkeyStatus> {
    const next = await invoke<HotkeyStatusSet>("settings_set_hotkey", { slot, accelerator });
    applyHotkeys(next);
    return next[slot];
  }

  /**
   * 恢复一个槽位的默认快捷键
   *
   * @param slot 槽位
   * @returns 该槽位的读回
   */
  async function resetHotkey(slot: HotkeySlot): Promise<HotkeyStatus> {
    const next = await invoke<HotkeyStatusSet>("settings_reset_hotkey", { slot });
    applyHotkeys(next);
    return next[slot];
  }

  /**
   * 录键期间临时注销 / 恢复全部全局快捷键（settings.md §5【提案】）
   *
   * @param suspended 是否暂停
   * @returns 4 个槽位的读回
   */
  async function suspendHotkeys(suspended: boolean): Promise<HotkeyStatusSet> {
    const next = await invoke<HotkeyStatusSet>("settings_suspend_hotkeys", { suspended });
    applyHotkeys(next);
    return next;
  }

  /**
   * 试听提示音
   *
   * @returns 后端 NSSound.play() 的结果
   */
  async function previewSound(): Promise<boolean> {
    return await invoke<boolean>("settings_preview_sound");
  }

  /**
   * 开始监听 settings://changed，重复调用只监听一次
   *
   * @returns void
   */
  async function listenChanges(): Promise<void> {
    if (!listening) {
      // 监听目标保持默认的 Any（总架构 2026-10-17 裁定）：设置是全应用共用的状态，托盘和其他窗口改的也要同步过来；
      // 后端用全局 emit，不用 emit_to；这和 snaptrans 按窗口发事件、按当前窗口 listen 的规则不同
      listening = listen<SettingsSnapshot>(changedEvent, (event) => {
        changedSeq += 1;
        applySnapshot(event.payload);
      }).then(
        () => undefined,
        (cause: unknown) => {
          listening = null;
          throw cause;
        },
      );
    }
    await listening;
  }

  return {
    snapshot,
    hotkeys,
    generalPending,
    loading,
    error,
    load,
    setSnaptrans,
    patchSnaptrans,
    saveGeneral,
    setHotkey,
    resetHotkey,
    suspendHotkeys,
    previewSound,
    listenChanges,
  };
});
