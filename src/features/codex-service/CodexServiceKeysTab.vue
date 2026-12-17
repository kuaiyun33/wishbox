<script setup lang="ts">
import {
  VuiButton as Button,
  VuiCheckbox as Checkbox,
  VuiEmpty as Empty,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputNumber as InputNumber,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiSelect as Select,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTextarea as Textarea,
  VuiTooltip as Tooltip,
} from "vueui";
import { Drawer, Message, Progress } from "../shared/account-controls";
import { KeyRound, Layers } from "@lucide/vue";
import { computed, reactive, ref } from "vue";
import { useAccountsStore } from "../../stores/accounts";
import { useCodexServiceStore } from "../../stores/codexService";
import { confirmAction } from "../../components/app-dialog-state";
import type { NamedAccountPool, ServiceApiKey } from "../../types/codexService";
import {
  extractErrorMessage,
  formatCompactNumber,
  formatDateTimeMs,
  maskSecretKey,
  parseLinesList,
  REASONING_EFFORT_OPTIONS,
} from "./format";

const serviceStore = useCodexServiceStore();
const accountsStore = useAccountsStore();

const busy = ref(false);
const keyVisible = ref(false);

// 新建客户端 Key 对话框
const createKeyModalVisible = ref(false);
const createKeyDraft = reactive({
  label: "",
  poolId: "",
});

// 编辑单个 Key 策略抽屉
const policyDrawerVisible = ref(false);
const editingKey = ref<ServiceApiKey | null>(null);
const policyDraft = reactive({
  label: "",
  inheritAccountPool: true,
  accountPoolId: "",
  accountIds: [] as string[],
  modelPrefix: "",
  allowedModelsText: "",
  excludedModelsText: "",
  maxReasoningEffort: "",
  tokenLimit: 0,
});

// 命名账号池管理抽屉
const poolDrawerVisible = ref(false);
const poolDraft = reactive({
  id: "",
  label: "",
  accountIds: [] as string[],
});

const col = computed(() => serviceStore.state?.collection ?? null);
const allProfiles = computed(() => accountsStore.store?.profiles ?? []);
const memberProfiles = computed(() => {
  const memberIds = new Set(col.value?.accountIds ?? []);
  return allProfiles.value.filter((p) => memberIds.has(p.id));
});

/** 统计范围中仍存在的账号，重复 ID 只计一次。 */
function countExistingProfiles(accountIds: readonly string[]): number {
  const ids = new Set(accountIds);
  return allProfiles.value.filter((profile) => ids.has(profile.id)).length;
}

const poolSelectOptions = computed(() => [
  { value: "", label: "继承全局账号池" },
  ...(col.value?.accountPools ?? []).map((p) => ({
    value: p.id,
    label: `命名池：${p.label}（${countExistingProfiles(p.accountIds)}）`,
  })),
]);

function openCreateKeyModal(): void {
  createKeyDraft.label = "";
  createKeyDraft.poolId = "";
  createKeyModalVisible.value = true;
}

function openKeyPolicyDrawer(apiKey: ServiceApiKey): void {
  editingKey.value = apiKey;
  policyDraft.label = apiKey.label;
  policyDraft.inheritAccountPool = apiKey.inheritAccountPool;
  policyDraft.accountPoolId = apiKey.accountPoolId ?? "";
  policyDraft.accountIds = [...apiKey.accountIds];
  policyDraft.modelPrefix = apiKey.modelPrefix ?? "";
  policyDraft.allowedModelsText = apiKey.allowedModels.join("\n");
  policyDraft.excludedModelsText = apiKey.excludedModels.join("\n");
  policyDraft.maxReasoningEffort = apiKey.maxReasoningEffort ?? "";
  policyDraft.tokenLimit = apiKey.tokenLimit ?? 0;
  policyDrawerVisible.value = true;
}

async function copyKey(key: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(key);
    Message.success("API Key 已复制");
  } catch {
    Message.error("复制失败");
  }
}

