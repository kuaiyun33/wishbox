<script setup lang="ts">
/**
 * 全系统模型定价管理面板：一键联网拉价、自动更新间隔、搜索筛选、分页、新增/编辑/删除自定义单价。
 *
 * 与 pchat-sand 保持一致的合并语义：
 * - 一键更新从 models.dev 拉取官方单价（失败自动回落 LiteLLM），仅更新内置行并补新模型；
 * - 用户手动新增或编辑过的行自动标记为「自定义」，远程同步与版本重启均不会覆盖；
 * - 任意改动立即生效于 Codex 服务、Codex 账号统计与 Antigravity 会话用量，并自动重算 Codex 历史费用。
 */
import {
  VuiButton as Button,
  VuiEmpty as Empty,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiSelect as Select,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Alert, Message, Pagination, Skeleton, SkeletonLine } from "../shared/account-controls";
import { Pencil, Plus, RefreshCw, Search, Trash2 } from "@lucide/vue";
import { computed, onMounted, reactive, ref, watch } from "vue";
import { confirmAction } from "../../components/app-dialog-state";
import { useModelPricingStore } from "../../stores/modelPricing";
import { useCodexServiceStore } from "../../stores/codexService";
import {
  EMPTY_PRICING_FORM,
  PRICING_REFRESH_INTERVAL_MINUTES,
  describePricingSync,
  extractPricingError,
  formatPricingSyncedAt,
  pricingRefreshIntervalLabel,
  type ModelPricingItem,
  type ModelPricingSaveInput,
} from "../../types/modelPricing";
import "./model-pricing.less";

const props = withDefaults(
  defineProps<{
    /** 抽屉场景使用更紧凑的间距 */
    compact?: boolean;
    /** 是否展示手动重算 Codex 历史费用按钮 */
    showRepriceCodex?: boolean;
  }>(),
  {
    compact: false,
    showRepriceCodex: false,
  },
);

const pricingStore = useModelPricingStore();
const codexServiceStore = useCodexServiceStore();

const search = ref("");
const filterScope = ref<"all" | "custom">("all");
const page = ref(1);
const pageSize = ref(props.compact ? 12 : 20);
const repricingCodex = ref(false);

const modalOpen = ref(false);
const editingModelId = ref<string | null>(null);
const form = reactive<ModelPricingSaveInput>({ ...EMPTY_PRICING_FORM });

const isEditMode = computed(() => Boolean(editingModelId.value));
const modalTitle = computed(() => (isEditMode.value ? "编辑模型定价" : "新增模型定价"));

const intervalOptions = PRICING_REFRESH_INTERVAL_MINUTES.map((minutes) => ({
  value: String(minutes),
  label: pricingRefreshIntervalLabel(minutes),
}));

const intervalValue = computed({
  get: () => String(pricingStore.refreshIntervalMinutes),
  set: (value: string) => {
    void handleIntervalChange(value);
  },
});

const filteredItems = computed(() => {
  const keyword = search.value.trim().toLowerCase();
  return pricingStore.items.filter((item) => {
    if (filterScope.value === "custom" && item.builtin) return false;
    if (!keyword) return true;
    return (
      item.modelId.toLowerCase().includes(keyword) ||
      item.displayName.toLowerCase().includes(keyword)
    );
  });
});

const pageCount = computed(() => Math.max(1, Math.ceil(filteredItems.value.length / pageSize.value)));

const pagedItems = computed(() => {
  const start = (page.value - 1) * pageSize.value;
  return filteredItems.value.slice(start, start + pageSize.value);
});

watch([search, filterScope], () => {
  page.value = 1;
});

watch(pageCount, (maxPage) => {
  if (page.value > maxPage) page.value = maxPage;
});

function openAddModal(): void {
  editingModelId.value = null;
  Object.assign(form, EMPTY_PRICING_FORM);
  modalOpen.value = true;
}

