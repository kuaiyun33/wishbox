<script setup lang="ts">
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputNumber as InputNumber,
  VuiInputPassword as InputPassword,
  VuiModalBody as ModalBody,
  VuiModalDialog as ModalDialog,
  VuiModalFooter as ModalFooter,
  VuiModalHeader as ModalHeader,
  VuiSelect as Select,
  VuiStatus as Status,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTextarea as Textarea,
  VuiTooltip as Tooltip,
  VuiTypographyParagraph as TypographyParagraph,
  type TypographyEllipsis,
} from "vueui";
import { Doption, Dropdown, Message, Table, TableColumn } from "../shared/account-controls";
import { Clock, FolderInput, Info, KeyRound, Plus, RefreshCw } from "@lucide/vue";
import { computed, reactive, ref, watch } from "vue";
import { confirmAction } from "../../components/app-dialog-state";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { ArkKeyEntry, ArkKeyStrategy, ArkResourcePackageItem } from "../../types/doubaoMedia";
import {
  AUTO_REFRESH_INTERVAL_OPTIONS,
  arkKeyBadge,
  extractErrorMessage,
  formatQuotaNumber,
  formatRefreshInterval,
  formatShortTime,
  parseBatchArkKeys,
  summarizeArkModelQuota,
} from "./format";

const store = useDoubaoMediaStore();
const busy = ref(false);
const queryingId = ref<string | null>(null);
/** 密钥异常提示默认折叠为 2 行，超出时通过 VueUI 排版组件提供展开/收起。 */
const ERROR_ELLIPSIS: TypographyEllipsis = { rows: 2, expandable: true };

const addModalOpen = ref(false);
const addDraft = reactive({ label: "备用密钥", rawKeys: "" });

const renameModalOpen = ref(false);
const renameDraft = reactive({ id: "", label: "" });

const quotaModalOpen = ref(false);
const quotaTarget = ref<ArkKeyEntry | null>(null);
const quotaDraft = reactive({
  id: "",
  label: "",
  hasBillingCreds: false,
  maskedAccessKey: "",
  volcAccessKey: "",
  volcSecretKey: "",
  volcRegion: "cn-beijing",
  clearBillingCreds: false,
  audioTotal: undefined as number | undefined,
  audioUnit: "sec",
  ttsTotal: undefined as number | undefined,
  ttsUnit: "char",
  imageTotal: undefined as number | undefined,
  imageUnit: "count",
  resetLocalUsage: false,
});

const audioUnitOptions = [
  { value: "sec", label: "秒 (sec)" },
  { value: "min", label: "分钟 (min)" },
  { value: "count", label: "次 (count)" },
  { value: "token", label: "Token" },
];

const ttsUnitOptions = [
  { value: "char", label: "字 (char)" },
  { value: "wchar", label: "万字 (wchar)" },
  { value: "count", label: "次 (count)" },
  { value: "token", label: "Token" },
];

const imageUnitOptions = [
  { value: "count", label: "张 (count)" },
  { value: "token", label: "Token" },
];

const credSaving = ref(false);
const credDraft = reactive({
  arkBaseUrl: "",
  arkAudioModel: "",
  arkImageModel: "",
  arkImageEnabled: false,
  voiceApiKey: "",
  openspeechAppId: "",
  openspeechAccessKey: "",
});

const pool = computed(() => store.state?.arkPool ?? null);
const voiceCred = computed(() => store.state?.voiceCredentials ?? null);
const currentRefreshSec = computed(() => pool.value?.autoRefreshIntervalSec ?? 600);
const currentPackages = computed<ArkResourcePackageItem[]>(
  () => quotaTarget.value?.quotaSnapshot?.packageSummary ?? [],
);

function compactModelColumnTitle(prefix: string, rawModelId: string | undefined, fallback: string): string {
  const s = String(rawModelId || "")
    .trim()
    .replace(/^doubao-/i, "")
    .replace(/-\d{6,8}$/, "");
  if (!s) return `${prefix} ${fallback}`;
  const formatted = s
    .replace(/^seed-audio-(\d+)-(\d+)/i, "Seed-Audio-$1.$2")
    .replace(/^seedream-(\d+)-(\d+)/i, "Seedream-$1.$2");
  return `${prefix} ${formatted}`;
}

const audioColTitle = computed(() =>
  compactModelColumnTitle("音频", store.state?.config?.arkAudioModel, "Seed-Audio-1.5"),
);
const imageColTitle = computed(() =>
  compactModelColumnTitle("生图", store.state?.config?.arkImageModel, "Seedream-5.5"),
);

function formatPkgAmount(val: number | null | undefined, unit: string): string {
  if (val === null || val === undefined || !Number.isFinite(val)) return "—";
  const u = String(unit || "count").toLowerCase();
  if (u === "min") return `${val.toFixed(2)} 分钟`;
  if (u === "char") return `${formatQuotaNumber(val, "char")} 字`;
  if (u === "wchar") return `${Number(val.toFixed(1))} 万字`;
  if (u === "count") return `${formatQuotaNumber(val, "count")} 张`;
  return formatQuotaNumber(val, unit);
}

/** 构造 TTS 列紧凑分版本副标题（如 `3.0: 2万 · 2.0: 2万`）与悬浮明细。 */
function ttsMeta(entry: ArkKeyEntry): { subline: string; tooltip: string } {
  const base = summarizeArkModelQuota(entry.modelQuotas?.tts, "tts");
  const pkgs = (entry.quotaSnapshot?.packageSummary ?? []).filter(
    (p) => p.matchedModel === "tts" && p.total !== null && p.total > 0,
  );
  if (!pkgs.length) {
    const exp = entry.modelQuotas?.tts?.expireTime ? ` · ${String(entry.modelQuotas.tts.expireTime).slice(0, 10)} 到期` : "";
    return { subline: `字数包${exp}`, tooltip: base.tooltip };
  }
  const byVer = new Map<string, number>();
  for (const p of pkgs) {
    const label = /3\.0|seedtts3/i.test(`${p.spec} ${p.id}`)
      ? "3.0"
      : /2\.0|seedtts\.default|seedtts2/i.test(`${p.spec} ${p.id}`)
        ? "2.0"
        : /1\.0|10029/i.test(`${p.spec} ${p.id}`)
          ? "1.0"
          : "包";
    byVer.set(label, (byVer.get(label) ?? 0) + Number(p.remaining ?? 0));
  }
  const order = ["3.0", "2.0", "1.0", "包"];
  const parts = order
    .filter((k) => byVer.has(k))
    .map((k) => `${k === "包" ? "剩" : `${k}: `}${formatQuotaNumber(byVer.get(k) ?? 0, "char")}`);
  const detailLines = pkgs.map(
    (p) => `· ${p.spec}：${Math.round(Number(p.remaining ?? 0)).toLocaleString("en-US")} / ${Math.round(Number(p.total ?? 0)).toLocaleString("en-US")} ${p.unit === "char" ? "字" : p.unit}${p.expireTime ? `（${p.expireTime.slice(0, 10)} 到期）` : ""}`,
  );
  return {
    subline: parts.join(" · "),
    tooltip: `${base.tooltip}\n${detailLines.join("\n")}`,
  };
}

