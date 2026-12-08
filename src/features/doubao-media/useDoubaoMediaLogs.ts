import { computed, onMounted, ref } from "vue";
import { Message } from "../shared/account-controls";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { DoubaoLogEntry } from "../../types/doubaoMedia";
import { extractErrorMessage } from "./format";

/**
 * 管理运行日志分类、筛选与操作
 *
 * @returns 日志面板状态与操作
 */
export function useDoubaoMediaLogs() {
  const store = useDoubaoMediaStore();
  /** 当前日志分类；验证记录独立加载 */
  const scope = ref<"activity" | "requests" | "boot" | "verification">("activity");
  const logTabs = computed(() => [
    { value: "activity", label: "活动日志", count: store.logs.activity.length },
    { value: "requests", label: "网关请求", count: store.logs.requests.length },
    { value: "boot", label: "启动日志", count: store.logs.boot.length },
    { value: "verification", label: "人机验证" },
  ]);

  function setScope(value: string): void {
    if (value === "activity" || value === "requests" || value === "boot" || value === "verification") scope.value = value;
  }

  const gatewayBaseUrl = computed(() => store.state?.gateway.baseUrl?.trim() || `http://127.0.0.1:${store.state?.config.gatewayPort || 23078}`);
  const levelFilter = ref("all");
  const keyword = ref("");
  const loading = ref(false);
  const detailOpen = ref(false);
  const activeEntry = ref<DoubaoLogEntry | null>(null);

  const levelOptions = [
    { value: "all", label: "全部级别" },
    { value: "success", label: "成功" },
    { value: "info", label: "信息" },
    { value: "warn", label: "警告" },
    { value: "error", label: "错误" },
  ];

  const filteredEntries = computed(() => {
    const source = scope.value === "activity" ? store.logs.activity : store.logs.requests;
    const kw = keyword.value.trim().toLowerCase();
    return source.filter((item) => {
      if (levelFilter.value !== "all" && item.level !== levelFilter.value) return false;
      if (!kw) return true;
      return (
        item.message.toLowerCase().includes(kw) ||
        item.source.toLowerCase().includes(kw) ||
        JSON.stringify(item.detail ?? "").toLowerCase().includes(kw)
      );
    });
  });

  const filteredBootLines = computed(() => {
    const kw = keyword.value.trim().toLowerCase();
    if (!kw) return store.logs.boot;
    return store.logs.boot.filter((line) => line.toLowerCase().includes(kw));
  });

  function tagColor(level: string): "green" | "blue" | "orange" | "red" | "neutral" {
    if (level === "success") return "green";
    if (level === "warn") return "orange";
    if (level === "error") return "red";
    if (level === "info") return "blue";
    return "neutral";
  }

  async function refresh(): Promise<void> {
    loading.value = true;
    try {
      await store.loadLogs(150);
    } catch (cause) {
      Message.error(extractErrorMessage(cause));
    } finally {
      loading.value = false;
    }
  }

  async function copyAll(): Promise<void> {
    const text =
      scope.value === "boot"
        ? filteredBootLines.value.join("\n")
        : filteredEntries.value.map((e) => `[${e.ts}] [${e.level.toUpperCase()}] ${e.message}`).join("\n");
    if (!text) {
      Message.warning("当前没有可复制的日志");
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      Message.success("当前日志已复制到剪贴板");
    } catch {
      Message.error("复制失败");
    }
  }

  async function clearCurrent(): Promise<void> {
    if (scope.value === "verification") return;
    try {
      await store.clearLogs(scope.value);
      Message.success("已清空当前分类日志");
    } catch (cause) {
      Message.error(extractErrorMessage(cause));
    }
  }

  function openDetail(item: DoubaoLogEntry): void {
    if (!item.detail) return;
    activeEntry.value = item;
    detailOpen.value = true;
  }

  onMounted(() => {
    void refresh();
  });

  return {
    store, scope, logTabs, setScope, gatewayBaseUrl, levelFilter, keyword, loading, detailOpen, activeEntry,
    levelOptions, filteredEntries, filteredBootLines, tagColor, refresh, copyAll, clearCurrent, openDetail,
  };
}
