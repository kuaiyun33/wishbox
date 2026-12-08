import { computed, onScopeDispose, ref, watch } from "vue";
import type { TableColumn } from "vueui";
import { Message } from "../shared/account-controls";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import { extractErrorMessage } from "./format";

/** 验证记录索引，后端原始字段 */
export type NightwatchTraceItem = {
  id: string;
  dir: string;
  result: { status?: string; passed?: boolean; error?: string | null } | null;
  trace: { startedAt?: string | null; accountId?: string | null; cdpPort?: number | null; trigger?: string | null; steps?: number } | null;
  shots: string[];
};

/** 验证时间线事件，后端原始字段 */
type TraceStep = { seq?: number; at?: string; event?: string; [key: string]: unknown };
type TraceDetail = { trace: { timeline: TraceStep[]; [key: string]: unknown }; result: unknown };
type StatusType = "success" | "error" | "warning" | "info" | "default";

/** 验证结果筛选 */
const statusOptions = [
  { value: "all", label: "全部结果" },
  { value: "passed", label: "已通过" },
  { value: "failed", label: "未通过" },
  { value: "pending", label: "记录未完成" },
];

/** 验证记录表格列 */
const columns: TableColumn[] = [
  { key: "time", title: "验证时间", width: 150 },
  { key: "account", title: "验证账号", width: 166 },
  { key: "status", title: "验证结果", width: 128 },
  { key: "evidence", title: "记录", width: 104 },
  { key: "actions", title: "操作", width: 76, fixed: "right", align: "right" },
];

function statusOf(item: Pick<NightwatchTraceItem, "result">): { type: StatusType; text: string } {
  if (item.result?.passed) return { type: "success", text: "已通过" };
  if (!item.result) return { type: "info", text: "记录未完成" };
  const status = item.result.status;
  if (status === "exhausted") return { type: "error", text: "重试用尽" };
  if (status === "timeout") return { type: "warning", text: "验证超时" };
  if (status === "error") return { type: "error", text: "验证异常" };
  if (status === "not_detected") return { type: "warning", text: "未检测到验证" };
  if (status === "config_error") return { type: "error", text: "配置错误" };
  return { type: "default", text: status || "未知结果" };
}

function fmtTime(at?: string | null, timeOnly = false): string {
  if (!at) return "—";
  const date = new Date(at);
  if (Number.isNaN(date.getTime())) return at;
  return timeOnly
    ? date.toLocaleTimeString("zh-CN", { hour12: false })
    : date.toLocaleString("zh-CN", { hour12: false });
}

function triggerLabel(trigger?: string | null): string {
  if (trigger === "rerun") return "重新验证";
  if (trigger === "request") return "请求触发";
  if (trigger === "manual") return "手动触发";
  if (trigger === "task_failure") return "任务拦截";
  if (trigger === "live_probe") return "在线巡检";
  if (trigger === "demo") return "演示验证";
  return trigger || "自动触发";
}

function shotLabel(file: string): string {
  if (/final\.png$/.test(file)) return "验证结束";
  const attempt = file.match(/attempt-(\d+)-before/);
  return attempt ? `第 ${attempt[1]} 次尝试 · 操作前` : file;
}

function stepTitle(step: TraceStep): string {
  const titles: Record<string, string> = {
    background_start: "开始验证", screenshot_saved: "保存验证画面",
    vision_result: "AI 识别", action_executed: "执行验证动作",
    background_result: "验证结束", final_screenshot_saved: "保存结束画面",
    final_screenshot_failed: "截图保存失败", account_restored: "账号恢复可用",
    background_error: "验证异常",
  };
  return titles[step.event || ""] || step.event || "验证事件";
}