const circuitRuleTooltip =
  "智能调度与自动恢复：按音频 (Seed-Audio-1.5) 与生图 (Seedream-5.5) 模型独立追踪额度。无额度/欠费/402 自动临时暂停（autoPaused）并秒切下一把可用 Key；定时自动刷新检测到余额或资源包恢复、或冷却到期后自动重新启用。注意：手动关闭右侧「启用」开关的密钥绝不会被自动启用。";

const poolDotTone = computed<"success" | "warning" | "error" | "muted">(() => {
  const s = pool.value?.summary;
  if (!s || s.total === 0) return "muted";
  if (s.healthy === s.enabled && s.healthy > 0) return "success";
  if (s.healthy > 0) return "warning";
  return "error";
});

function keyStatusMeta(entry: ArkKeyEntry): {
  type: "success" | "warning" | "error" | "default";
  text: string;
  tooltip: string;
} {
  if (!entry.enabled) {
    return {
      type: "default",
      text: "手动停用",
      tooltip: "已手动关闭，定时自动刷新不会自动启用此密钥",
    };
  }
  if (entry.autoPaused) {
    const raw = arkKeyBadge(entry).text;
    return {
      type: "error",
      text: "自动暂停",
      tooltip: entry.autoPauseReason || `${raw}（定时刷新检测到有额度后将自动恢复）`,
    };
  }
  const badge = arkKeyBadge(entry);
  const type =
    badge.color === "green"
      ? "success"
      : badge.color === "orange"
        ? "warning"
        : badge.color === "red"
          ? "error"
          : "default";
  const shortText =
    badge.text === "正常可用"
      ? "可用"
      : badge.text
          .replace(/^(限流|异常)冷却 · /, "冷却 ")
          .replace(/^额度耗尽 · /, "无额 ")
          .replace(/^未开通模型 · /, "未开通 ");
  return {
    type,
    text: shortText,
    tooltip: entry.lastError || badge.text,
  };
}

function balanceInfo(entry: ArkKeyEntry): { show: boolean; text: string; isErr: boolean; tip: string } {
  const snap = entry.quotaSnapshot;
  if (!snap || snap.source !== "openapi") {
    return { show: false, text: "", isErr: false, tip: "" };
  }
  const arrears = Number(snap.arrearsBalance ?? 0);
  const avail = snap.availableBalance;
  const cur = snap.currency === "CNY" || !snap.currency ? "¥" : `${snap.currency} `;
  if (arrears > 0) {
    return {
      show: true,
      text: `欠费 ${cur}${arrears.toFixed(2)}`,
      isErr: true,
      tip: `账户欠费 ${cur}${arrears.toFixed(2)}，现金 ${avail !== null ? `${cur}${avail.toFixed(2)}` : "—"}`,
    };
  }
  if (avail !== null && Number.isFinite(avail)) {
    const isErr = avail + Number(snap.creditLimit ?? 0) <= 0;
    const pkgCnt = snap.packageSummary?.length ?? 0;
    return {
      show: true,
      text: `${cur}${avail.toFixed(2)}`,
      isErr,
      tip: `按量兜底余额参考：可用 ${cur}${avail.toFixed(2)} · 现金 ${cur}${Number(snap.cashBalance ?? avail).toFixed(2)} · 信用额度 ${cur}${Number(snap.creditLimit ?? 0).toFixed(2)} · 免费/资源包记录 ${pkgCnt} 条${snap.lastCheckedAt ? `\n最近查询：${formatShortTime(snap.lastCheckedAt)}` : ""}${snap.error ? `\n部分接口提示：${snap.error}` : ""}`,
    };
  }
  const pkgCnt = snap.packageSummary?.length ?? 0;
  if (pkgCnt > 0) {
    return {
      show: true,
      text: "未授余额",
      isErr: false,
      tip: `已拉取 ${pkgCnt} 条方舟模型免费额度/资源包（当前 AK 未授予账单余额只读权限，不影响查模型免费额度）${snap.lastCheckedAt ? `\n最近查询：${formatShortTime(snap.lastCheckedAt)}` : ""}`,
    };
  }
  return { show: false, text: "", isErr: false, tip: "" };
}

watch(
  () => store.state?.config,
  (cfg) => {
    if (!cfg) return;
    credDraft.arkBaseUrl = cfg.arkBaseUrl;
    credDraft.arkAudioModel = cfg.arkAudioModel;
    credDraft.arkImageModel = cfg.arkImageModel;
    credDraft.arkImageEnabled = cfg.arkImageEnabled;
  },
  { immediate: true },
);

const strategies: ReadonlyArray<{ value: ArkKeyStrategy; shortLabel: string; label: string }> = [
  { value: "random", shortLabel: "随机", label: "随机调度" },
  { value: "round-robin", shortLabel: "轮询", label: "顺序轮询" },
  { value: "least-used", shortLabel: "最少", label: "最少调用（兼顾剩余额度）" },
];

