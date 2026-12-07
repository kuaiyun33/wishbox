<script setup lang="ts">
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputPassword as InputPassword,
  VuiModalBody as ModalBody,
  VuiModalDialog as ModalDialog,
  VuiModalFooter as ModalFooter,
  VuiModalHeader as ModalHeader,
  VuiStatus as Status,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTextarea as Textarea,
  VuiTooltip as Tooltip,
  VuiTypographyParagraph as TypographyParagraph,
  type TypographyEllipsis,
} from "vueui";
import { Doption, Dropdown, Message, Table, TableColumn } from "../shared/account-controls";
import { FolderInput, Info, KeyRound, Plus, RotateCcw, ShieldCheck } from "@lucide/vue";
import { computed, reactive, ref, watch } from "vue";
import { confirmAction } from "../../components/app-dialog-state";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { ArkKeyEntry, ArkKeyStrategy } from "../../types/doubaoMedia";
import { arkKeyBadge, extractErrorMessage, formatShortTime, parseBatchArkKeys } from "./format";

const store = useDoubaoMediaStore();
const busy = ref(false);
const testingId = ref<string | null>(null);
/** 密钥异常提示默认折叠为 2 行，超出时通过 VueUI 排版组件提供展开/收起。 */
const ERROR_ELLIPSIS: TypographyEllipsis = { rows: 2, expandable: true };

const addModalOpen = ref(false);
const addDraft = reactive({ label: "备用密钥", rawKeys: "" });

const renameModalOpen = ref(false);
const renameDraft = reactive({ id: "", label: "" });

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

const circuitRuleTooltip =
  "自动熔断：402 余额不足冷却 6h · 401/403 失效冷却 24h · 404 未开通冷却 1h · 429 限流递增冷却 60~180s · 5xx 冷却 20s；所有增删改立即热生效，无需重启网关。";

const poolDotTone = computed<"success" | "warning" | "error" | "muted">(() => {
  const s = pool.value?.summary;
  if (!s || s.total === 0) return "muted";
  if (s.healthy === s.total) return "success";
  if (s.healthy > 0) return "warning";
  return "error";
});

function keyStatusType(entry: ArkKeyEntry): "success" | "warning" | "error" | "default" {
  const c = arkKeyBadge(entry).color;
  if (c === "green") return "success";
  if (c === "orange") return "warning";
  if (c === "red") return "error";
  return "default";
}

