<script setup lang="ts">
import {
  VuiButton as Button,
  VuiEmpty as Empty,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput,
  VuiTag as Tag,
} from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { Mail } from "@lucide/vue";
import { reactive, watch } from "vue";
import { useAutoLoginStore } from "../../stores/autoLogin";
import type { PendingEmailRequest } from "../../types/autoLogin";

const visible = defineModel<boolean>("visible", { required: true });

const autoLogin = useAutoLoginStore();
const forms = reactive<Record<string, { url: string; code: string; error: string; busy: boolean }>>({});

function formFor(jobId: string): { url: string; code: string; error: string; busy: boolean } {
  if (!forms[jobId]) {
    forms[jobId] = { url: "", code: "", error: "", busy: false };
  }
  return forms[jobId];
}

watch(
  () => autoLogin.state.pending,
  (items) => {
    const activeIds = new Set(items.map((item) => item.jobId));
    for (const id of Object.keys(forms)) {
      if (!activeIds.has(id)) delete forms[id];
    }
    if (visible.value && items.length === 0) {
      visible.value = false;
    }
  },
);

function describePending(item: PendingEmailRequest): string {
  const detail = item.hasPickupUrl
    ? "现有接码网址暂未出现验证码。"
    : "该账号未配置接码网址。";
  return `${item.reason}；${detail}可补充接码网址（提交后自动加密保存），或直接输入 4–8 位数字验证码。`;
}

function formatTime(ms: number): string {
  return new Date(ms).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

async function handleSubmit(item: PendingEmailRequest): Promise<void> {
  const form = formFor(item.jobId);
  form.busy = true;
  form.error = "";
  try {
    await autoLogin.provideEmailCode({
      email: item.email,
      url: form.url,
      code: form.code,
    });
    form.url = "";
    form.code = "";
    Message.success(`已提交 ${item.email} 的验证信息`);
  } catch (cause) {
    form.error = cause instanceof Error ? cause.message : String(cause);
  } finally {
    form.busy = false;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="补录邮箱验证码"
    :width="'min(560px, 100vw)'"
    :footer="false"
    unmount-on-close
  >
    <div class="al-drawer-body">
      <Empty v-if="!autoLogin.state.pending.length" description="当前没有等待邮箱验证码的账号" />
      <article
        v-for="item in autoLogin.state.pending"
        :key="item.jobId"
        class="al-pending-card"
        role="alert"
        data-testid="auto-login-pending-card"
      >
        <div class="al-pending-card__head">
          <div class="al-pending-card__title">
            <Mail :size="16" aria-hidden="true" />
            <strong>{{ item.email }}</strong>
          </div>
          <Tag size="small" color="orange">{{ formatTime(item.requestedAt) }}</Tag>
        </div>
        <p class="al-pending-card__desc">{{ describePending(item) }}</p>
        <Form layout="vertical" :model="formFor(item.jobId)">
          <FormItem label="接码网址（可选）">
            <VuiInput
              :value="formFor(item.jobId).url"
              width="100%"
              placeholder="输入接码网址（以 http 或 https 开头）"
              aria-label="补充接码网址"
              :disabled="formFor(item.jobId).busy"
              @update:value="(val: string) => { formFor(item.jobId).url = val; }"
            />
          </FormItem>
          <FormItem label="邮箱验证码（可选）">
            <VuiInput
              :value="formFor(item.jobId).code"
              width="100%"
              placeholder="4–8 位数字验证码"
              aria-label="输入邮箱验证码"
              :max-length="8"
              :disabled="formFor(item.jobId).busy"
              @update:value="(val: string) => { formFor(item.jobId).code = val.replace(/\D/g, ''); }"
            />
          </FormItem>
        </Form>
        <p v-if="formFor(item.jobId).error" class="al-pending-card__error">
          {{ formFor(item.jobId).error }}
        </p>
        <div class="al-card__actions">
          <Button
            type="primary"
            :loading="formFor(item.jobId).busy"
            :disabled="
              formFor(item.jobId).busy ||
              (!formFor(item.jobId).url.trim() && !formFor(item.jobId).code.trim())
            "
            @click="handleSubmit(item)"
          >
            提交验证
          </Button>
        </div>
      </article>
    </div>
  </Drawer>
</template>