async function handleStrategy(next: ArkKeyStrategy): Promise<void> {
  if (busy.value || pool.value?.strategy === next) return;
  busy.value = true;
  try {
    await store.setArkStrategy(next);
    Message.success(`调度策略已切换为「${strategies.find((s) => s.value === next)?.label ?? next}」（热生效）`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleAutoRefreshSelect(raw: string): Promise<void> {
  const sec = Number(raw);
  if (busy.value || !Number.isFinite(sec) || sec === currentRefreshSec.value) return;
  busy.value = true;
  try {
    await store.setArkAutoRefresh(sec);
    Message.success(
      sec === 0
        ? "已关闭方舟密钥池自动刷新（仅手动查询）"
        : `已设为每 ${formatRefreshInterval(sec)} 自动刷新已启用密钥额度（不会自动启用手动关闭项）`,
    );
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleAddKeys(): Promise<void> {
  const items = parseBatchArkKeys(addDraft.rawKeys, addDraft.label);
  if (!items.length) {
    Message.warning("请至少粘贴 1 把火山方舟 API Key");
    return;
  }
  busy.value = true;
  try {
    const res = await store.addArkKeys(items);
    const added = Array.isArray(res.added) ? res.added.length : Number(res.addedCount ?? items.length);
    const skipped = Array.isArray(res.skipped) ? res.skipped.length : Number(res.skippedCount ?? 0);
    addDraft.rawKeys = "";
    addModalOpen.value = false;
    Message.success(`已新增 ${added} 把密钥（跳过重复 ${skipped} 把），实时热生效`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleImportLegacy(): Promise<void> {
  try {
    const selected = await openFileDialog({
      title: "选择旧版 DoubaoMediaGateway 目录或 .tmp 目录",
      directory: true,
      multiple: false,
    });
    if (!selected || typeof selected !== "string") return;
    busy.value = true;
    const res = await store.importLegacy(selected);
    Message.success(
      `导入完成：新增 ${res.importedKeys} 把密钥（跳过重复 ${res.skippedKeys} 把），同步 ${res.importedEnvFields.length} 项配置`,
    );
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleQueryQuota(id?: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  queryingId.value = id ?? "__all__";
  try {
    const res = await store.queryArkKeysQuota(id);
    const list = Array.isArray(res.results) ? (res.results as Array<Record<string, unknown>>) : [];
    const recovered = Number(res.recoveredCount ?? 0);
    const paused = Number(res.autoPausedCount ?? 0);
    if (id && list[0]) {
      const one = list[0];
      if (!one.ok) {
        Message.warning(`查询异常：${String(one.error ?? "测活失败")}`);
      } else if (one.billingError) {
        Message.warning(`模型已探测（延迟 ${one.latencyMs ?? 0}ms），但 OpenAPI 查额失败：${String(one.billingError)}`);
      } else if (one.billingSource === "openapi") {
        const aq = one.audioQuota as { status?: string; remaining?: number | null; total?: number | null; unit?: string } | undefined;
        const tq = one.ttsQuota as { status?: string; remaining?: number | null; total?: number | null; unit?: string } | undefined;
        const iq = one.imageQuota as { status?: string; remaining?: number | null; total?: number | null; unit?: string } | undefined;
        const parts: string[] = [];
        if (aq?.total && aq.remaining !== null && aq.remaining !== undefined) {
          parts.push(`音频剩 ${formatPkgAmount(aq.remaining, aq.unit || "min")}/${formatPkgAmount(aq.total, aq.unit || "min")}`);
        } else if (aq?.status === "unavailable") {
          parts.push("音频未开通");
        }
        if (tq?.total && tq.remaining !== null && tq.remaining !== undefined) {
          parts.push(`TTS剩 ${formatPkgAmount(tq.remaining, tq.unit || "char")}/${formatPkgAmount(tq.total, tq.unit || "char")}`);
        } else if (tq?.status === "available") {
          parts.push("TTS已开通");
        } else if (tq?.status === "unavailable") {
          parts.push("TTS未开通");
        }
        if (iq?.total && iq.remaining !== null && iq.remaining !== undefined) {
          parts.push(`生图剩 ${formatPkgAmount(iq.remaining, iq.unit || "count")}/${formatPkgAmount(iq.total, iq.unit || "count")}`);
        } else if (iq?.status === "unavailable") {
          parts.push("生图未开通");
        }
        if (!parts.length) parts.push(`已同步 ${one.packageCount ?? 0} 条额度记录`);
        Message.success(
          `模型额度已刷新 · ${parts.join(" · ")}${one.recovered ? "（已自动恢复可用）" : ""}`,
        );
      } else {
        Message.success(
          `模型目录已探测 · 延迟 ${one.latencyMs ?? 0}ms（点击「查免费额度」绑定对应账号只读 AK/SK 可拉取精确免费额度）`,
        );
      }
    } else {
      const okCnt = list.filter((x) => Boolean(x.ok)).length;
      const extra: string[] = [];
      if (recovered > 0) extra.push(`自动恢复 ${recovered} 把`);
      if (paused > 0) extra.push(`无额暂停 ${paused} 把`);
      Message.success(
        `额度刷新完成：${okCnt}/${list.length} 把正常${extra.length ? `（${extra.join("，")}）` : ""}`,
      );
    }
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
    queryingId.value = null;
  }
}

async function handleReset(id?: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await store.resetArkKeys(id);
    Message.success(id ? "已重置该密钥冷却与自动暂停状态（手动停用开关不变）" : "已重置全部密钥冷却状态");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleToggleKey(row: ArkKeyEntry, next: boolean): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await store.updateArkKey(row.id, { enabled: next });
    Message.success(
      `[${row.label}] ${next ? "已手动启用参与智能调度" : "已手动停用（定时刷新不会自动启用）"}`,
    );
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function openRename(row: ArkKeyEntry): void {
  renameDraft.id = row.id;
  renameDraft.label = row.label;
  renameModalOpen.value = true;
}

async function handleRenameSave(): Promise<void> {
  if (!renameDraft.label.trim()) {
    Message.warning("请输入备注名称");
    return;
  }
  busy.value = true;
  try {
    await store.updateArkKey(renameDraft.id, { label: renameDraft.label.trim() });
    renameModalOpen.value = false;
    Message.success("备注名称已更新");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function openQuotaModal(row: ArkKeyEntry): void {
  quotaTarget.value = row;
  quotaDraft.id = row.id;
  quotaDraft.label = row.label;
  quotaDraft.hasBillingCreds = Boolean(row.hasBillingCreds);
  quotaDraft.maskedAccessKey = row.maskedAccessKey || "";
  quotaDraft.volcAccessKey = "";
  quotaDraft.volcSecretKey = "";
  quotaDraft.volcRegion = row.volcRegion || "cn-beijing";
  quotaDraft.clearBillingCreds = false;
  quotaDraft.audioTotal = row.manualLimits?.audio?.total ?? undefined;
  quotaDraft.audioUnit = row.manualLimits?.audio?.unit || "sec";
  quotaDraft.ttsTotal = row.manualLimits?.tts?.total ?? undefined;
  quotaDraft.ttsUnit = row.manualLimits?.tts?.unit || "char";
  quotaDraft.imageTotal = row.manualLimits?.image?.total ?? undefined;
  quotaDraft.imageUnit = row.manualLimits?.image?.unit || "count";
  quotaDraft.resetLocalUsage = false;
  quotaModalOpen.value = true;
}

async function handleQuotaSave(queryAfter = false): Promise<void> {
  if (!quotaDraft.id) return;
  if (
    !quotaDraft.clearBillingCreds &&
    ((quotaDraft.volcAccessKey.trim() && !quotaDraft.volcSecretKey.trim() && !quotaDraft.hasBillingCreds) ||
      (!quotaDraft.volcAccessKey.trim() && quotaDraft.volcSecretKey.trim() && !quotaDraft.hasBillingCreds))
  ) {
    Message.warning("首次绑定火山只读凭据时，请同时填写 AccessKey ID 与 SecretAccessKey");
    return;
  }
  busy.value = true;
  try {
    const manualLimits: Record<string, { total: number; unit: string } | null> = {
      audio:
        quotaDraft.audioTotal !== undefined && Number(quotaDraft.audioTotal) > 0
          ? { total: Number(quotaDraft.audioTotal), unit: quotaDraft.audioUnit }
          : null,
      tts:
        quotaDraft.ttsTotal !== undefined && Number(quotaDraft.ttsTotal) > 0
          ? { total: Number(quotaDraft.ttsTotal), unit: quotaDraft.ttsUnit }
          : null,
      image:
        quotaDraft.imageTotal !== undefined && Number(quotaDraft.imageTotal) > 0
          ? { total: Number(quotaDraft.imageTotal), unit: quotaDraft.imageUnit }
          : null,
    };
    await store.updateArkKey(quotaDraft.id, {
      ...(quotaDraft.clearBillingCreds
        ? { clearBillingCreds: true }
        : {
            ...(quotaDraft.volcAccessKey.trim() ? { volcAccessKey: quotaDraft.volcAccessKey.trim() } : {}),
            ...(quotaDraft.volcSecretKey.trim() ? { volcSecretKey: quotaDraft.volcSecretKey.trim() } : {}),
          }),
      volcRegion: quotaDraft.volcRegion.trim() || "cn-beijing",
      manualLimits,
      resetLocalUsage: quotaDraft.resetLocalUsage,
    });
    const targetId = quotaDraft.id;
    quotaModalOpen.value = false;
    if (queryAfter) {
      busy.value = false;
      await handleQueryQuota(targetId);
      return;
    }
    Message.success("额度与凭据配置已保存（权限 0600，实时热生效）");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleDelete(row: ArkKeyEntry): Promise<void> {
  const ok = await confirmAction({
    title: "移除火山方舟密钥",
    content: `确定从密钥池中删除「${row.label}」（${row.maskedKey}）吗？`,
    okText: "删除密钥",
    danger: true,
  });
  if (!ok) return;
  busy.value = true;
  try {
    await store.deleteArkKey(row.id);
    Message.success(`已移除密钥「${row.label}」`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function handleToolbarMore(action: string): void {
  if (action === "import") void handleImportLegacy();
  else if (action === "reset") void handleReset();
}

function handleRowAction(row: ArkKeyEntry, action: string): void {
  if (action === "quota") void handleQueryQuota(row.id);
  else if (action === "quota-config") openQuotaModal(row);
  else if (action === "reset") void handleReset(row.id);
  else if (action === "rename") openRename(row);
  else if (action === "delete") void handleDelete(row);
}

async function handleSaveCredentials(): Promise<void> {
  credSaving.value = true;
  try {
    await store.updateCredentials({
      arkBaseUrl: credDraft.arkBaseUrl,
      arkAudioModel: credDraft.arkAudioModel,
      arkImageModel: credDraft.arkImageModel,
      arkImageEnabled: credDraft.arkImageEnabled,
      ...(credDraft.voiceApiKey.trim() ? { voiceApiKey: credDraft.voiceApiKey.trim() } : {}),
      ...(credDraft.openspeechAppId.trim() ? { openspeechAppId: credDraft.openspeechAppId.trim() } : {}),
      ...(credDraft.openspeechAccessKey.trim()
        ? { openspeechAccessKey: credDraft.openspeechAccessKey.trim() }
        : {}),
    });
    credDraft.voiceApiKey = "";
    credDraft.openspeechAppId = "";
    credDraft.openspeechAccessKey = "";
    Message.success("模型与语音控制台凭据已保存（权限 0600，实时热生效）");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    credSaving.value = false;
  }
}

async function handleClearVoiceCreds(): Promise<void> {
  const ok = await confirmAction({
    title: "清除语音控制台凭据",
    content: "清除后语音合成将自动回退至火山方舟 Seed-Audio-1.5 speaker:// 通道，是否继续？",
    okText: "清除凭据",
    danger: true,
  });
  if (!ok) return;
  credSaving.value = true;
  try {
    await store.updateCredentials({
      voiceApiKey: "",
      openspeechAppId: "",
      openspeechAccessKey: "",
    });
    Message.success("已清除豆包语音控制台凭据");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    credSaving.value = false;
  }
}
</script>

<template>
  <div class="dm-stack">
    <!-- 密钥池主面板：策略 + 自动刷新间隔 + 查额度 + 模型额度表格 -->
    <section class="dm-panel">
      <div class="dm-toolbar dm-toolbar--nowrap">
        <div class="dm-seg" role="radiogroup" aria-label="调度策略">
          <Tooltip v-for="s in strategies" :key="s.value" :content="`${s.label} · 实时热生效`">
            <button
              type="button"
              class="dm-seg__btn"
              :class="{ 'is-active': (pool?.strategy ?? 'random') === s.value }"
              :disabled="busy"
              @click="handleStrategy(s.value)"
            >
              {{ s.shortLabel }}
            </button>
          </Tooltip>
        </div>

        <div class="dm-toolbar__group dm-toolbar__group--tight">
          <Dropdown @select="handleAutoRefreshSelect">
            <Tooltip content="定时自动刷新已启用密钥的额度，有额度自动恢复（绝不自动启用手动关闭的密钥）">
              <Button size="small" variant="soft" tone="neutral" :disabled="busy">
                <template #icon-before><Clock :size="12" /></template>
                {{ currentRefreshSec > 0 ? `自动 ${formatRefreshInterval(currentRefreshSec)}` : "自动关" }}
              </Button>
            </Tooltip>
            <template #content>
              <Doption
                v-for="opt in AUTO_REFRESH_INTERVAL_OPTIONS"
                :key="opt.value"
                :value="String(opt.value)"
                :label="`${opt.label}${currentRefreshSec === opt.value ? ' ✓' : ''}`"
              />
            </template>
          </Dropdown>

          <Tooltip content="立即查询全部已启用密钥的余额、音频/生图模型额度与可用性">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              :loading="queryingId === '__all__'"
              :disabled="busy || !pool?.keys.length"
              @click="handleQueryQuota()"
            >
              <template #icon-before><RefreshCw :size="12" /></template>
              查额度
            </Button>
          </Tooltip>

          <Dropdown @select="handleToolbarMore">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              icon="v-ellipsis"
              :disabled="busy"
              aria-label="更多密钥池操作"
            />
            <template #content>
              <Doption value="import" label="从旧目录导入密钥" icon="v-sliders-horizontal" />
              <Doption value="reset" label="重置全部冷却状态" icon="v-rotate-ccw" />
            </template>
          </Dropdown>

          <Button
            size="small"
            type="primary"
            :disabled="busy"
            data-testid="dm-add-ark-key"
            @click="addModalOpen = true"
          >
            <template #icon-before><Plus :size="12" /></template>
            添加密钥
          </Button>
        </div>
      </div>

      <div v-if="pool?.keys.length" class="dm-table-wrap">
        <Table :data="pool.keys" :pagination="false" table-layout="fixed">
          <TableColumn title="备注 / 密钥" data-index="label" :width="176">
            <template #cell="{ record }">
              <div class="dm-key-cell">
                <div style="display: flex; align-items: center; gap: 5px; min-width: 0;">
                  <strong class="dm-ellipsis">{{ (record as ArkKeyEntry).label || "未命名密钥" }}</strong>
                  <Tooltip
                    v-if="(record as ArkKeyEntry).hasBillingCreds"
                    :content="`已绑定火山只读 AK (${(record as ArkKeyEntry).maskedAccessKey})，自动同步该账号各模型免费额度与真实开通状态`"
                  >
                    <Tag size="small" color="blue">AK</Tag>
                  </Tooltip>
                </div>
                <code class="dm-key-cell__code">{{ (record as ArkKeyEntry).maskedKey }}</code>
                <TypographyParagraph
                  v-if="(record as ArkKeyEntry).lastError"
                  :key="(record as ArkKeyEntry).lastError ?? ''"
                  type="danger"
                  class="dm-key-error"
                  :ellipsis="ERROR_ELLIPSIS"
                >
                  {{ (record as ArkKeyEntry).lastError }}
                </TypographyParagraph>
              </div>
            </template>
          </TableColumn>

          <TableColumn :title="audioColTitle" data-index="audioQuota" :width="188">
            <template #cell="{ record }">
              <Tooltip :content="summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, 'audio').tooltip">
                <div class="dm-quota-line">
                  <div class="dm-quota-line__top">
                    <span
                      class="dm-quota-line__val"
                      :class="`is-${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, 'audio').tone}`"
                    >
                      {{ summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, "audio").text }}
                    </span>
                    <button
                      v-if="!(record as ArkKeyEntry).hasBillingCreds && summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, 'audio').percent === null"
                      type="button"
                      class="dm-quota-link-btn"
                      @click.stop="openQuotaModal(record as ArkKeyEntry)"
                    >
                      查免费额度
                    </button>
                    <button
                      v-else-if="(record as ArkKeyEntry).hasBillingCreds && (record as ArkKeyEntry).quotaSnapshot?.error && summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, 'audio').percent === null"
                      type="button"
                      class="dm-quota-link-btn"
                      style="color: #f59e0b;"
                      @click.stop="openQuotaModal(record as ArkKeyEntry)"
                    >
                      检查 AK
                    </button>
                  </div>
                  <div
                    v-if="summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, 'audio').percent !== null"
                    class="dm-quota-bar"
                  >
                    <span
                      class="dm-quota-bar__fill"
                      :class="`is-${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, 'audio').tone}`"
                      :style="{ width: `${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.audio, 'audio').percent}%` }"
                    />
                  </div>
                  <span
                    v-if="(record as ArkKeyEntry).modelQuotas?.audio?.source === 'openapi' && (record as ArkKeyEntry).modelQuotas?.audio?.total"
                    class="dm-quota-sub"
                  >
                    免费额度{{ (record as ArkKeyEntry).modelQuotas?.audio?.expireTime ? ` · ${String((record as ArkKeyEntry).modelQuotas?.audio?.expireTime).slice(0, 10)} 到期` : "" }}
                  </span>
                  <span
                    v-else-if="(record as ArkKeyEntry).modelQuotas?.audio?.localCalls"
                    class="dm-quota-sub"
                  >
                    本机已用 {{ (record as ArkKeyEntry).modelQuotas?.audio?.localUsedUnits ?? 0 }}s ({{ (record as ArkKeyEntry).modelQuotas?.audio?.localCalls }}次)
                  </span>
                </div>
              </Tooltip>
            </template>
          </TableColumn>

          <TableColumn title="TTS 语音合成" data-index="ttsQuota" :width="172">
            <template #cell="{ record }">
              <Tooltip :content="ttsMeta(record as ArkKeyEntry).tooltip">
                <div class="dm-quota-line">
                  <div class="dm-quota-line__top">
                    <span
                      class="dm-quota-line__val"
                      :class="`is-${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.tts, 'tts').tone}`"
                    >
                      {{ summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.tts, "tts").text }}
                    </span>
                    <button
                      v-if="summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.tts, 'tts').percent === null"
                      type="button"
                      class="dm-quota-link-btn"
                      @click.stop="openQuotaModal(record as ArkKeyEntry)"
                    >
                      {{ (record as ArkKeyEntry).hasBillingCreds ? "设额度" : "查额度" }}
                    </button>
                  </div>
                  <div
                    v-if="summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.tts, 'tts').percent !== null"
                    class="dm-quota-bar"
                  >
                    <span
                      class="dm-quota-bar__fill"
                      :class="`is-${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.tts, 'tts').tone}`"
                      :style="{ width: `${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.tts, 'tts').percent}%` }"
                    />
                  </div>
                  <span
                    v-if="(record as ArkKeyEntry).modelQuotas?.tts?.source === 'openapi' && (record as ArkKeyEntry).modelQuotas?.tts?.total"
                    class="dm-quota-sub"
                  >
                    {{ ttsMeta(record as ArkKeyEntry).subline }}
                  </span>
                  <span
                    v-else-if="(record as ArkKeyEntry).modelQuotas?.tts?.source === 'openapi' && (record as ArkKeyEntry).modelQuotas?.tts?.status === 'unavailable'"
                    class="dm-quota-sub"
                  >
                    无生效字数包
                  </span>
                  <span
                    v-else-if="(record as ArkKeyEntry).modelQuotas?.tts?.source === 'openapi' && (record as ArkKeyEntry).modelQuotas?.tts?.status === 'available'"
                    class="dm-quota-sub"
                  >
                    按量计费
                  </span>
                  <span
                    v-else-if="(record as ArkKeyEntry).modelQuotas?.tts?.source === 'manual' && (record as ArkKeyEntry).modelQuotas?.tts?.total"
                    class="dm-quota-sub"
                  >
                    手动追踪
                  </span>
                  <span
                    v-else-if="(record as ArkKeyEntry).modelQuotas?.tts?.localCalls"
                    class="dm-quota-sub"
                  >
                    本机已用 {{ (record as ArkKeyEntry).modelQuotas?.tts?.localUsedUnits ?? 0 }}字
                  </span>
                </div>
              </Tooltip>
            </template>
          </TableColumn>

          <TableColumn :title="imageColTitle" data-index="imageQuota" :width="164">
            <template #cell="{ record }">
              <Tooltip :content="summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.image, 'image').tooltip">
                <div class="dm-quota-line">
                  <div class="dm-quota-line__top">
                    <span
                      class="dm-quota-line__val"
                      :class="`is-${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.image, 'image').tone}`"
                    >
                      {{ summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.image, "image").text }}
                    </span>
                    <button
                      v-if="!(record as ArkKeyEntry).hasBillingCreds && summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.image, 'image').percent === null"
                      type="button"
                      class="dm-quota-link-btn"
                      @click.stop="openQuotaModal(record as ArkKeyEntry)"
                    >
                      设额度
                    </button>
                  </div>
                  <div
                    v-if="summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.image, 'image').percent !== null"
                    class="dm-quota-bar"
                  >
                    <span
                      class="dm-quota-bar__fill"
                      :class="`is-${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.image, 'image').tone}`"
                      :style="{ width: `${summarizeArkModelQuota((record as ArkKeyEntry).modelQuotas?.image, 'image').percent}%` }"
                    />
                  </div>
                  <span
                    v-if="(record as ArkKeyEntry).modelQuotas?.image?.source === 'openapi' && (record as ArkKeyEntry).modelQuotas?.image?.status === 'unavailable' && !(record as ArkKeyEntry).modelQuotas?.image?.total"
                    class="dm-quota-sub"
                  >
                    无免费体验包
                  </span>
                  <span
                    v-else-if="(record as ArkKeyEntry).modelQuotas?.image?.source === 'openapi' && (record as ArkKeyEntry).modelQuotas?.image?.total && (record as ArkKeyEntry).modelQuotas?.image?.status !== 'unavailable'"
                    class="dm-quota-sub"
                  >
                    免费额度{{ (record as ArkKeyEntry).modelQuotas?.image?.expireTime ? ` · ${String((record as ArkKeyEntry).modelQuotas?.image?.expireTime).slice(0, 10)}` : "" }}
                  </span>
                  <span
                    v-else-if="(record as ArkKeyEntry).modelQuotas?.image?.localCalls"
                    class="dm-quota-sub"
                  >
                    本机已用 {{ (record as ArkKeyEntry).modelQuotas?.image?.localUsedUnits ?? 0 }}张
                  </span>
                </div>
              </Tooltip>
            </template>
          </TableColumn>

          <TableColumn title="状态" data-index="status" :width="92">
            <template #cell="{ record }">
              <Tooltip :content="keyStatusMeta(record as ArkKeyEntry).tooltip">
                <Status
                  style="white-space: nowrap;"
                  size="small"
                  icon
                  :type="keyStatusMeta(record as ArkKeyEntry).type"
                  :text="keyStatusMeta(record as ArkKeyEntry).text"
                />
              </Tooltip>
            </template>
          </TableColumn>

          <TableColumn title="成 / 败" data-index="successCount" :width="92">
            <template #cell="{ record }">
              <div class="dm-key-cell" style="gap: 1px;">
                <span class="dm-mono" style="white-space: nowrap;">
                  {{ (record as ArkKeyEntry).successCount }} / {{ (record as ArkKeyEntry).failCount }}
                </span>
                <span v-if="(record as ArkKeyEntry).lastUsedAt" class="dm-quota-sub">
                  {{ formatShortTime((record as ArkKeyEntry).lastUsedAt) }}
                </span>
              </div>
            </template>
          </TableColumn>

          <TableColumn title="余额参考" data-index="quotaSnapshot" :width="92">
            <template #cell="{ record }">
              <Tooltip
                v-if="balanceInfo(record as ArkKeyEntry).show"
                :content="balanceInfo(record as ArkKeyEntry).tip"
              >
                <span class="dm-quota-sub dm-mono" :style="balanceInfo(record as ArkKeyEntry).isErr ? 'color: #ef4444; font-weight: 600;' : ''">
                  {{ balanceInfo(record as ArkKeyEntry).text }}
                </span>
              </Tooltip>
              <Tooltip
                v-else-if="(record as ArkKeyEntry).hasBillingCreds && (record as ArkKeyEntry).quotaSnapshot?.error"
                :content="(record as ArkKeyEntry).quotaSnapshot?.error"
              >
                <button type="button" class="dm-quota-link-btn" style="color: #f59e0b;" @click="openQuotaModal(record as ArkKeyEntry)">
                  查额异常
                </button>
              </Tooltip>
              <Tooltip
                v-else
                content="按量付费兜底余额参考；免费额度用完后按需抵扣"
              >
                <span class="dm-quota-sub">—</span>
              </Tooltip>
            </template>
          </TableColumn>

          <TableColumn title="启用" data-index="enabled" :width="64">
            <template #cell="{ record }">
              <Tooltip content="手动开关：手动关闭后绝不会自动启用；无额度自动暂停不会改动此开关">
                <Switch
                  :checked="(record as ArkKeyEntry).enabled"
                  :disabled="busy"
                  :aria-label="`切换 ${(record as ArkKeyEntry).label} 启用状态`"
                  @change="(v: boolean) => handleToggleKey(record as ArkKeyEntry, v)"
                />
              </Tooltip>
            </template>
          </TableColumn>

          <TableColumn title="操作" data-index="id" :width="98" fixed="right" align="right">
            <template #cell="{ record }">
              <div class="dm-panel__actions">
                <Button
                  size="small"
                  variant="text"
                  tone="neutral"
                  :loading="queryingId === (record as ArkKeyEntry).id"
                  :disabled="busy"
                  @click="handleQueryQuota((record as ArkKeyEntry).id)"
                >
                  查额
                </Button>
                <Dropdown @select="(act: string) => handleRowAction(record as ArkKeyEntry, act)">
                  <Button
                    size="small"
                    variant="text"
                    tone="neutral"
                    icon="v-ellipsis"
                    :disabled="busy"
                    aria-label="更多密钥操作"
                  />
                  <template #content>
                    <Doption value="quota" label="查询额度 / 测活" icon="v-refresh-cw" />
                    <Doption value="quota-config" label="额度与 AK/SK 设置" icon="v-sliders-horizontal" />
                    <Doption value="reset" label="重置冷却 / 恢复" icon="v-rotate-ccw" />
                    <Doption value="rename" label="修改备注" icon="v-settings-2" />
                    <Doption value="delete" label="删除密钥" icon="v-trash" />
                  </template>
                </Dropdown>
              </div>
            </template>
          </TableColumn>
        </Table>
      </div>

      <div v-else class="dm-empty-card">
        <span class="dm-empty-card__icon">
          <KeyRound :size="18" />
        </span>
        <strong class="dm-empty-card__title">尚未添加火山方舟 API 密钥</strong>
        <p class="dm-empty-card__desc">
          添加或从旧目录导入后，即可启用 Seed-Audio-1.5 音乐、拟真音效与角色配音，并支持按模型额度智能调度与故障转移。
        </p>
        <div class="dm-empty-card__actions">
          <Button size="small" type="primary" :disabled="busy" @click="addModalOpen = true">
            <template #icon-before><Plus :size="12" /></template>
            添加密钥
          </Button>
          <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="handleImportLegacy">
            <template #icon-before><FolderInput :size="12" /></template>
            从目录导入
          </Button>
        </div>
      </div>

      <!-- 极细底部状态脚条 -->
      <div class="dm-table-foot">
        <div v-if="pool" class="dm-table-foot__stats">
          <span class="dm-dot" :class="`is-${poolDotTone}`" />
          <span>
            可用 <strong>{{ pool.summary.healthy }}</strong>/{{ pool.summary.total }}
          </span>
          <template v-if="(pool.summary.autoPaused ?? 0) > 0">
            <span class="dm-table-foot__sep">·</span>
            <span class="is-err">
              自动暂停 <strong>{{ pool.summary.autoPaused }}</strong>
            </span>
          </template>
          <template v-if="(pool.summary.manualDisabled ?? 0) > 0">
            <span class="dm-table-foot__sep">·</span>
            <span>
              手动停用 <strong>{{ pool.summary.manualDisabled }}</strong>
            </span>
          </template>
          <span class="dm-table-foot__sep">·</span>
          <span :class="{ 'is-warn': pool.summary.coolingDown > 0 }">
            冷却 <strong>{{ pool.summary.coolingDown }}</strong>
          </span>
          <template v-if="pool.lastQuotaRefreshAt">
            <span class="dm-table-foot__sep">·</span>
            <span>刷新 {{ formatShortTime(pool.lastQuotaRefreshAt) }}</span>
          </template>
        </div>

        <Tooltip :content="circuitRuleTooltip">
          <span class="dm-table-foot__rule">
            <Info :size="12" />
            智能调度 · 手动停用不自启
          </span>
        </Tooltip>
      </div>
    </section>

    <!-- 语音控制台 TTS 2.0/3.0 与方舟模型凭据配置 -->
    <section class="dm-panel dm-panel--compact-form">
      <div class="dm-panel__head">
        <h2><KeyRound :size="15" /> 模型与语音凭据（TTS 2.0 / 3.0）</h2>
        <div class="dm-panel__actions">
          <Tag size="small" :color="voiceCred?.configured ? 'green' : 'neutral'">
            {{ voiceCred?.configured ? "已配置语音" : "未配置独立 TTS" }}
          </Tag>
          <Button
            v-if="voiceCred?.configured"
            size="small"
            variant="text"
            tone="error"
            :disabled="credSaving"
            @click="handleClearVoiceCreds"
          >
            清除
          </Button>
          <Button size="small" type="primary" :loading="credSaving" @click="handleSaveCredentials">
            保存并热生效
          </Button>
        </div>
      </div>

      <Form class="dm-form-full" layout="vertical" :model="credDraft">
        <div class="dm-form-grid">
          <FormItem label="火山方舟 Base URL">
            <Input v-model:value="credDraft.arkBaseUrl" placeholder="https://ark.cn-beijing.volces.com/api/v3" />
          </FormItem>

          <FormItem label="方舟音频模型 (Seed-Audio-1.5)">
            <Input v-model:value="credDraft.arkAudioModel" placeholder="doubao-seed-audio-1-5-261128" />
          </FormItem>

          <FormItem label="豆包语音 API Key (TTS 2.0 / 3.0)">
            <InputPassword
              v-model:value="credDraft.voiceApiKey"
              :max-length="256"
              :placeholder="voiceCred?.hasVoiceApiKey ? `已保存：${voiceCred.maskedVoiceApiKey}` : '可选，DOUBAO_VOICE_API_KEY'"
            />
          </FormItem>

          <FormItem label="OpenSpeech App ID（可选）">
            <Input
              v-model:value="credDraft.openspeechAppId"
              :placeholder="voiceCred?.hasAppId ? `已保存：${voiceCred.maskedAppId}` : 'TTS 2.0 双凭据，留空不变'"
            />
          </FormItem>

          <FormItem label="OpenSpeech Access Key（可选）">
            <InputPassword
              v-model:value="credDraft.openspeechAccessKey"
              :max-length="256"
              :placeholder="voiceCred?.hasAccessKey ? `已保存：${voiceCred.maskedAccessKey}` : '留空保持不变'"
            />
          </FormItem>

          <FormItem label="云端生图模型 (可选 Seedream 5.5)">
            <Input v-model:value="credDraft.arkImageModel" placeholder="doubao-seedream-5-5-261028" />
          </FormItem>
        </div>

        <div class="dm-form-switch-row">
          <div class="dm-form-switch-row__text">
            <strong>允许火山方舟云端生图（ARK_IMAGE_ENABLED）</strong>
            <span class="dm-hint">默认关闭，优先走免费隔离豆包工位；仅当显式传 provider=ark 时启用。</span>
          </div>
          <Switch v-model:checked="credDraft.arkImageEnabled" aria-label="允许火山方舟云端生图" />
        </div>
      </Form>
    </section>

    <!-- 添加单条/批量密钥弹窗 -->
    <ModalDialog
      :open="addModalOpen"
      width="520px"
      aria-label="添加火山方舟密钥"
      aria-modal="true"
      @update:open="(v: boolean) => (addModalOpen = v)"
    >
      <ModalHeader title="添加火山方舟 API 密钥" />
      <ModalBody>
        <Form class="dm-form-full" layout="vertical" :model="addDraft">
          <FormItem label="备注名称前缀（批量添加时自动追加 #1、#2）">
            <Input v-model:value="addDraft.label" placeholder="如：主密钥 / 备用密钥" />
          </FormItem>
          <FormItem label="API Key（支持单条粘贴，或按换行 / 逗号 / 分号批量粘贴）">
            <Textarea
              v-model:value="addDraft.rawKeys"
              :rows="5"
              placeholder="在此粘贴一把或多把火山方舟 API Key，自动去重且仅存本地 0600 权限文件"
            />
          </FormItem>
        </Form>
      </ModalBody>
      <ModalFooter
        :btns="[
          { key: 'cancel', children: '取消', onClick: () => (addModalOpen = false) },
          { key: 'ok', type: 'primary', children: '添加并热生效', loading: busy, onClick: handleAddKeys },
        ]"
      />
    </ModalDialog>

    <!-- 修改备注弹窗 -->
    <ModalDialog
      :open="renameModalOpen"
      width="420px"
      aria-label="修改密钥备注"
      aria-modal="true"
      @update:open="(v: boolean) => (renameModalOpen = v)"
    >
      <ModalHeader title="修改密钥备注" />
      <ModalBody>
        <Form class="dm-form-full" layout="vertical" :model="renameDraft">
          <FormItem label="新备注名称">
            <Input v-model:value="renameDraft.label" placeholder="输入便于区分的备注名称" />
          </FormItem>
        </Form>
      </ModalBody>
      <ModalFooter
        :btns="[
          { key: 'cancel', children: '取消', onClick: () => (renameModalOpen = false) },
          { key: 'ok', type: 'primary', children: '保存', loading: busy, onClick: handleRenameSave },
        ]"
      />
    </ModalDialog>

    <!-- 额度查询与 AK/SK 双轨配置弹窗 -->
    <ModalDialog
      :open="quotaModalOpen"
      width="560px"
      aria-label="额度与 AK/SK 设置"
      aria-modal="true"
      @update:open="(v: boolean) => (quotaModalOpen = v)"
    >
      <ModalHeader :title="`模型免费额度与 AK/SK 设置 · ${quotaDraft.label}`" />
      <ModalBody>
        <Form class="dm-form-full" layout="vertical" :model="quotaDraft">
          <p class="dm-hint" style="margin: 0 0 10px; line-height: 1.55;">
            查询各模型精确免费额度（与控制台右上角「免费额度剩余」同源）需绑定对应火山账号的<strong>只读 IAM AK/SK</strong>（推理 Key <code>ark-xxx</code> 官网未开放额度接口）。系统主调 <code>ark:ListModelActivations</code>（<code>WithFreeUsage=true</code>）、<code>speech_saas_prod:ResourcePacksStatus</code>（豆包语音 TTS 1.0/2.0/3.0 字数包）与 <code>billing:ListResourcePackages</code> 拉取真实开通状态、免费余量及到期时间；额度按<strong>火山账号</strong>归属，不同账号的 Key 各自绑定即可独立追踪。凭据仅存本机 <code>0600</code> 权限文件。
          </p>

          <div class="dm-form-grid">
            <FormItem label="火山只读 AccessKeyId（可选）">
              <Input
                v-model:value="quotaDraft.volcAccessKey"
                :max-length="256"
                :disabled="quotaDraft.clearBillingCreds"
                :placeholder="quotaDraft.hasBillingCreds ? `已绑定：${quotaDraft.maskedAccessKey}（留空不变）` : 'AKLT...'"
              />
            </FormItem>
            <FormItem label="火山只读 SecretAccessKey（可选）">
              <InputPassword
                v-model:value="quotaDraft.volcSecretKey"
                :max-length="256"
                :disabled="quotaDraft.clearBillingCreds"
                :placeholder="quotaDraft.hasBillingCreds ? '已保存（留空不变，支持完整 60 位含 ==）' : '支持完整 60 位 Base64 SK（含末尾 ==）'"
              />
            </FormItem>
          </div>

          <div v-if="quotaDraft.hasBillingCreds" class="dm-form-switch-row" style="margin-bottom: 10px;">
            <div class="dm-form-switch-row__text">
              <strong>解绑已保存的 AK/SK 凭据</strong>
              <span class="dm-hint">清除后回退为推理 Key 探测 + 下方手动免费额度扣减。</span>
            </div>
            <Switch v-model:checked="quotaDraft.clearBillingCreds" aria-label="解绑 AK/SK" />
          </div>

          <div class="dm-form-grid">
            <FormItem label="音频免费总额（Seed-Audio-1.5，可选）">
              <InputNumber
                v-model:value="quotaDraft.audioTotal"
                :min="0"
                :step="60"
                placeholder="留空不设上限"
              />
            </FormItem>
            <FormItem label="音频额度单位">
              <Select v-model:value="quotaDraft.audioUnit" :options="audioUnitOptions" />
            </FormItem>
            <FormItem label="TTS 免费总额（2.0 / 3.0，可选）">
              <InputNumber
                v-model:value="quotaDraft.ttsTotal"
                :min="0"
                :step="1000"
                placeholder="如 20000，留空不设"
              />
            </FormItem>
            <FormItem label="TTS 额度单位">
              <Select v-model:value="quotaDraft.ttsUnit" :options="ttsUnitOptions" />
            </FormItem>
            <FormItem label="生图免费总额（Seedream-5.5，可选）">
              <InputNumber
                v-model:value="quotaDraft.imageTotal"
                :min="0"
                :step="10"
                placeholder="留空不设上限"
              />
            </FormItem>
            <FormItem label="生图额度单位">
              <Select v-model:value="quotaDraft.imageUnit" :options="imageUnitOptions" />
            </FormItem>
          </div>

          <div class="dm-form-switch-row">
            <div class="dm-form-switch-row__text">
              <strong>重置本地已用计数</strong>
              <span class="dm-hint">归零该密钥本地累计的音频秒数与生图张数（重新从总额扣减）。</span>
            </div>
            <Switch v-model:checked="quotaDraft.resetLocalUsage" aria-label="重置本地已用计数" />
          </div>

          <div v-if="currentPackages.length" style="margin-top: 12px;">
            <div class="dm-hint" style="margin-bottom: 6px; font-weight: 500;">
              最近拉取到的官方免费额度 / 资源包（{{ currentPackages.length }} 项）
            </div>
            <div class="dm-pkg-list">
              <div v-for="(pkg, idx) in currentPackages" :key="pkg.id || idx" class="dm-pkg-row">
                <span class="dm-ellipsis" :title="`${pkg.product} ${pkg.spec}${pkg.expireTime ? ` · 到期 ${pkg.expireTime.slice(0, 10)}` : ''}`">
                  <Tag size="small" :color="pkg.matchedModel === 'audio' ? 'purple' : pkg.matchedModel === 'tts' ? 'green' : pkg.matchedModel === 'image' ? 'blue' : 'neutral'">
                    {{ pkg.matchedModel === "audio" ? "音频" : pkg.matchedModel === "tts" ? "TTS" : pkg.matchedModel === "image" ? "生图" : "其他" }}
                  </Tag>
                  {{ pkg.spec || pkg.product || pkg.id }}
                  <span v-if="pkg.expireTime" class="dm-hint" style="margin-left: 4px; font-size: 11px;">
                    ({{ pkg.expireTime.slice(0, 10) }} 到期)
                  </span>
                </span>
                <span class="dm-mono" style="white-space: nowrap;">
                  剩 {{ formatPkgAmount(pkg.remaining, pkg.unit) }} / {{ formatPkgAmount(pkg.total, pkg.unit) }}
                </span>
              </div>
            </div>
          </div>
        </Form>
      </ModalBody>
      <ModalFooter
        :btns="[
          { key: 'cancel', children: '取消', onClick: () => (quotaModalOpen = false) },
          { key: 'save', children: '仅保存', loading: busy, onClick: () => handleQuotaSave(false) },
          { key: 'save-query', type: 'primary', children: '保存并立即查额', loading: busy, onClick: () => handleQuotaSave(true) },
        ]"
      />
    </ModalDialog>
  </div>
</template>
