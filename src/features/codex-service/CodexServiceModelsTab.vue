<script setup lang="ts">
import {
  VuiButton as Button,
  VuiEmpty as Empty,
  VuiInput as Input,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
} from "vueui";
import { Message } from "../shared/account-controls";
import { BadgeDollarSign, Copy, RefreshCw, Search, Wand2 } from "@lucide/vue";
import { computed, onMounted, ref } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import { useModelPricingStore } from "../../stores/modelPricing";
import { describePricingSync, extractPricingError } from "../../types/modelPricing";
import ModelPricingDrawer from "../pricing/ModelPricingDrawer.vue";
import CodexServiceModelRulesDrawer from "./CodexServiceModelRulesDrawer.vue";
import { extractErrorMessage } from "./format";

const store = useCodexServiceStore();
const pricingStore = useModelPricingStore();
const search = ref("");
const rulesDrawerVisible = ref(false);
const pricingDrawerVisible = ref(false);

const col = computed(() => store.state?.collection ?? null);
const modelIds = computed(() => store.state?.modelIds ?? []);

const aliasSourceMap = computed(() => {
  const map = new Map<string, string>();
  for (const rule of col.value?.modelAliases ?? []) {
    map.set(rule.alias.toLowerCase(), rule.sourceModel);
  }
  return map;
});

const filteredModels = computed(() => {
  const q = search.value.trim().toLowerCase();
  const list = modelIds.value.map((id) => {
    const source = aliasSourceMap.value.get(id.toLowerCase()) ?? null;
    const pricing = pricingStore.resolveModel(id) ?? (source ? pricingStore.resolveModel(source) : null);
    return { id, source, pricing };
  });
  if (!q) return list;
  return list.filter(
    (item) => item.id.toLowerCase().includes(q) || (item.source && item.source.toLowerCase().includes(q)),
  );
});

async function copyModel(id: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(id);
    Message.success(`已复制模型 ID：${id}`);
  } catch {
    Message.error("复制失败");
  }
}

/** 手动刷新参与服务的 OAuth 账号模型。 */
async function handleRefreshModels(): Promise<void> {
  try {
    const { updatedAccounts, failedAccounts, firstError } = await store.refreshModels();
    if (failedAccounts > 0) {
      const detail = firstError ? `（${firstError}）` : "";
      Message.warning(`已刷新 ${updatedAccounts} 个账号，${failedAccounts} 个账号刷新失败${detail}`);
    } else if (updatedAccounts > 0) {
      Message.success(`已刷新 ${updatedAccounts} 个账号的模型目录`);
    } else {
      Message.info("当前没有可刷新的 OAuth 账号");
    }
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  }
}

/** 更新模型价格目录。 */
async function handleSyncCatalog(): Promise<void> {
  try {
    const result = await pricingStore.syncCatalog();
    await store.reload(true);
    Message.success(describePricingSync(result));
  } catch (cause) {
    Message.error(extractPricingError(cause, "更新模型价目失败"));
  }
}

onMounted(() => {
  pricingStore.ensureLoaded();
});
</script>

<template>
  <div class="cs-grid-stack">
    <section class="cs-panel">
      <div class="cs-model-toolbar">
        <div class="cs-model-search">
          <Input v-model:value="search" placeholder="筛选模型" aria-label="筛选模型 ID 或别名来源" clearable>
            <template #prefix><Search :size="14" /></template>
          </Input>
        </div>
        <Tooltip content="从账号上游立即获取模型。应用运行时每 30 分钟自动刷新。">
          <Button
            variant="soft"
            tone="neutral"
            :loading="store.refreshingModels"
            @click="handleRefreshModels"
          >
            <template #icon-before><RefreshCw :size="13" /></template>
            刷新模型
          </Button>
        </Tooltip>
        <Button variant="soft" tone="neutral" @click="rulesDrawerVisible = true">
          <template #icon-before><Wand2 :size="13" /></template>
          别名与过滤
          <template v-if="(col?.modelAliases.length ?? 0) + (col?.excludedModels.length ?? 0) > 0">
            （{{ (col?.modelAliases.length ?? 0) + (col?.excludedModels.length ?? 0) }}）
          </template>
        </Button>
        <Tooltip content="从 models.dev 一键更新官方单价，自定义价格不会被覆盖">
          <Button
            variant="soft"
            tone="neutral"
            :loading="pricingStore.syncing"
            @click="handleSyncCatalog"
          >
            <template #icon-before><RefreshCw :size="13" /></template>
            更新价目
          </Button>
        </Tooltip>
        <Button type="primary" @click="pricingDrawerVisible = true">
          <template #icon-before><BadgeDollarSign :size="14" /></template>
          模型单价表
        </Button>
      </div>

      <Empty
        v-if="!filteredModels.length"
        :description="search.trim() ? '没有匹配的对外模型' : store.refreshingModels ? '正在获取账号模型' : '暂无对外模型，可点击「刷新模型」重新获取'"
      />
      <div v-else class="cs-model-grid">
        <button
          v-for="item in filteredModels"
          :key="item.id"
          type="button"
          class="cs-model-card"
          @click="copyModel(item.id)"
        >
          <div class="cs-model-card__head">
            <strong :title="item.id">{{ item.id }}</strong>
            <Copy :size="13" class="cs-model-card__copy" />
          </div>
          <div class="cs-model-card__meta">
            <Tag v-if="item.source" size="small" color="blue">别名 ← {{ item.source }}</Tag>
            <Tooltip
              v-if="item.pricing"
              :content="`命中 ${item.pricing.modelId}（${item.pricing.builtin ? '官方' : '自定义'}）· 缓存命中 $${item.pricing.cacheReadCostPerMillion} · 缓存创建 $${item.pricing.cacheCreationCostPerMillion} / 1M`"
            >
              <span class="cs-hint">
                入 ${{ item.pricing.inputCostPerMillion }} · 出 ${{ item.pricing.outputCostPerMillion }} / 1M
              </span>
            </Tooltip>
            <span v-else class="cs-hint">未配置单价</span>
          </div>
        </button>
      </div>
    </section>

    <!-- 模型别名与过滤规则抽屉 -->
    <CodexServiceModelRulesDrawer v-model:visible="rulesDrawerVisible" />

    <!-- 全系统统一模型单价表抽屉（与系统设置、Codex 账号及 Antigravity 共用） -->
    <ModelPricingDrawer v-model:visible="pricingDrawerVisible" show-reprice-codex />
  </div>
</template>