function openEditModal(item: ModelPricingItem): void {
  editingModelId.value = item.modelId;
  Object.assign(form, {
    modelId: item.modelId,
    displayName: item.displayName,
    inputCostPerMillion: item.inputCostPerMillion,
    outputCostPerMillion: item.outputCostPerMillion,
    cacheReadCostPerMillion: item.cacheReadCostPerMillion,
    cacheCreationCostPerMillion: item.cacheCreationCostPerMillion,
  });
  modalOpen.value = true;
}

function validatePriceField(value: string, label: string): string | null {
  const trimmed = String(value ?? "").trim();
  if (!/^\d+(?:\.\d+)?$/.test(trimmed) || !Number.isFinite(Number(trimmed))) {
    return `${label}必须是非负数字`;
  }
  return null;
}

async function handleSubmit(): Promise<void> {
  const modelId = form.modelId.trim().toLowerCase();
  if (!modelId) {
    Message.warning("模型 ID 不能为空");
    return;
  }
  const fields: Array<[string, string]> = [
    [form.inputCostPerMillion, "输入成本"],
    [form.outputCostPerMillion, "输出成本"],
    [form.cacheReadCostPerMillion, "缓存命中成本"],
    [form.cacheCreationCostPerMillion, "缓存创建成本"],
  ];
  for (const [val, label] of fields) {
    const err = validatePriceField(val, label);
    if (err) {
      Message.warning(err);
      return;
    }
  }

  try {
    await pricingStore.save({
      modelId,
      displayName: form.displayName.trim() || modelId,
      inputCostPerMillion: form.inputCostPerMillion.trim(),
      outputCostPerMillion: form.outputCostPerMillion.trim(),
      cacheReadCostPerMillion: form.cacheReadCostPerMillion.trim(),
      cacheCreationCostPerMillion: form.cacheCreationCostPerMillion.trim(),
    });
    modalOpen.value = false;
    Message.success("模型定价已保存并生效");
  } catch (cause) {
    Message.error(extractPricingError(cause, "保存模型定价失败"));
  }
}

async function handleRemove(item: ModelPricingItem): Promise<void> {
  const ok = await confirmAction({
    title: "删除自定义定价",
    content: `确定删除「${item.displayName || item.modelId}（${item.modelId}）」？若该模型属于官方内置价目，下次更新价目或重启应用时将自动补回官方单价。`,
    okText: "删除",
    danger: true,
  });
  if (!ok) return;

  try {
    await pricingStore.remove(item.modelId);
    Message.success(`已删除「${item.modelId}」`);
  } catch (cause) {
    Message.error(extractPricingError(cause, "删除模型定价失败"));
  }
}

async function handleSyncCatalog(): Promise<void> {
  try {
    const result = await pricingStore.syncCatalog();
    Message.success(describePricingSync(result));
  } catch (cause) {
    Message.error(extractPricingError(cause, "拉取最新价目失败"));
  }
}

async function handleIntervalChange(value: string): Promise<void> {
  const minutes = Number(value);
  if (!Number.isFinite(minutes) || minutes === pricingStore.refreshIntervalMinutes) return;
  try {
    const result = await pricingStore.setRefreshInterval(minutes);
    Message.success(result.message);
  } catch (cause) {
    Message.error(extractPricingError(cause, "更新自动刷新间隔失败"));
  }
}

async function handleRepriceCodex(): Promise<void> {
  repricingCodex.value = true;
  try {
    const count = await codexServiceStore.repriceLogs();
    await codexServiceStore.reload(true);
    Message.success(`已按最新单价重算 ${count} 条 Codex 历史日志费用`);
  } catch (cause) {
    Message.error(extractPricingError(cause, "重算历史日志失败"));
  } finally {
    repricingCodex.value = false;
  }
}

onMounted(() => {
  void pricingStore.load(pricingStore.loaded);
});
</script>

