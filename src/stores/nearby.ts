import { invoke, isTauri } from "@tauri-apps/api/core";
import { defineStore } from "pinia";
import { computed, ref, shallowRef } from "vue";
import type {
  NearbyConnection, NearbyEvents, NearbyMember, NearbyMessage, NearbyPage, NearbySettings,
  NearbySync, NearbyTransfer,
} from "../types/nearby";

const preferences = {
  autoReceive: "wishbox.nearby.autoReceive",
  sound: "wishbox.nearby.sound",
  notification: "wishbox.nearby.notification",
} as const;

/** 共享群组同步在主窗口生命周期内运行，切换工具时继续接收。 */
export const useNearbyStore = defineStore("nearby", () => {
  const settings = shallowRef<NearbySettings>({ profile: null, receiveFolder: "" });
  const messages = shallowRef<NearbyMessage[]>([]);
  const members = shallowRef<NearbyMember[]>([]);
  const transfers = shallowRef<NearbyTransfer[]>([]);
  const status = ref<"idle" | "connecting" | "online" | "offline">("idle");
  /** 是否仍在等待本地设置或首次群组同步结果 */
  const initializing = ref(isTauri());
  /** 本地传输设置的读取错误 */
  const settingsError = ref("");
  const connectionError = ref("");
  const hasMore = ref(false);
  const loadingHistory = ref(false);
  const autoReceive = ref(localStorage.getItem(preferences.autoReceive) !== "false");
  const sound = ref(localStorage.getItem(preferences.sound) === "true");
  const notification = ref(localStorage.getItem(preferences.notification) === "true");
  const options = { autoReceive, sound, notification };
  const onlineCount = computed(() => status.value === "online" ? members.value.filter((item) => item.isOnline).length : 0);
  const byTransferId = computed(() => new Map(transfers.value.map((item) => [item.id, item])));
  let generation = 0;
  let cursor = 0;
  let presence = 0;
  let synchronized = false;
  let beforeSequence: number | null = null;
  let clearThrough = 0;
  let transferRefresh = 0;
  let transferTimer = 0;
  let receiving = false;
  let nextDiscoveryAt = 0;
  const deleted = new Set<string>();
  const receiveRetryAt = new Map<string, number>();

  function handleVisibilityChange() {
    if (!document.hidden && settings.value.profile) {
      void updateTransfers();
    } else {
      scheduleTransferPoll();
    }
  }

  function nextTransferPollDelayMs(): number | null {
    if (!isTauri() || !settings.value.profile) return null;
    if (transfers.value.some((item) => item.status === "running")) {
      return document.hidden ? 3000 : 1000;
    }
    if (autoReceive.value && status.value === "online") {
      const ownId = settings.value.profile.deviceId;
      const now = Date.now();
      let earliest: number | null = null;
      for (const item of messages.value) {
        if (item.kind !== "file" || item.status !== "complete") continue;
        if (item.senderId === ownId || byTransferId.value.has(item.id)) continue;
        const retryAt = receiveRetryAt.get(item.id) ?? 0;
        const wait = retryAt <= now ? 1000 : Math.min(30000, retryAt - now);
        earliest = earliest == null ? wait : Math.min(earliest, wait);
      }
      if (earliest != null) return earliest;
    }
    return null;
  }

  function scheduleTransferPoll() {
    window.clearTimeout(transferTimer);
    transferTimer = 0;
    const delay = nextTransferPollDelayMs();
    if (delay == null) return;
    transferTimer = window.setTimeout(() => {
      transferTimer = 0;
      void updateTransfers();
    }, delay);
  }

  function setPreference(key: keyof typeof preferences, enabled: boolean) {
    options[key].value = enabled;
    localStorage.setItem(preferences[key], String(enabled));
    if (key === "autoReceive") {
      receiveRetryAt.clear();
      if (enabled && settings.value.profile) void updateTransfers();
      else scheduleTransferPoll();
    }
    if (key === "sound" && enabled) {
      void invoke("nearby_alert", { title: "", body: "", sound: true, notification: false }).catch(console.warn);
    }
  }

  function merge(rows: NearbyMessage[]) {
    const merged = new Map(messages.value.map((item) => [item.id, item]));
    for (const item of rows) {
      if (item.sequence > clearThrough && !deleted.has(item.id)) merged.set(item.id, item);
    }
    messages.value = [...merged.values()].sort((left, right) => left.sequence - right.sequence);
  }

  function setSnapshot(snapshot: NearbySync) {
    synchronized = true;
    cursor = snapshot.cursor;
    presence = snapshot.presenceVersion;
    members.value = snapshot.members;
    beforeSequence = snapshot.messages[0]?.sequence ?? null;
    hasMore.value = snapshot.hasMore;
    messages.value = snapshot.messages;
    status.value = "online";
    connectionError.value = "";
    initializing.value = false;
    void updateTransfers();
  }

  async function recoverAddress(current: number, force = false) {
    if (!force && Date.now() < nextDiscoveryAt) return;
    nextDiscoveryAt = Date.now() + 10000;
    const result = await invoke<NearbyConnection | null>("nearby_rediscover").catch(() => null);
    if (current !== generation || !result?.profile || !result.snapshot) return;
    settings.value = { ...settings.value, profile: result.profile };
    setSnapshot(result.snapshot);
  }

  /** 清空线和删除标记同时约束尚在网络中的历史请求。 */
  function applyEvents(batch: NearbyEvents) {
    cursor = batch.cursor;
    presence = batch.presenceVersion;
    members.value = batch.members;
    const merged = new Map(messages.value.map((item) => [item.id, item]));
    const incoming = new Map<string, NearbyMessage>();
    for (const event of batch.events) {
      if (event.kind === "upsert") {
        if (event.payload.sequence > clearThrough && !deleted.has(event.payload.id)) {
          const item = event.payload;
          const previous = merged.get(item.id);
          const arrived = item.kind === "text" ? !previous : item.status === "complete" && previous?.status !== "complete";
          if (arrived && item.senderId !== settings.value.profile?.deviceId) incoming.set(item.id, item);
          merged.set(item.id, item);
        }
      } else if (event.kind === "delete") {
        deleted.add(event.messageId);
        receiveRetryAt.delete(event.messageId);
        merged.delete(event.messageId);
      } else {
        clearThrough = Math.max(clearThrough, event.payload.throughSeq);
        for (const item of merged.values()) {
          if (item.sequence <= clearThrough) {
            merged.delete(item.id);
            receiveRetryAt.delete(item.id);
          }
        }
        hasMore.value = beforeSequence != null && beforeSequence > clearThrough && hasMore.value;
      }
    }
    messages.value = [...merged.values()].sort((left, right) => left.sequence - right.sequence);
    const latest = [...incoming.values()].filter((item) => merged.has(item.id)).pop();
    const show = notification.value && (!document.hasFocus() || document.hidden);
    if (latest && (sound.value || show)) {
      const body = latest.kind === "file" ? latest.name ?? "附件" : latest.text ?? "新消息";
      void invoke("nearby_alert", {
        title: `局域网传输 · ${latest.senderName}`, body: body.slice(0, 160), sound: sound.value, notification: show,
      }).catch(console.warn);
    }
    if (batch.events.length > 0) void updateTransfers();
  }

  async function poll(current: number, snapshot?: NearbySync) {
    if (snapshot) setSnapshot(snapshot);
    while (current === generation) {
      try {
        if (!synchronized) {
          const initial = await invoke<NearbySync>("nearby_sync");
          if (current !== generation) return;
          setSnapshot(initial);
        }
        const batch = await invoke<NearbyEvents>("nearby_events", {
          after: cursor, presence, waitMs: status.value === "online" ? 18000 : 0,
        });
        if (current !== generation) return;
        applyEvents(batch);
        status.value = "online";
        connectionError.value = "";
      } catch (error) {
        if (current !== generation) return;
        status.value = "offline";
        connectionError.value = String(error);
        initializing.value = false;
        await recoverAddress(current);
        await new Promise<void>((resolve) => window.setTimeout(resolve, 2500));
      }
    }
  }

  function reset() {
    window.clearTimeout(transferTimer);
    transferTimer = 0;
    generation += 1;
    messages.value = [];
    members.value = [];
    transfers.value = [];
    hasMore.value = false;
    loadingHistory.value = false;
    initializing.value = false;
    settingsError.value = "";
    connectionError.value = "";
    clearThrough = 0;
    beforeSequence = null;
    deleted.clear();
    receiveRetryAt.clear();
    nextDiscoveryAt = 0;
    synchronized = false;
    status.value = "idle";
  }

  function stop() {
    document.removeEventListener("visibilitychange", handleVisibilityChange);
    window.clearTimeout(transferTimer);
    transferTimer = 0;
    reset();
  }

  /**
   * 读取本地传输设置并启动共享群组同步
   *
   * @returns 本地设置读取结束后的 Promise
   */
  async function start() {
    if (!isTauri()) return;
    stop();
    settings.value = { profile: null, receiveFolder: "" };
    initializing.value = true;
    document.addEventListener("visibilitychange", handleVisibilityChange);
    const current = generation;
    try {
      const result = await invoke<NearbySettings>("nearby_settings");
      if (current !== generation) return;
      settings.value = result;
      if (!result.profile) {
        initializing.value = false;
        return;
      }
      status.value = "connecting";
      void updateTransfers();
      void poll(current);
    } catch (error) {
      if (current !== generation) return;
      status.value = "offline";
      settingsError.value = String(error);
      initializing.value = false;
    }
  }

  async function join(code?: string, name?: string) {
    const result = await invoke<NearbyConnection>("nearby_join", { code, name });
    if (result.profile && result.snapshot) {
      reset();
      settings.value = { ...settings.value, profile: result.profile };
      void poll(generation, result.snapshot);
    }
    return result.pending;
  }

  async function disconnect() {
    await invoke("nearby_disconnect");
    reset();
    settings.value = { ...settings.value, profile: null };
  }

  /** 沿用当前事件游标，重新检查连接并补齐离线期间的更新。 */
  async function reconnect(findAddress = false) {
    if (!settings.value.profile || status.value === "connecting") return;
    const current = ++generation;
    loadingHistory.value = false;
    status.value = "connecting";
    if (findAddress) await recoverAddress(current, true);
    if (current === generation) void poll(current);
  }

  async function loadOlder() {
    if (!hasMore.value || loadingHistory.value) return;
    const current = generation;
    loadingHistory.value = true;
    try {
      const page = await invoke<NearbyPage>("nearby_history", { before: beforeSequence });
      if (current !== generation) return;
      // 轮询可能已收到同一条消息的较新版本。
      const existing = new Set(messages.value.map((item) => item.id));
      merge(page.messages.filter((item) => !existing.has(item.id)));
      beforeSequence = page.messages[0]?.sequence ?? beforeSequence;
      hasMore.value = page.hasMore && beforeSequence != null && beforeSequence > clearThrough;
    } finally {
      if (current === generation) loadingHistory.value = false;
    }
  }

  async function refreshTransfers() {
    if (!isTauri() || !settings.value.profile) return;
    const current = generation;
    const refresh = ++transferRefresh;
    const result = await invoke<NearbyTransfer[]>("nearby_transfers");
    if (current === generation && refresh === transferRefresh) {
      transfers.value = result;
      scheduleTransferPoll();
    }
  }

  /** 全局维护下载队列，即使用户正在使用其他工具也能接收。 */
  async function updateTransfers() {
    if (receiving || !settings.value.profile) return;
    receiving = true;
    const current = generation;
    try {
      await refreshTransfers();
      if (current !== generation || !autoReceive.value || status.value !== "online") return;
      if (transfers.value.filter((item) => !item.upload && item.status === "running").length >= 3) return;
      const ownId = settings.value.profile?.deviceId;
      const now = Date.now();
      const message = messages.value.find((item) => item.kind === "file" && item.status === "complete" &&
        item.senderId !== ownId && !byTransferId.value.has(item.id) && (receiveRetryAt.get(item.id) ?? 0) <= now);
      if (!message) return;
      receiveRetryAt.set(message.id, now + 30000);
      await invoke("nearby_file_action", { id: message.id, action: "accept" });
      if (current === generation) receiveRetryAt.delete(message.id);
    } catch (error) {
      console.warn("近传接收任务更新失败", error);
    } finally {
      receiving = false;
      if (current === generation) scheduleTransferPoll();
    }
  }

  return {
    settings, messages, members, transfers, status, initializing, settingsError, connectionError, hasMore, loadingHistory,
    autoReceive, sound, notification, setPreference,
    onlineCount, byTransferId, start, stop, join, disconnect, reconnect, loadOlder, refreshTransfers,
  };
});