function describeStep(step: TraceStep): string {
  const event = step.event;
  if (event === "background_start") return `触发方式：${triggerLabel(String(step.trigger || ""))}`;
  if (event === "screenshot_saved" || event === "final_screenshot_saved") return shotLabel(String(step.file || "截图未保存"));
  if (event === "vision_result") {
    const types: Record<string, string> = { click: "点选", slide: "滑块", grid: "宫格", text: "文字", unknown: "未识别" };
    const type = String(step.type || "unknown");
    const confidence = typeof step.confidence === "number" ? ` · 置信度 ${Math.round(step.confidence * 100)}%` : "";
    return `${types[type] || type}${confidence} · 选中 ${step.pointsCount ?? 0} 个目标${step.reason ? `\n${step.reason}` : ""}${step.error ? `\n${step.error}` : ""}`;
  }
  if (event === "action_executed") return `${step.native ? "原生事件" : "页面内事件"} · ${step.kind || "验证动作"} · ${step.pointsCount ?? 0} 个目标`;
  if (event === "background_result") return statusOf({ result: { passed: Boolean(step.passed), status: String(step.status || "") } }).text;
  if (step.error) return String(step.error);
  if (event === "account_restored") return "已恢复账号可用状态";
  return "完整事件数据可在「原始日志」中查看";
}

/**
 * 管理验证记录筛选、详情抽屉和截图预览
 *
 * @param baseUrl 网关地址
 * @returns 验证日志状态与操作
 */
