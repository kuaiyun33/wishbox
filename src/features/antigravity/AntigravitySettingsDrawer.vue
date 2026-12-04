<script setup lang="ts">
import { VuiButton as Button, VuiForm as Form, VuiFormItem as FormItem, VuiInput as Input, VuiInputPassword as InputPassword, VuiInputNumber as InputNumber, VuiSpace as Space, VuiSwitch as Switch, VuiTag as Tag } from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { FolderOpen, RefreshCw, Sparkles } from "@lucide/vue";
import { computed, reactive, ref, watch } from "vue";
import { useAntigravityStore } from "../../stores/antigravity";
import type { AntigravityOAuthStatus } from "../../types/antigravity";
import {
  extractErrorMessage,
  formatNextAutoRefresh,
  formatUnixSecondsDetailed,
} from "./format";

const visible = defineModel<boolean>("visible", { required: true });
const store = useAntigravityStore();

const draft = reactive({
  autoRefreshEnabled: true,
  autoRefreshIntervalMins: 15,
  autoSyncUsage: false,
  restartAppOnSwitch: true,
  confirmBeforeSwitch: true,
  lowQuotaThreshold: 20,
});

const clientId = ref("");
const clientSecret = ref("");
const oauthSource = ref<AntigravityOAuthStatus | "checking" | "unavailable">("checking");
const oauthBusy = ref(false);

async function updateOAuthClient(clear: boolean): Promise<void> {
  oauthBusy.value = true;
  try {
    if (clear) await invoke("antigravity_clear_oauth_client");
    else await invoke("antigravity_set_oauth_client", {
      clientId: clientId.value.trim(), clientSecret: clientSecret.value.trim(),
    });
    clientId.value = "";
    clientSecret.value = "";
    oauthSource.value = await invoke<AntigravityOAuthStatus>("antigravity_oauth_status");
    Message.success(clear ? "已移除保存的客户端" : "已保存到系统钥匙串");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  } finally {
    oauthBusy.value = false;
  }
}

const intervalPresets = [5, 15, 30, 60];

watch(
  visible,
  (open, _previous, onCleanup) => {
    oauthSource.value = "checking";
    if (open) {
      let active = true;
      onCleanup(() => { active = false; });
      void invoke<AntigravityOAuthStatus>("antigravity_oauth_status").then(value => {
        if (active) oauthSource.value = value;
      }, () => {
        if (active) oauthSource.value = "unavailable";
      });
      const s = store.settings;
      draft.autoRefreshEnabled = s.autoRefreshEnabled;
      draft.autoRefreshIntervalMins = s.autoRefreshIntervalMins;
      draft.autoSyncUsage = s.autoSyncUsage;
      draft.restartAppOnSwitch = s.restartAppOnSwitch;
      draft.confirmBeforeSwitch = s.confirmBeforeSwitch;
      draft.lowQuotaThreshold = s.lowQuotaThreshold;
    } else {
      clientId.value = "";
      clientSecret.value = "";
    }
  },
  { immediate: true },
);

const nextAutoText = computed(() =>
  formatNextAutoRefresh(store.nextAutoRefreshAt, store.nowMs),
);

const lastAutoText = computed(() =>
  store.lastAutoRefreshAt
    ? formatUnixSecondsDetailed(store.lastAutoRefreshAt, store.nowMs)
    : "尚未执行",
);