function keyStatusShortText(entry: ArkKeyEntry): string {
  const raw = arkKeyBadge(entry).text;
  if (raw === "正常可用") return "可用";
  return raw.replace(/^(限流|异常)冷却 · /, "冷却 ").replace(/^额度耗尽 · /, "耗尽 ").replace(/^未开通模型 · /, "未开通 ");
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
  { value: "least-used", shortLabel: "最少", label: "最少调用" },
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

async function handleTestKeys(id?: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  testingId.value = id ?? "__all__";
  try {
    const res = await store.testArkKeys(id);
    const list = Array.isArray(res.results) ? (res.results as Array<Record<string, unknown>>) : [];
    if (id && list[0]) {
      const one = list[0];
      if (one.ok) Message.success(`测活通过 · 延迟 ${one.latencyMs ?? 0}ms`);
      else Message.warning(`测活异常：${String(one.summary ?? one.error ?? "失败")}`);
    } else {
      const okCnt = list.filter((x) => Boolean(x.ok)).length;
      Message.success(`全量零扣费测活完成：${okCnt}/${list.length} 把可用`);
    }
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
    testingId.value = null;
  }
}

async function handleReset(id?: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await store.resetArkKeys(id);
    Message.success(id ? "已清除该密钥冷却状态" : "已清除全部密钥熔断冷却状态");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleToggleKey(row: ArkKeyEntry, next: boolean): Promise<void> {
  try {
    await store.updateArkKey(row.id, { enabled: next });
    Message.success(`[${row.label}] ${next ? "已启用" : "已停用"}`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

function openRename(row: ArkKeyEntry): void {
  renameDraft.id = row.id;
  renameDraft.label = row.label;
  renameModalOpen.value = true;
}

async function handleRenameSave(): Promise<void> {
  if (!renameDraft.id || !renameDraft.label.trim()) return;
  busy.value = true;
  try {
    await store.updateArkKey(renameDraft.id, { label: renameDraft.label.trim() });
    renameModalOpen.value = false;
    Message.success("密钥备注已更新");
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

function handleRowAction(row: ArkKeyEntry, action: string): void {
  if (action === "reset") void handleReset(row.id);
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
    <!-- 密钥池主面板：单行紧凑工具栏（小窗口不折行） + 零占位底部统计脚条 -->
    <section class="dm-panel">
      <div class="dm-toolbar dm-toolbar--nowrap">
        <div class="dm-seg" role="radiogroup" aria-label="调度策略">
          <Tooltip v-for="s in strategies" :key="s.value" :content="`${s.label}（实时热生效）`">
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
          <Tooltip content="从旧版 DoubaoMediaGateway 目录只读导入密钥与配置">
            <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="handleImportLegacy">
              <template #icon-before><FolderInput :size="12" /></template>
              导入
            </Button>
          </Tooltip>
          <Tooltip content="对密钥池执行全量零扣费测活">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              :loading="testingId === '__all__'"
              :disabled="busy || !pool?.keys.length"
              @click="handleTestKeys()"
            >
              <template #icon-before><ShieldCheck :size="12" /></template>
              测活
            </Button>
          </Tooltip>
          <Tooltip content="清除全部密钥的熔断冷却状态">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              :disabled="busy || !pool?.keys.length"
              @click="handleReset()"
            >
              <template #icon-before><RotateCcw :size="12" /></template>
              重置
            </Button>
          </Tooltip>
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
        <Table :data="pool.keys" :pagination="false">
          <TableColumn title="备注 / 密钥" data-index="label">
            <template #cell="{ record }">
              <div class="dm-key-cell">
                <strong class="dm-ellipsis">{{ (record as ArkKeyEntry).label || "未命名密钥" }}</strong>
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

          <TableColumn title="状态" data-index="status" :width="118">
            <template #cell="{ record }">
              <Status
                style="white-space: nowrap;"
                size="small"
                icon
                :type="keyStatusType(record as ArkKeyEntry)"
                :text="keyStatusShortText(record as ArkKeyEntry)"
              />
            </template>
          </TableColumn>

          <TableColumn title="成 / 败" data-index="successCount" :width="72">
            <template #cell="{ record }">
              <span class="dm-mono">
                {{ (record as ArkKeyEntry).successCount }} / {{ (record as ArkKeyEntry).failCount }}
              </span>
            </template>
          </TableColumn>

          <TableColumn title="最近调用" data-index="lastUsedAt" :width="78">
            <template #cell="{ record }">
              <span class="dm-hint dm-mono">{{ formatShortTime((record as ArkKeyEntry).lastUsedAt) }}</span>
            </template>
          </TableColumn>

          <TableColumn title="启用" data-index="enabled" :width="56">
            <template #cell="{ record }">
              <Switch
                :checked="(record as ArkKeyEntry).enabled"
                :disabled="busy"
                :aria-label="`切换 ${(record as ArkKeyEntry).label} 启用状态`"
                @change="(v: boolean) => handleToggleKey(record as ArkKeyEntry, v)"
              />
            </template>
          </TableColumn>

          <TableColumn title="操作" data-index="id" :width="84">
            <template #cell="{ record }">
              <div class="dm-panel__actions">
                <Button
                  size="small"
                  variant="text"
                  tone="neutral"
                  :loading="testingId === (record as ArkKeyEntry).id"
                  :disabled="busy"
                  @click="handleTestKeys((record as ArkKeyEntry).id)"
                >
                  测活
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
                    <Doption value="reset" label="重置冷却" icon="v-rotate-ccw" />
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
          添加或从旧目录导入后，即可启用 Seed-Audio-1.5 音乐、拟真音效与角色配音，并支持多 Key 故障转移。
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

      <!-- 极细底部状态脚条：替代工具栏统计文字，不占工具栏宽度也不额外拉高卡片 -->
      <div class="dm-table-foot">
        <div v-if="pool" class="dm-table-foot__stats">
          <span class="dm-dot" :class="`is-${poolDotTone}`" />
          <span>
            可用 <strong>{{ pool.summary.healthy }}</strong>/{{ pool.summary.total }}
          </span>
          <span class="dm-table-foot__sep">·</span>
          <span :class="{ 'is-warn': pool.summary.coolingDown > 0 }">
            冷却 <strong>{{ pool.summary.coolingDown }}</strong>
          </span>
          <template v-if="pool.summary.invalid > 0 || pool.summary.exhausted > 0">
            <span class="dm-table-foot__sep">·</span>
            <span class="is-err">
              异常 <strong>{{ pool.summary.invalid + pool.summary.exhausted }}</strong>
            </span>
          </template>
        </div>

        <Tooltip :content="circuitRuleTooltip">
          <span class="dm-table-foot__rule">
            <Info :size="12" />
            熔断规则 · 热生效
          </span>
        </Tooltip>
      </div>
    </section>

    <!-- 语音控制台 TTS 2.0/3.0 与方舟模型凭据配置（紧凑双列网格） -->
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
  </div>
</template>