export function useNightwatchLog(baseUrl: () => string) {
  const store = useDoubaoMediaStore();
  const gatewayBaseUrl = computed(() => (baseUrl() || "http://127.0.0.1:23078").replace(/\/+$/, ""));
  const loading = ref(false);
  const errorText = ref("");
  const items = ref<NightwatchTraceItem[]>([]);
  const keyword = ref("");
  const statusFilter = ref("all");
  /** 当前详情记录；更换网关或刷新列表时清除 */
  const selectedId = ref("");
  const detailOpen = ref(false);
  const detailPane = ref("timeline");
  const detail = ref<TraceDetail | null>(null);
  const detailLoading = ref(false);
  const detailError = ref("");
  const shotUrl = ref("");
  const shotFile = ref("");
  const shotLoading = ref(false);
  const shotError = ref("");
  /** 独立取消各类请求，避免旧响应覆盖当前记录 */
  let listRequest: AbortController | undefined;
  let detailRequest: AbortController | undefined;
  let shotRequest: AbortController | undefined;

  const selectedItem = computed(() => items.value.find((item) => item.id === selectedId.value));
  const accountNames = computed(() => new Map((store.state?.accountPool?.accounts ?? []).map((account) => [account.id, account.label])));
  const accountLabel = (item: NightwatchTraceItem) => accountNames.value.get(item.trace?.accountId || "") || item.trace?.accountId || "未知账号";
  const passedCount = computed(() => items.value.filter((item) => item.result?.passed).length);
  const failedCount = computed(() => items.value.filter((item) => item.result && !item.result.passed).length);
  const shotCount = computed(() => items.value.reduce((total, item) => total + item.shots.length, 0));
  const filteredItems = computed(() => {
    const query = keyword.value.trim().toLowerCase();
    return items.value.filter((item) => {
      if (statusFilter.value === "passed" && !item.result?.passed) return false;
      if (statusFilter.value === "failed" && (!item.result || item.result.passed)) return false;
      if (statusFilter.value === "pending" && item.result) return false;
      return !query || [item.id, accountLabel(item), item.trace?.accountId, item.trace?.cdpPort, triggerLabel(item.trace?.trigger), statusOf(item).text, item.result?.error].join(" ").toLowerCase().includes(query);
    });
  });
  const detailTabs = computed(() => [
    { value: "timeline", label: "执行时间线", count: detail.value?.trace.timeline?.length ?? 0 },
    { value: "screenshots", label: "验证截图", count: selectedItem.value?.shots.length ?? 0 },
    { value: "raw", label: "原始日志" },
  ]);
  const duration = computed(() => {
    const timeline = detail.value?.trace.timeline;
    if (!timeline?.length) return "—";
    const first = Date.parse(timeline[0]?.at || "");
    const last = Date.parse(timeline[timeline.length - 1]?.at || "");
    return Number.isFinite(first) && Number.isFinite(last) ? `${Math.max(0, (last - first) / 1000).toFixed(1)} 秒` : "—";
  });
  const rawLog = computed(() => detail.value ? JSON.stringify(detail.value, null, 2) : "");

  function resetDetail(): void {
    detailRequest?.abort();
    shotRequest?.abort();
    selectedId.value = "";
    detail.value = null;
    detailLoading.value = false;
    detailError.value = "";
    shotUrl.value = "";
    shotFile.value = "";
    shotLoading.value = false;
    shotError.value = "";
  }

  async function load(): Promise<void> {
    listRequest?.abort();
    const request = new AbortController();
    listRequest = request;
    detailOpen.value = false;
    resetDetail();
    loading.value = true;
    errorText.value = "";
    items.value = [];
    try {
      const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/traces?limit=50`, { signal: request.signal });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = (await res.json()) as { ok: boolean; items?: NightwatchTraceItem[]; error?: string };
      if (!json?.ok) throw new Error(json?.error || "读取失败");
      if (!request.signal.aborted) items.value = json.items || [];
    } catch (error) {
      if (!request.signal.aborted) errorText.value = `读取失败：${extractErrorMessage(error)}。请确认豆包媒体网关正在运行后重试。`;
    } finally {
      if (!request.signal.aborted) loading.value = false;
    }
  }

  async function openDetail(id: string): Promise<void> {
    resetDetail();
    selectedId.value = id;
    detailOpen.value = true;
    detailPane.value = "timeline";
    detailLoading.value = true;
    const request = new AbortController();
    detailRequest = request;
    try {
      const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/trace?id=${encodeURIComponent(id)}`, { signal: request.signal });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = (await res.json()) as { ok: boolean; trace?: TraceDetail["trace"]; result?: unknown; error?: string };
      if (!json?.ok || !json.trace) throw new Error(json?.error || "验证详情不存在");
      if (!request.signal.aborted) detail.value = { trace: json.trace, result: json.result };
    } catch (error) {
      if (!request.signal.aborted) detailError.value = extractErrorMessage(error);
    } finally {
      if (!request.signal.aborted) detailLoading.value = false;
    }
  }

  async function openShot(file: string): Promise<void> {
    if (!selectedId.value) return;
    shotRequest?.abort();
    const request = new AbortController();
    shotRequest = request;
    shotFile.value = file;
    shotUrl.value = "";
    shotLoading.value = true;
    shotError.value = "";
    try {
      const res = await fetch(`${gatewayBaseUrl.value}/v1/nightwatch/trace-shot?id=${encodeURIComponent(selectedId.value)}&file=${encodeURIComponent(file)}`, { signal: request.signal });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = (await res.json()) as { ok: boolean; dataUrl?: string; error?: string };
      if (!json?.ok || !json.dataUrl) throw new Error(json?.error || "截图不存在");
      if (!request.signal.aborted) shotUrl.value = json.dataUrl;
    } catch (error) {
      if (!request.signal.aborted) shotError.value = extractErrorMessage(error);
    } finally {
      if (!request.signal.aborted) shotLoading.value = false;
    }
  }

  async function copyRawLog(): Promise<void> {
    if (!rawLog.value) return;
    try {
      await navigator.clipboard.writeText(rawLog.value);
      Message.success("完整验证日志已复制");
    } catch {
      Message.error("复制失败，请重试");
    }
  }

  watch(detailOpen, (open) => { if (!open) resetDetail(); });
  watch(detailPane, (pane) => {
    const firstShot = selectedItem.value?.shots[0];
    if (pane === "screenshots" && firstShot && !shotFile.value) void openShot(firstShot);
  });
  watch(gatewayBaseUrl, () => { void load(); }, { immediate: true });
  onScopeDispose(() => {
    listRequest?.abort();
    detailRequest?.abort();
    shotRequest?.abort();
  });

  return {
    loading, errorText, items, keyword, statusFilter, statusOptions, columns, filteredItems,
    passedCount, failedCount, shotCount, selectedItem, selectedId, detailOpen, detailPane, detailTabs,
    detail, detailLoading, detailError, duration, rawLog, shotUrl, shotFile, shotLoading, shotError,
    load, openDetail, openShot, copyRawLog, fmtTime, statusOf, accountLabel, triggerLabel, shotLabel, stepTitle, describeStep,
  };
}