async function handleSave(): Promise<void> {
  try {
    await store.saveSettings({
      autoRefreshEnabled: draft.autoRefreshEnabled,
      autoRefreshIntervalMins: Math.max(1, Math.min(1440, Number(draft.autoRefreshIntervalMins) || 15)),
      autoSyncUsage: draft.autoSyncUsage,
      restartAppOnSwitch: draft.restartAppOnSwitch,
      confirmBeforeSwitch: draft.confirmBeforeSwitch,
      lowQuotaThreshold: Math.max(5, Math.min(80, Number(draft.lowQuotaThreshold) || 20)),
    });
    Message.success("Antigravity 设置已保存");
    visible.value = false;
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleProbeNow(): Promise<void> {
  try {
    const stats = await store.refreshAllQuotas();
    if (stats.failed === 0) {
      Message.success(`已刷新 ${stats.success} 个账号的配额`);
    } else {
      Message.warning(`刷新完成：成功 ${stats.success} 个，失败 ${stats.failed} 个`);
    }
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleOpenDir(target: "accounts" | "usage"): Promise<void> {
  try {
    await store.openDataDir(target);
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="Antigravity 账号设置"
    :width="'min(560px, 95vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <div class="ag-settings">
      <Form layout="vertical" :model="draft">
        <!-- 自动刷新区块 -->
        <div class="ag-settings-card">
          <div class="ag-settings-card__head">
            <h4>后台定时自动刷新</h4>
            <Tag :color="store.settings.autoRefreshEnabled ? 'green' : 'gray'" size="small">
              {{ store.settings.autoRefreshEnabled ? "运行中" : "已关闭" }}
            </Tag>
          </div>

          <div class="ag-settings-grid">
            <FormItem label="启用定时自动刷新配额">
              <Switch v-model:checked="draft.autoRefreshEnabled" />
            </FormItem>
            <FormItem label="刷新间隔（分钟，默认 15）">
              <InputNumber
                v-model:value="draft.autoRefreshIntervalMins"
                :min="1"
                :max="1440"
                :disabled="!draft.autoRefreshEnabled"
              />
            </FormItem>
          </div>

          <div class="ag-preset-row">
            <span class="ag-muted-xs">快捷间隔：</span>
            <button
              v-for="mins in intervalPresets"
              :key="mins"
              type="button"
              class="ag-preset-chip"
              :class="{ 'is-active': draft.autoRefreshIntervalMins === mins }"
              :disabled="!draft.autoRefreshEnabled"
              @click="draft.autoRefreshIntervalMins = mins"
            >
              {{ mins }} 分钟
            </button>
          </div>

          <FormItem label="自动刷新时同步增量扫描本地会话用量" class="ag-settings-inline-item">
            <Switch v-model:checked="draft.autoSyncUsage" :disabled="!draft.autoRefreshEnabled" />
          </FormItem>

          <div class="ag-settings-status">
            <span>上次自动刷新：{{ lastAutoText }}</span>
            <span v-if="store.settings.autoRefreshEnabled && nextAutoText">
              下次计划：{{ nextAutoText }}
            </span>
          </div>
        </div>

        <!-- 切号与预警区块 -->
        <div class="ag-settings-card">
          <div class="ag-settings-card__head">
            <h4>切号行为与配额预警</h4>
          </div>

          <div class="ag-settings-grid">
            <FormItem label="一键切号时自动重启客户端">
              <Switch v-model:checked="draft.restartAppOnSwitch" />
            </FormItem>
            <FormItem label="切号前弹窗二次确认">
              <Switch v-model:checked="draft.confirmBeforeSwitch" />
            </FormItem>
          </div>

          <FormItem label="低配额预警阈值（%）">
            <InputNumber
              v-model:value="draft.lowQuotaThreshold"
              :min="5"
              :max="80"
              style="width: 160px"
            />
          </FormItem>
          <p class="ag-muted-xs">
            剩余额度低于或等于该阈值时，进度条将以警示色高亮，并可通过工具栏「低配额预警」快速筛出。
          </p>
        </div>

        <div class="ag-settings-card">
          <div class="ag-settings-card__head">
            <h4>Google 登录（高级）</h4>
            <Tag size="small" :color="oauthSource === 'managed' || oauthSource === 'custom' ? 'green' : 'gray'">
              {{ oauthSource === 'managed' ? "发布方已配置" : oauthSource === 'custom' ? "本机已配置" : oauthSource === 'checking' ? "正在检查" : oauthSource === 'unavailable' ? "暂时无法读取" : "未启用" }}
            </Tag>
          </div>
          <p class="ag-muted-xs">发布方已配置时无需填写。这里仅供自建部署保存自有客户端，密钥保存在本机钥匙串，不随账号导出。</p>
          <template v-if="oauthSource === 'custom' || oauthSource === 'unconfigured'">
            <FormItem label="客户端 ID"><Input v-model:value="clientId" auto-complete="off" /></FormItem>
            <FormItem label="客户端密钥"><InputPassword v-model:value="clientSecret" :max-length="256" :show-generate="false" /></FormItem>
            <Space wrap>
              <Button :loading="oauthBusy" :disabled="!clientId.trim() || !clientSecret.trim()" @click="updateOAuthClient(false)">保存 OAuth 客户端</Button>
              <Button v-if="oauthSource === 'custom'" variant="text" tone="error" :disabled="oauthBusy" @click="updateOAuthClient(true)">移除本机保存的客户端</Button>
            </Space>
          </template>
        </div>

        <!-- 数据目录与快捷维护 -->
        <div class="ag-settings-card">
          <div class="ag-settings-card__head">
            <h4>存储目录与维护</h4>
          </div>
          <p v-if="store.dataDir" class="ag-settings-path">{{ store.dataDir }}</p>
          <Space wrap>
            <Button
              variant="soft" tone="neutral"
              :loading="store.refreshingAll"
              @click="handleProbeNow"
            >
              <template #icon-before><RefreshCw :size="14" /></template>
              立即探测全部配额
            </Button>
            <Button variant="soft" tone="neutral" @click="handleOpenDir('accounts')">
              <template #icon-before><FolderOpen :size="14" /></template>
              打开账号目录
            </Button>
            <Button variant="soft" tone="neutral" @click="handleOpenDir('usage')">
              <template #icon-before><Sparkles :size="14" /></template>
              打开会话数据目录
            </Button>
          </Space>
        </div>
      </Form>
    </div>
    <template #footer>
      <Button type="primary" :loading="store.savingSettings" @click="handleSave">保存设置</Button>
    </template>
  </Drawer>
</template>
