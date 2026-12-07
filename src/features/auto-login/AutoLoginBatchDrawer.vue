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
const emit = defineEmits<{ started: [] }>();

const autoLogin = useAutoLoginStore();
const batchText = ref("");
const saveCredentials = ref(true);
const joinApiPool = ref(props.defaultJoinApiPool);
const busy = ref(false);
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

async function handleSubmit(): Promise<void> {
  const value = batchText.value.trim();
  if (!value) {
    error.value = "请粘贴至少一行密钥账号串";
    return;
  }
  busy.value = true;
  error.value = "";
  notice.value = "";
  try {
    const result = await autoLogin.startBatch(value, saveCredentials.value, joinApiPool.value);
    const parts = [`已加入 ${result.queued} 个账号`];
    if (result.duplicates.length) parts.push(`跳过重复 ${result.duplicates.length} 个`);
    if (result.errors.length) parts.push(`无法识别 ${result.errors.length} 行`);
    const summary = parts.join("，");
    if (result.errors.length) {
      notice.value = summary;
      error.value = result.errors
        .slice(0, 3)
        .map((item) => `第 ${item.index + 1} 行：${item.error}`)
        .join("；");
      Message.warning(summary);
      if (result.queued > 0) emit("started");
    } else {
      batchText.value = "";
      Message.success(summary);
      emit("started");
      visible.value = false;
    }
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause);
    Message.error(error.value);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="批量自动登录"
    :width="'min(640px, 100vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <div class="al-drawer-body">
      <Alert v-if="error" type="error" closable @close="error = ''">{{ error }}</Alert>
      <Alert v-else-if="notice" type="info" closable @close="notice = ''">{{ notice }}</Alert>

      <Form layout="vertical" :model="{ batchText }">
        <FormItem label="密钥账号串">
          <template #extra>
            <div class="al-drawer-hint">
              <span>每行一个：<code>邮箱----密码----2FA密钥[----接码网址]</code>（3 个以上短横线分隔，<code>#</code> 开头忽略）</span>
              <Tag size="small" color="neutral">{{ linePreviewCount }} 行待解析</Tag>
            </div>
          </template>
          <Textarea
            v-model:value="batchText"
            class="al-batch-input"
            style="width: 100%"
            :rows="7"
            placeholder="user1@example.com----password----JBSWY3DPEHPK3PXP----https://mail.example/show/token/user1@example.com&#10;user2@example.com----password----KRSXG5CTMVRXEZLU"
            aria-label="批量密钥账号串输入框"
            :disabled="busy"
            @update:value="error = ''"
          />
        </FormItem>
      </Form>

      <div class="al-toggle-stack">
        <label class="al-toggle-row">
          <div>
            <strong>加密保存到本机</strong>
            <small>使用本机 AES-256-GCM 加密写入随心百宝数据库，供自动重授权与一键重登使用</small>
          </div>
          <Switch v-model:checked="saveCredentials" aria-label="加密保存到本机" :disabled="busy" />
        </label>
        <label class="al-toggle-row">
          <div>
            <strong>登录后自动加入 Codex 服务 API 账号池</strong>
            <small>授权成功写入随心百宝账号库后，自动纳入本地 API 网关参与调度</small>
          </div>
          <Switch v-model:checked="joinApiPool" aria-label="登录后自动加入 API 账号池" :disabled="busy" />
        </label>
      </div>

      <p class="al-privacy-note">
        每个账号均在独立的内存无痕窗口内完成登录，不持久化 Cookie；如遇到 Cloudflare 人机验证会置前登录窗口由您手动确认。
      </p>
    </div>

    <template #footer>
      <Button
        type="primary"
        :loading="busy"
        :disabled="busy || !batchText.trim()"
        data-testid="auto-login-start-btn"
        @click="handleSubmit"
      >
        开始批量登录
      </Button>
      <Button :disabled="busy || !batchText" @click="batchText = ''; error = ''; notice = ''">清空</Button>
      <Button :disabled="busy" @click="visible = false">取消</Button>
    </template>
  </Drawer>
</template>
