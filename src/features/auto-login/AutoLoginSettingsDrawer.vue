<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInputNumber as InputNumber,
  VuiSwitch as Switch,
} from "vueui";
import { Alert, Drawer, Message } from "../shared/account-controls";
import { FolderOpen } from "@lucide/vue";
import { reactive, ref, watch } from "vue";
import { DEFAULT_AUTO_LOGIN_SETTINGS, useAutoLoginStore } from "../../stores/autoLogin";
import type { AutoLoginSettings } from "../../types/autoLogin";

const visible = defineModel<boolean>("visible", { required: true });

const autoLogin = useAutoLoginStore();
const draft = reactive<AutoLoginSettings>({ ...DEFAULT_AUTO_LOGIN_SETTINGS });
const busy = ref(false);
const error = ref("");

watch(
  visible,
  (open) => {
    if (open) {
      Object.assign(draft, autoLogin.state.settings);
      error.value = "";
    }
  },
  { immediate: true },
);

async function handleSave(): Promise<void> {
  busy.value = true;
  error.value = "";
  try {
    await autoLogin.saveSettings({
      autoReauth: draft.autoReauth,
      concurrency: Number(draft.concurrency),
      cooldownMinutes: Number(draft.cooldownMinutes),
      retryLimit: Number(draft.retryLimit),
      joinApiPool: draft.joinApiPool,
    });
    Message.success("自动登录与重授权设置已保存");
    visible.value = false;
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause);
  } finally {
    busy.value = false;
  }
}

async function handleOpenScreenshotsDir(): Promise<void> {
  try {
    await autoLogin.openScreenshotsDir();
  } catch (cause) {
    Message.error(cause instanceof Error ? cause.message : String(cause));
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="自动登录与重授权设置"
    :width="'min(560px, 100vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <div class="al-drawer-body">
      <Alert v-if="error" type="error" closable @close="error = ''">{{ error }}</Alert>
      <Alert v-if="autoLogin.state.running" type="info">
        当前有任务运行中，请等待完成或取消全部任务后再修改策略参数。
      </Alert>

      <Form layout="vertical" :model="draft">
        <div class="al-toggle-stack">
          <label class="al-toggle-row">
            <div>
              <strong>开启后台自动重授权</strong>
              <small>每 30 秒扫描明确授权失效的 OAuth 账号并自动重登；额度查询 401 不触发循环重登</small>
            </div>
            <Switch
              v-model:checked="draft.autoReauth"
              aria-label="开启后台自动重授权"
              :disabled="busy || autoLogin.state.running"
            />
          </label>

          <label class="al-toggle-row">
            <div>
              <strong>批量登录默认加入 API 账号池</strong>
              <small>打开批量登录抽屉时默认开启“登录后自动加入 Codex 服务 API 账号池”</small>
            </div>
            <Switch
              v-model:checked="draft.joinApiPool"
              aria-label="批量登录默认加入 API 账号池"
              :disabled="busy || autoLogin.state.running"
            />
          </label>
        </div>

        <div class="al-settings-grid">
          <FormItem label="并发窗口数（1–5）">
            <InputNumber
              v-model:value="draft.concurrency"
              :min="1"
              :max="5"
              :disabled="busy || autoLogin.state.running"
            />
          </FormItem>
          <FormItem label="失败重试间隔（分钟）">
            <InputNumber
              v-model:value="draft.cooldownMinutes"
              :min="5"
              :max="1440"
              :disabled="busy || autoLogin.state.running"
            />
          </FormItem>
          <FormItem label="最大连续失败次数">
            <InputNumber
              v-model:value="draft.retryLimit"
              :min="1"
              :max="10"
              :disabled="busy || autoLogin.state.running"
            />
          </FormItem>
        </div>
      </Form>

      <p class="al-privacy-note">
        密码与 2FA 密钥均以本机 AES-256-GCM 加密保存在随心百宝本地 SQLite 中；检测到账号封禁或停用时会自动停用该密钥串并发送系统通知。登录失败时会自动保存脱敏错误现场截图（保留最近 50 张 / 14 天）供排查。
      </p>

      <div class="al-settings-tools">
        <Button size="small" variant="soft" tone="neutral" @click="handleOpenScreenshotsDir">
          <template #icon-before><FolderOpen :size="13" /></template>
          打开错误截图目录
        </Button>
      </div>
    </div>

    <template #footer>
      <Button
        type="primary"
        :loading="busy"
        :disabled="busy || autoLogin.state.running"
        data-testid="auto-login-save-settings-btn"
        @click="handleSave"
      >
        保存设置
      </Button>
      <Button :disabled="busy" @click="visible = false">取消</Button>
    </template>
  </Drawer>
</template>
