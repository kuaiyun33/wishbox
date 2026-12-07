<script setup lang="ts">
import { VuiButton as Button, VuiSpace as Space, VuiSwitch as Switch, VuiTag as Tag } from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { BadgeDollarSign, FolderOpen, RotateCcw, Sparkles } from "@lucide/vue";
import { computed, watch } from "vue";
import { useAntigravityStore } from "../../stores/antigravity";
import { useModelPricingStore } from "../../stores/modelPricing";
import { formatPricingSyncedAt } from "../../types/modelPricing";
import {
  extractErrorMessage,
  formatFullNumber,
  formatIsoShort,
} from "./format";

const visible = defineModel<boolean>("visible", { required: true });
const emit = defineEmits<{
  openPricing: [];
}>();
const store = useAntigravityStore();
const pricingStore = useModelPricingStore();

watch(visible, (open) => {
  if (open) pricingStore.ensureLoaded();
});

const settings = computed(() => store.usageBundle?.settings ?? null);
const scan = computed(() => store.usageBundle?.summary.scan ?? null);
const kpi = computed(() => store.usageBundle?.summary.kpi ?? null);

async function handlePickDataDir(): Promise<void> {
  try {
    const picked = await openDialog({
      directory: true,
      multiple: false,
      title: "选择 Antigravity 数据目录（通常为 ~/.gemini/antigravity）",
      defaultPath: settings.value?.effectiveDataDir,
    });
    if (typeof picked === "string" && picked.trim()) {
      await store.setUsageDataDir(picked.trim());
      Message.success("已切换数据目录并完成扫描");
    }
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleResetDataDir(): Promise<void> {
  try {
    await store.setUsageDataDir(null);
    Message.success("已恢复默认数据目录");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleOpenDataDir(): Promise<void> {
  try {
    await store.openDataDir("usage");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleToggleRehydrate(value: string | number | boolean): Promise<void> {
  try {
    const status = await store.toggleRehydrate(Boolean(value));
    Message.success(status.enabled ? "已启用压缩后上下文恢复钩子" : "已关闭上下文恢复钩子");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleRebuild(): Promise<void> {
  try {
    await store.syncUsage(true);
    Message.success("全量重扫完成");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="会话用量设置与扫描信息"
    :width="'min(540px, 95vw)'"
    :footer="false"
    unmount-on-close
  >
    <div class="agu-settings-drawer">
      <!-- 数据目录 -->
      <section class="ag-settings-card">
        <div class="ag-settings-card__head">
          <h4>本地数据目录</h4>
          <Tag
            v-if="scan"
            size="small"
            :color="scan.dataDirExists ? 'green' : 'orange'"
          >
            {{ scan.dataDirExists ? "目录有效" : "目录不存在" }}
          </Tag>
        </div>
        <p class="ag-settings-path">
          {{ settings?.effectiveDataDir || "~/.gemini/antigravity" }}
        </p>
        <p class="ag-muted-xs">
          以严格只读方式解析 SQLite steps/gen_metadata（WAL 感知）、RPC 缓存与 transcript.jsonl，绝不修改原会话数据。
        </p>
        <Space wrap>
          <Button type="primary" size="small" @click="handlePickDataDir">
            切换目录
          </Button>
          <Button
            v-if="settings?.isCustomDataDir"
            variant="soft" tone="neutral"
            size="small"
            @click="handleResetDataDir"
          >
            恢复默认
          </Button>
          <Button variant="soft" tone="neutral" size="small" @click="handleOpenDataDir">
            <template #icon-before><FolderOpen :size="13" /></template>
            在访达中打开
          </Button>
        </Space>
      </section>

      <!-- 上下文压缩恢复钩子 -->
      <section v-if="settings" class="ag-settings-card">
        <div class="ag-settings-card__head">
          <h4><Sparkles :size="14" style="vertical-align: -2px; margin-right: 4px" />压缩后上下文恢复钩子</h4>
          <Switch
            size="small"
            :checked="settings.rehydrate.enabled"
            :loading="store.rehydrateUpdating"
            @change="handleToggleRehydrate"
          />
        </div>
        <p class="ag-muted-xs">
          在长会话触发上下文压缩（Checkpoint）后，自动通过 PreInvocation Hook 注入最近对话的关键上下文，降低压缩后失忆。
        </p>
        <div class="agu-settings-kv">
          <span>Python 环境</span>
          <strong>
            {{
              settings.rehydrate.pythonAvailable
                ? settings.rehydrate.pythonVersion || settings.rehydrate.pythonCommand || "已就绪"
                : "未检测到 Python 3"
            }}
          </strong>
        </div>
        <div class="agu-settings-kv">
          <span>Hook 配置</span>
          <code>{{ settings.rehydrate.hooksConfigPath }}</code>
        </div>
      </section>

      <!-- 最近一次扫描详情 -->
      <section v-if="scan && kpi" class="ag-settings-card">
        <div class="ag-settings-card__head">
          <h4>扫描与缓存状态</h4>
          <Button
            size="small"
            variant="soft" tone="neutral"
            :loading="store.usageSyncing"
            @click="handleRebuild"
          >
            <template #icon-before><RotateCcw :size="12" /></template>
            全量重扫
          </Button>
        </div>

        <div class="agu-scan-grid">
          <div class="agu-scan-item">
            <span>SQLite DB</span>
            <strong>{{ scan.totalDbFiles }}</strong>
          </div>
          <div class="agu-scan-item">
            <span>会话 / 响应</span>
            <strong>{{ kpi.totalConversations }} / {{ formatFullNumber(kpi.totalTurns) }}</strong>
          </div>
          <div class="agu-scan-item">
            <span>缓存命中 / 新增</span>
            <strong>{{ scan.cacheHits }} / {{ scan.cacheMisses }}</strong>
          </div>
          <div class="agu-scan-item">
            <span>耗时 / 同步时刻</span>
            <strong>{{ scan.scanDurationMs }} ms · {{ formatIsoShort(scan.scannedAt) }}</strong>
          </div>
        </div>

        <p class="ag-muted-xs">
          统计口径：精确总计 = Input + Thinking + Output + Cache Read + Cache Write；Output 已严格剔除 Thinking 避免重复计费；缺失 API 遥测的估算 Token 与精确统计完全分离。
        </p>
      </section>

      <!-- 全局模型单价表 -->
      <section class="ag-settings-card">
        <div class="ag-settings-card__head">
          <h4><BadgeDollarSign :size="14" style="vertical-align: -2px; margin-right: 4px" />全系统模型单价表</h4>
          <Button size="small" variant="soft" tone="neutral" @click="emit('openPricing')">
            管理单价
          </Button>
        </div>
        <p class="ag-muted-xs">
          API 等效参考费与缓存节省金额直接引用全系统统一模型单价表（支持从 models.dev / LiteLLM 一键拉取官方单价及自定义增改删），改动后即刻生效，无需重扫本地数据库。
        </p>
        <div class="agu-settings-kv">
          <span>当前价目</span>
          <strong>共 {{ pricingStore.items.length }} 条（自定义 {{ pricingStore.customCount }} 条）</strong>
        </div>
        <div class="agu-settings-kv">
          <span>上次同步</span>
          <strong>
            {{ formatPricingSyncedAt(pricingStore.lastSyncedAtMs) }}
            <template v-if="pricingStore.lastSyncSource">（{{ pricingStore.lastSyncSource }}）</template>
          </strong>
        </div>
      </section>
    </div>
  </Drawer>
</template>