async function handleCreateKey(): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.createApiKey(createKeyDraft.label.trim() || null, createKeyDraft.poolId || null);
    createKeyModalVisible.value = false;
    Message.success("客户端 API Key 已创建");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleToggleKey(apiKey: ServiceApiKey, enabled: boolean): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.updateApiKey({ id: apiKey.id, enabled });
    Message.success(enabled ? `已启用「${apiKey.label}」` : `已禁用「${apiKey.label}」`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleRotateKey(apiKey: ServiceApiKey): Promise<void> {
  if (
    !(await confirmAction({
      title: "轮换客户端密钥",
      content: `轮换后「${apiKey.label}」的旧密钥将立即失效，已接入客户端需更新密钥。是否继续？`,
      okText: "确认轮换",
    }))
  ) {
    return;
  }
  busy.value = true;
  try {
    await serviceStore.rotateApiKey(apiKey.id);
    Message.success("密钥已重新生成");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleResetUsage(apiKey: ServiceApiKey): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.resetApiKeyUsage(apiKey.id);
    Message.success(`已清零「${apiKey.label}」的 Token 计数`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleDeleteKey(apiKey: ServiceApiKey): Promise<void> {
  if (
    !(await confirmAction({
      title: "删除客户端 Key",
      content: `确认删除「${apiKey.label}」？使用该密钥的客户端将无法再访问本地网关。`,
      okText: "删除",
      danger: true,
    }))
  ) {
    return;
  }
  busy.value = true;
  try {
    await serviceStore.deleteApiKey(apiKey.id);
    Message.success("客户端 Key 已删除");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleSavePolicy(): Promise<void> {
  if (!editingKey.value) return;
  busy.value = true;
  try {
    await serviceStore.updateApiKey({
      id: editingKey.value.id,
      label: policyDraft.label.trim() || editingKey.value.label,
      inheritAccountPool: policyDraft.accountPoolId ? false : policyDraft.inheritAccountPool,
      accountPoolId: policyDraft.accountPoolId || null,
      accountIds: policyDraft.accountIds,
      modelPrefix: policyDraft.modelPrefix.trim() || null,
      allowedModels: parseLinesList(policyDraft.allowedModelsText),
      excludedModels: parseLinesList(policyDraft.excludedModelsText),
      maxReasoningEffort: policyDraft.maxReasoningEffort || null,
      tokenLimit: policyDraft.tokenLimit > 0 ? Math.round(policyDraft.tokenLimit) : null,
    });
    policyDrawerVisible.value = false;
    Message.success(`「${policyDraft.label || editingKey.value.label}」策略已保存`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function toggleDraftAccount(accountId: string, checked: boolean): void {
  if (checked) {
    if (!policyDraft.accountIds.includes(accountId)) policyDraft.accountIds.push(accountId);
  } else {
    policyDraft.accountIds = policyDraft.accountIds.filter((id) => id !== accountId);
  }
}

async function handleCreatePoolKey(pool: NamedAccountPool): Promise<void> {
  busy.value = true;
  try {
    await serviceStore.createApiKey(`${pool.label} 专用 Key`, pool.id);
    Message.success(`已为「${pool.label}」创建专属 Key`);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function openCreatePool(): void {
  poolDraft.id = "";
  poolDraft.label = "";
  poolDraft.accountIds = [...(col.value?.accountIds ?? [])];
  poolDrawerVisible.value = true;
}

function openEditPool(pool: NamedAccountPool): void {
  poolDraft.id = pool.id;
  poolDraft.label = pool.label;
  poolDraft.accountIds = [...pool.accountIds];
  poolDrawerVisible.value = true;
}

function togglePoolAccount(accountId: string, checked: boolean): void {
  if (checked) {
    if (!poolDraft.accountIds.includes(accountId)) poolDraft.accountIds.push(accountId);
  } else {
    poolDraft.accountIds = poolDraft.accountIds.filter((id) => id !== accountId);
  }
}

async function handleSavePool(): Promise<void> {
  if (!poolDraft.label.trim()) {
    Message.warning("请填写账号池名称");
    return;
  }
  busy.value = true;
  try {
    await serviceStore.saveNamedPool(poolDraft.label.trim(), poolDraft.accountIds, poolDraft.id || null);
    poolDrawerVisible.value = false;
    Message.success("命名账号池已保存");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

async function handleDeletePool(pool: NamedAccountPool): Promise<void> {
  if (
    !(await confirmAction({
      title: "删除命名账号池",
      content: `删除「${pool.label}」后，绑定该账号池的 Key 将自动回退为继承全局账号池。`,
      okText: "删除",
      danger: true,
    }))
  ) {
    return;
  }
  busy.value = true;
  try {
    await serviceStore.deleteNamedPool(pool.id);
    Message.success("命名账号池已删除");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}

function keyScopeSummary(apiKey: ServiceApiKey): string {
  if (apiKey.inheritAccountPool) {
    return `全局账号池（${memberProfiles.value.length}）`;
  }
  if (apiKey.accountPoolId) {
    const pool = col.value?.accountPools.find((p) => p.id === apiKey.accountPoolId);
    if (pool) return `命名池：${pool.label}（${countExistingProfiles(pool.accountIds)}）`;
  }
  return `指定账号（${countExistingProfiles(apiKey.accountIds)}）`;
}
</script>

<template>
  <div class="cs-grid-stack">
    <!-- 客户端 API Key 列表 -->
    <section class="cs-panel">
      <div class="cs-panel__head">
        <div class="cs-panel__title">
          <h2><KeyRound :size="15" /> 客户端 API Key（{{ col?.apiKeys.length ?? 0 }}）</h2>
          <p>独立发放密钥，策略与命名账号池均在抽屉配置。</p>
        </div>
        <div class="cs-panel__actions">
          <Button size="small" variant="soft" tone="neutral" :icon-before="keyVisible ? 'v-eye-off' : 'v-eye'" @click="keyVisible = !keyVisible">
            {{ keyVisible ? "隐藏密钥" : "显示全部" }}
          </Button>
          <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="openCreatePool">
            <template #icon-before><Layers :size="13" /></template>
            新建命名池
          </Button>
          <Button type="primary" size="small" icon-before="v-plus" :disabled="busy" @click="openCreateKeyModal">
            新建 Key
          </Button>
        </div>
      </div>

      <!-- 已有命名账号池紧凑条（仅在存在时显示） -->
      <div v-if="(col?.accountPools.length ?? 0) > 0" class="cs-summary-bar">
        <span class="cs-summary-bar__label"><Layers :size="13" /> 命名账号池</span>
        <div class="cs-plan-list">
          <div v-for="pool in col?.accountPools" :key="pool.id" class="cs-plan-chip">
            <strong>{{ pool.label }}</strong>
            <Tag size="small">{{ countExistingProfiles(pool.accountIds) }} 账号</Tag>
            <Button size="small" variant="text" tone="neutral" icon="v-edit-pencil-outline" aria-label="编辑命名池" @click="openEditPool(pool)" />
            <Button size="small" variant="text" tone="neutral" icon="v-plus" aria-label="为命名池创建 Key" @click="handleCreatePoolKey(pool)" />
            <Button size="small" variant="text" tone="neutral" icon="v-trash" aria-label="删除命名池" @click="handleDeletePool(pool)" />
          </div>
        </div>
      </div>

      <div class="cs-key-list">
        <article v-for="apiKey in col?.apiKeys ?? []" :key="apiKey.id" class="cs-key-card">
          <div class="cs-key-card__head">
            <Tag size="small" :color="apiKey.enabled ? 'green' : 'neutral'">
              {{ apiKey.enabled ? "已启用" : "已禁用" }}
            </Tag>
            <strong>{{ apiKey.label }}</strong>
            <code :title="keyVisible ? apiKey.key : '点击复制完整密钥'">
              {{ maskSecretKey(apiKey.key, keyVisible) }}
            </code>
            <div class="cs-panel__actions">
              <Tooltip content="复制密钥">
                <Button size="small" icon="v-copy" aria-label="复制密钥" @click="copyKey(apiKey.key)" />
              </Tooltip>
              <Tooltip :content="apiKey.enabled ? '禁用 Key' : '启用 Key'">
                <Switch :checked="apiKey.enabled" :disabled="busy" @change="val => handleToggleKey(apiKey, val)" />
              </Tooltip>
              <Tooltip content="轮换密钥">
                <Button size="small" icon="v-refresh-cw" aria-label="轮换密钥" :disabled="busy" @click="handleRotateKey(apiKey)" />
              </Tooltip>
              <Button size="small" variant="soft" tone="neutral" @click="openKeyPolicyDrawer(apiKey)">
                配置策略
              </Button>
              <Tooltip content="删除 Key">
                <Button
                  size="small"
                  variant="soft"
                  tone="neutral"
                  icon="v-trash"
                  aria-label="删除 Key"
                  :disabled="busy || (col?.apiKeys.length ?? 0) <= 1"
                  @click="handleDeleteKey(apiKey)"
                />
              </Tooltip>
            </div>
          </div>

          <div class="cs-key-card__meta">
            <span>路由范围：<strong>{{ keyScopeSummary(apiKey) }}</strong></span>
            <span>模型前缀：<strong>{{ apiKey.modelPrefix || "无" }}</strong></span>
            <span>思考上限：<strong>{{ apiKey.maxReasoningEffort || "不限" }}</strong></span>
            <span>
              Token 用量：
              <strong>
                {{ formatCompactNumber(apiKey.tokenUsed) }}
                {{ apiKey.tokenLimit ? `/ ${formatCompactNumber(apiKey.tokenLimit)}` : "/ 不限" }}
              </strong>
            </span>
            <span>最近使用：<strong>{{ formatDateTimeMs(apiKey.lastUsedAt) }}</strong></span>
            <Button v-if="apiKey.tokenUsed > 0" size="small" variant="text" tone="neutral" @click="handleResetUsage(apiKey)">
              清零计数
            </Button>
          </div>

          <Progress
            v-if="apiKey.tokenLimit && apiKey.tokenLimit > 0"
            size="small"
            :percent="Math.min(1, apiKey.tokenUsed / apiKey.tokenLimit)"
            :show-text="false"
            :color="apiKey.tokenUsed >= apiKey.tokenLimit ? 'var(--app-danger)' : 'var(--app-accent)'"
          />
        </article>
      </div>
    </section>

    <!-- 新建客户端 Key 对话框 -->
    <VuiModalDialog
      :open="createKeyModalVisible"
      aria-label="新建客户端 API Key"
      aria-modal="true"
      width="460px"
      @update:open="val => createKeyModalVisible = val"
    >
      <VuiModalHeader title="新建客户端 API Key" />
      <VuiModalBody>
        <Form layout="vertical" :model="createKeyDraft">
          <FormItem label="Key 名称（可选）">
            <Input v-model:value="createKeyDraft.label" placeholder="例如：Claude Code 专用、日常开发" clearable />
          </FormItem>
          <FormItem label="绑定账号池">
            <Select v-model:value="createKeyDraft.poolId" :options="poolSelectOptions" />
          </FormItem>
        </Form>
        <p class="cs-hint">创建完成后可点击「配置策略」进一步设置模型白名单、前缀与 Token 配额。</p>
      </VuiModalBody>
      <VuiModalFooter
        :btns="[
          { key: 'cancel', children: '取消', onClick: () => { createKeyModalVisible = false; } },
          { key: 'create', type: 'primary', children: '创建 Key', loading: busy, onClick: handleCreateKey },
        ]"
      />
    </VuiModalDialog>

    <!-- 单 Key 策略编辑抽屉 -->
    <Drawer
      v-model:visible="policyDrawerVisible"
      :title="`客户端 Key 策略 · ${editingKey?.label || ''}`"
      :width="'min(540px, 100vw)'"
      :mask-closable="false"
      unmount-on-close
    >
      <Form layout="vertical" :model="policyDraft">
        <div class="cs-form-grid-two">
          <FormItem label="Key 名称">
            <Input v-model:value="policyDraft.label" />
          </FormItem>
          <FormItem label="模型前缀（可选，如 team/）">
            <Input v-model:value="policyDraft.modelPrefix" placeholder="留空不加前缀" clearable />
          </FormItem>
          <FormItem label="最大思考强度上限">
            <Select v-model:value="policyDraft.maxReasoningEffort" :options="REASONING_EFFORT_OPTIONS" />
          </FormItem>
          <FormItem label="Token 上限（0 表示不限制）">
            <InputNumber v-model:value="policyDraft.tokenLimit" :min="0" :step="100000" />
          </FormItem>
        </div>

        <FormItem label="绑定命名账号池">
          <Select v-model:value="policyDraft.accountPoolId" :options="poolSelectOptions" />
        </FormItem>

        <div v-if="!policyDraft.accountPoolId" class="cs-switch-list" style="margin-bottom: 12px;">
          <label class="cs-switch-row">
            <div>
              <strong>继承全局账号池</strong>
              <small>关闭后可为该 Key 精确勾选独立可用账号</small>
            </div>
            <Switch v-model:checked="policyDraft.inheritAccountPool" />
          </label>
        </div>

        <FormItem v-if="!policyDraft.accountPoolId && !policyDraft.inheritAccountPool" label="指定可用账号" :content-flex="false">
          <div class="cs-grid-stack">
            <Checkbox
              v-for="p in memberProfiles"
              :key="p.id"
              :value="p.id"
              :label="p.alias"
              :checked="policyDraft.accountIds.includes(p.id)"
              @change="checked => toggleDraftAccount(p.id, checked)"
            />
            <span v-if="!memberProfiles.length" class="cs-hint">请先向全局账号池添加成员</span>
          </div>
        </FormItem>

        <FormItem label="允许访问的模型（每行一个，支持 * 通配，留空全部允许）">
          <Textarea v-model:value="policyDraft.allowedModelsText" :rows="3" placeholder="例如：gpt-5*" />
        </FormItem>
        <FormItem label="禁止访问的模型（每行一个，支持 * 通配）">
          <Textarea v-model:value="policyDraft.excludedModelsText" :rows="3" placeholder="例如：o3" />
        </FormItem>
      </Form>

      <template #footer>
        <Button type="primary" :loading="busy" @click="handleSavePolicy">保存策略</Button>
        <Button @click="policyDrawerVisible = false">取消</Button>
      </template>
    </Drawer>

    <!-- 命名账号池抽屉 -->
    <Drawer
      v-model:visible="poolDrawerVisible"
      :title="poolDraft.id ? '编辑命名账号池' : '新建命名账号池'"
      :width="'min(520px, 100vw)'"
      :mask-closable="false"
      unmount-on-close
    >
      <Form layout="vertical" :model="poolDraft">
        <FormItem label="账号池名称">
          <Input v-model:value="poolDraft.label" placeholder="例如：主力 Pro 组" />
        </FormItem>
        <FormItem label="选择账号成员" :content-flex="false">
          <Empty v-if="!allProfiles.length" description="请先在 Codex 账号页添加账号" />
          <div v-else class="cs-grid-stack">
            <Checkbox
              v-for="p in allProfiles"
              :key="p.id"
              :value="p.id"
              :label="`${p.alias}（${p.summary.email || p.apiConfig?.baseUrl || '未识别'}）`"
              :checked="poolDraft.accountIds.includes(p.id)"
              @change="checked => togglePoolAccount(p.id, checked)"
            />
          </div>
        </FormItem>
      </Form>
      <template #footer>
        <Button type="primary" :loading="busy" @click="handleSavePool">保存账号池</Button>
        <Button @click="poolDrawerVisible = false">取消</Button>
      </template>
    </Drawer>
  </div>
</template>