<template>
  <div class="mp-root" :class="{ 'mp-root--compact': compact }">
    <!-- 顶部搜索、筛选与操作按钮 -->
    <div class="mp-toolbar">
      <div class="mp-toolbar__search">
        <Input
          v-model:value="search"
          placeholder="搜索模型 ID 或显示名称…"
          clearable
          aria-label="搜索模型定价"
        >
          <template #prefix><Search :size="14" /></template>
        </Input>
      </div>

      <div class="mp-toolbar__right">
        <div class="mp-seg" role="tablist" aria-label="筛选价目类型">
          <button
            type="button"
            :class="{ 'is-active': filterScope === 'all' }"
            @click="filterScope = 'all'"
          >
            全部（{{ pricingStore.items.length }}）
          </button>
          <button
            type="button"
            :class="{ 'is-active': filterScope === 'custom' }"
            @click="filterScope = 'custom'"
          >
            自定义（{{ pricingStore.customCount }}）
          </button>
        </div>

        <Tooltip content="从 models.dev 一键拉取官方单价（失败自动回落 LiteLLM），自定义行不会被覆盖">
          <Button
            size="small"
            variant="soft"
            tone="neutral"
            :loading="pricingStore.syncing"
            :disabled="pricingStore.busy"
            data-testid="pricing-sync-btn"
            @click="handleSyncCatalog"
          >
            <template #icon-before><RefreshCw :size="13" /></template>
            更新价目
          </Button>
        </Tooltip>

        <Button
          size="small"
          type="primary"
          :disabled="pricingStore.busy || pricingStore.syncing"
          data-testid="pricing-add-btn"
          @click="openAddModal"
        >
          <template #icon-before><Plus :size="13" /></template>
          新增定价
        </Button>
      </div>
    </div>

    <!-- 同步状态、作用范围与自动刷新周期 -->
    <div class="mp-meta-bar">
      <div class="mp-meta-bar__info">
        <span>
          单位：<strong>USD / 1M Tokens</strong>
        </span>
        <span class="mp-meta-bar__dot">·</span>
        <span>
          上次同步：<strong>{{ formatPricingSyncedAt(pricingStore.lastSyncedAtMs) }}</strong>
          <template v-if="pricingStore.lastSyncSource">（{{ pricingStore.lastSyncSource }}）</template>
        </span>
      </div>

      <div class="mp-meta-bar__controls">
        <Button
          v-if="showRepriceCodex"
          size="small"
          variant="text"
          tone="neutral"
          :loading="repricingCodex"
          @click="handleRepriceCodex"
        >
          重算历史费用
        </Button>
        <Select
          v-model:value="intervalValue"
          class="mp-interval-select"
          :options="intervalOptions"
          aria-label="自动更新价目间隔"
        />
      </div>
    </div>

    <Alert v-if="pricingStore.error" type="error" closable>
      {{ pricingStore.error }}
    </Alert>

    <Skeleton v-if="pricingStore.loading && !pricingStore.items.length" animation>
      <SkeletonLine :rows="6" />
    </Skeleton>

    <Empty
      v-else-if="!pagedItems.length"
      :description="search.trim() || filterScope === 'custom' ? '没有匹配的模型定价，换个关键词或点「新增定价」添加' : '暂无模型定价，请点击「更新价目」拉取'"
    />

    <div v-else class="mp-list">
      <article v-for="item in pagedItems" :key="item.modelId" class="mp-row">
        <div class="mp-row__ident">
          <div class="mp-row__name">
            <span :title="item.displayName || item.modelId">{{ item.displayName || item.modelId }}</span>
            <Tag v-if="!item.builtin" size="small" color="blue">自定义</Tag>
          </div>
          <div class="mp-row__id" :title="item.modelId">{{ item.modelId }}</div>
        </div>

        <div class="mp-row__prices">
          <span class="mp-price-chip"><em>入</em><strong>${{ item.inputCostPerMillion }}</strong></span>
          <span class="mp-price-chip"><em>出</em><strong>${{ item.outputCostPerMillion }}</strong></span>
          <span class="mp-price-chip"><em>命中</em><strong>${{ item.cacheReadCostPerMillion }}</strong></span>
          <span class="mp-price-chip"><em>创建</em><strong>${{ item.cacheCreationCostPerMillion }}</strong></span>
        </div>

        <div class="mp-row__ops">
          <Button
            size="small"
            variant="text"
            tone="neutral"
            :aria-label="`编辑 ${item.modelId}`"
            @click="openEditModal(item)"
          >
            <template #icon-before><Pencil :size="12" /></template>
            编辑
          </Button>
          <Button
            v-if="!item.builtin"
            size="small"
            variant="text"
            tone="neutral"
            :aria-label="`删除 ${item.modelId}`"
            @click="handleRemove(item)"
          >
            <template #icon-before><Trash2 :size="12" /></template>
            删除
          </Button>
        </div>
      </article>
    </div>

    <div v-if="filteredItems.length > 0" class="mp-footer">
      <span class="mp-footer__summary">
        共 {{ filteredItems.length }} 条定价（Codex 与 Antigravity 实时共用）
      </span>
      <Pagination
        v-if="filteredItems.length > pageSize"
        v-model:current="page"
        :total="filteredItems.length"
        :page-size="pageSize"
        size="small"
      />
    </div>

    <!-- 新增 / 编辑单条定价弹窗 -->
    <VuiModalDialog
      :open="modalOpen"
      :aria-label="modalTitle"
      aria-modal="true"
      width="520px"
      @update:open="val => { if (!pricingStore.busy) modalOpen = val; }"
    >
      <VuiModalHeader :title="modalTitle" />
      <VuiModalBody>
        <Form layout="vertical" :model="form">
          <FormItem label="模型 ID">
            <Input
              v-model:value="form.modelId"
              aria-label="模型 ID"
              placeholder="例如 claude-sonnet-4-6 或 gpt-5.4"
              :disabled="isEditMode || pricingStore.busy"
            />
          </FormItem>

          <FormItem label="显示名称">
            <Input
              v-model:value="form.displayName"
              aria-label="显示名称"
              placeholder="例如 Claude Sonnet 4.6"
              :disabled="pricingStore.busy"
            />
          </FormItem>

          <div class="mp-form-grid">
            <FormItem label="输入成本（USD / 1M）">
              <Input
                v-model:value="form.inputCostPerMillion"
                aria-label="输入成本"
                placeholder="例如 2.5"
                :disabled="pricingStore.busy"
              />
            </FormItem>
            <FormItem label="输出成本（USD / 1M）">
              <Input
                v-model:value="form.outputCostPerMillion"
                aria-label="输出成本"
                placeholder="例如 15"
                :disabled="pricingStore.busy"
              />
            </FormItem>
            <FormItem label="缓存命中成本（USD / 1M）">
              <Input
                v-model:value="form.cacheReadCostPerMillion"
                aria-label="缓存命中成本"
                placeholder="例如 0.25"
                :disabled="pricingStore.busy"
              />
            </FormItem>
            <FormItem label="缓存创建成本（USD / 1M）">
              <Input
                v-model:value="form.cacheCreationCostPerMillion"
                aria-label="缓存创建成本"
                placeholder="例如 0"
                :disabled="pricingStore.busy"
              />
            </FormItem>
          </div>
        </Form>
        <p class="mp-form-hint">
          查价时会自动剥离供应商前缀、日期后缀与思考等级后缀（如 -high / -thinking / -xhigh）。保存后将标为自定义，后续一键更新不会被覆盖，并实时应用到 Codex 服务、Codex 账号统计与 Antigravity 会话用量。
        </p>
      </VuiModalBody>
      <VuiModalFooter
        :btns="[
          { key: 'cancel', children: '取消', disabled: pricingStore.busy, onClick: () => { modalOpen = false; } },
          { key: 'save', type: 'primary', children: '保存定价', loading: pricingStore.busy, onClick: handleSubmit },
        ]"
      />
    </VuiModalDialog>
  </div>
</template>
