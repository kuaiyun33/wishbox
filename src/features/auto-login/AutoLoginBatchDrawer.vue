<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTextarea as Textarea,
} from "vueui";
import { Alert, Drawer, Message } from "../shared/account-controls";
import { computed, ref, watch } from "vue";
import { useAutoLoginStore } from "../../stores/autoLogin";

const props = defineProps<{ defaultJoinApiPool: boolean }>();
const visible = defineModel<boolean>("visible", { required: true });
const emit = defineEmits<{ started: []; saved: [] }>();

const autoLogin = useAutoLoginStore();
const batchText = ref("");
const saveCredentials = ref(true);
const joinApiPool = ref(props.defaultJoinApiPool);
/** 登录、保存密钥和更改全局提醒设置互斥，避免按旧设置提交。 */
const submitting = ref<"login" | "save" | "reminder" | null>(null);
/** 是否正在提交 */
const busy = computed(() => submitting.value !== null);
const error = ref("");
const notice = ref("");

watch(visible, (open) => {
  if (open) {
    joinApiPool.value = props.defaultJoinApiPool;
    error.value = "";
    notice.value = "";
  }
});

const linePreviewCount = computed(() =>
  batchText.value
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("#")).length,
);

/**
 * 立即保存本机的首次登录提醒偏好，写入失败时保留原值。
 *
 * @param enabled 是否提醒手动更换 2FA
 * @returns 偏好保存完成后结束
 */
async function handleReminderChange(enabled: boolean): Promise<void> {
  if (busy.value) return;
  submitting.value = "reminder";
  try {
    await autoLogin.saveSettings({ remindTwofaOnFirstLogin: enabled });
  } catch (cause) {
    Message.error(`保存 2FA 提醒设置失败：${cause instanceof Error ? cause.message : String(cause)}`);
  } finally {
    submitting.value = null;
  }
}

async function handleSubmit(action: "login" | "save"): Promise<void> {
  if (busy.value || !linePreviewCount.value) return;
  submitting.value = action;
  error.value = "";
  notice.value = "";
  try {
    const saveOnly = action === "save";
    const result = saveOnly
      ? await autoLogin.saveBatch(batchText.value)
      : await autoLogin.startBatch(batchText.value, saveCredentials.value, joinApiPool.value);
    const parts = [saveOnly ? `已加密保存 ${result.saved} 个账号` : `已加入 ${result.queued} 个账号`];
    if (result.duplicates.length) parts.push(`跳过重复 ${result.duplicates.length} 个`);
    if (result.errors.length) parts.push(`无法识别 ${result.errors.length} 行`);
    const summary = parts.join("，");
    if (saveOnly) emit("saved");
    else if (result.queued || !result.errors.length) emit("started");
    if (result.errors.length) {
      notice.value = summary;
      error.value = result.errors
        .slice(0, 3)
        .map((item) => `第 ${item.index + 1} 行：${item.error}`)
        .join("；");
      Message.warning(summary);
    } else {
      batchText.value = "";
      Message.success(summary);
      visible.value = false;
    }
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause);
    Message.error(error.value);
  } finally {
    submitting.value = null;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="批量自动登录"
    :width="'min(640px, 100vw)'"
    :mask-closable="false"
    :closable="!busy"
    :esc-to-close="!busy"
    unmount-on-close
  >
    <div class="al-drawer-body">
      <Alert v-if="error" type="error" closable @close="error = ''">{{ error }}</Alert>
      <Alert v-else-if="notice" type="info" closable @close="notice = ''">{{ notice }}</Alert>

      <Form layout="vertical" :model="{ batchText }">
        <FormItem class="al-batch-field" label="密钥账号串">
          <template #extra>
            <div class="al-drawer-hint">
              <span>每行一个：<code>邮箱----密码----2FA密钥[----接码网址]</code>（3 个以上短横线分隔，<code>#</code> 开头忽略）</span>
              <Tag size="small" color="neutral">{{ linePreviewCount }} 行待解析</Tag>
            </div>
          </template>
          <Textarea
            v-model:value="batchText"
            class="al-batch-input"
            :rows="7"
            placeholder="user1@example.com----password----JBSWY3DPEHPK3PXP----https://mail.example/show/token/user1@example.com&#10;user2@example.com----password----KRSXG5CTMVRXEZLU"
            aria-label="批量密钥账号串输入框"
            :disabled="busy"
            @update:value="error = ''; notice = ''"
          />
        </FormItem>
      </Form>

      <div class="al-toggle-stack">
        <label class="al-toggle-row">
          <div>
            <strong>批量登录时加密保存到本机</strong>
            <small>「只保存信息」始终使用 AES-256-GCM 加密保存，同一邮箱会更新，新账号默认仅手动登录</small>
          </div>
          <Switch v-model:checked="saveCredentials" aria-label="批量登录时加密保存到本机" :disabled="busy" />
        </label>
        <label class="al-toggle-row">
          <div>
            <strong>登录后自动加入 Codex 服务 API 账号池</strong>
            <small>授权成功写入随心百宝账号库后，自动纳入本地 API 网关参与调度</small>
          </div>
          <Switch v-model:checked="joinApiPool" aria-label="登录后自动加入 API 账号池" :disabled="busy" />
        </label>
        <label class="al-toggle-row">
          <div>
            <strong>首次登录成功后提醒更换 2FA</strong>
            <small>每个账号在本机只提醒一次，需前往 ChatGPT 手动更换。此设置对后续批次也生效。</small>
          </div>
          <Switch
            :checked="autoLogin.state.settings.remindTwofaOnFirstLogin"
            aria-label="首次登录成功后提醒更换 2FA"
            :disabled="busy || !autoLogin.loaded"
            @update:checked="handleReminderChange"
          />
        </label>
      </div>

      <p class="al-privacy-note">
        每个账号均在独立的内存无痕窗口内完成登录，不持久化 Cookie；如遇到 Cloudflare 人机验证会置前登录窗口由您手动确认。
      </p>
    </div>

    <template #footer>
      <Button
        type="primary"
        :loading="submitting === 'login'"
        :disabled="busy || !linePreviewCount"
        data-testid="auto-login-start-btn"
        @click="handleSubmit('login')"
      >
        开始批量登录
      </Button>
      <Button :disabled="busy || !batchText" @click="batchText = ''; error = ''; notice = ''">清空</Button>
      <Button :disabled="busy" @click="visible = false">取消</Button>
      <Button
        class="al-batch-save"
        variant="soft"
        tone="brand"
        :loading="submitting === 'save'"
        :disabled="busy || !linePreviewCount"
        data-testid="auto-login-save-only-btn"
        @click="handleSubmit('save')"
      >
        只保存信息
      </Button>
    </template>
  </Drawer>
</template>
