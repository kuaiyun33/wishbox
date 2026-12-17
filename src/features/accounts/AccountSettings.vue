<script setup lang="ts">
import { VuiButton as Button, VuiForm as Form, VuiFormItem as FormItem, VuiInput as Input, VuiInputNumber as InputNumber, VuiSpace as Space, VuiSwitch as Switch, VuiTag as Tag } from "vueui";
import { Message, Drawer } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { onMounted, reactive } from "vue";
import type { AccountsController } from "./useAccounts";
import type { ProbeProxyTestResult, TokenRefreshBatchResult } from "../../types/accounts";

const props = defineProps<{ controller: AccountsController }>();
const visible = defineModel<boolean>("visible", { required: true });
const settings = props.controller.store?.settings;
/** 独立设置草稿，后台读回不覆盖未保存内容 */
const draft = reactive({ codexHome: settings?.codexHome || "", enabled: settings?.probeProxy?.enabled || false, url: settings?.probeProxy?.url || "",
  backgroundTokenRefreshEnabled: settings?.backgroundTokenRefreshEnabled || false, backgroundTokenRefreshIntervalSecs: settings?.backgroundTokenRefreshIntervalSecs || 3600,
  tokenRefreshThresholdSecs: settings?.tokenRefreshThresholdSecs || 0, autoProbeEnabled: settings?.autoProbeEnabled ?? true, autoProbeIntervalSecs: settings?.autoProbeIntervalSecs || 300 });

async function scan(): Promise<void> {
  await props.controller.execute(async () => {
    await invoke("accounts_set_codex_home", { codexHome: draft.codexHome });
    await props.controller.reload();
  }, "Codex 目录已扫描并保存");
}

async function saveProxy(): Promise<void> {
  await props.controller.execute(async () => {
    await invoke("accounts_save_proxy_settings", { enabled: draft.enabled, url: draft.url });
    await props.controller.reload();
  }, "代理设置已保存");
}

async function testProxy(): Promise<void> {
  await props.controller.execute(async () => {
    const result = await invoke<ProbeProxyTestResult>("accounts_test_proxy_settings", { enabled: draft.enabled, url: draft.url });
    Message.success(`${result.message} · ${result.elapsedMs} ms`);
  });
}

async function saveAuto(): Promise<void> {
  await props.controller.execute(async () => {
    await invoke("accounts_save_auto_settings", { ...draft, autoTokenRefreshEnabled: false, autoRefreshIntervalSecs: 600 });
    await props.controller.reload();
  }, "自动探测与保活设置已保存");
}

async function keepalive(): Promise<void> {
  await props.controller.execute(async () => {
    const result = await invoke<TokenRefreshBatchResult>("accounts_refresh_all_profile_tokens", { includeCurrent: false, thresholdSecs: draft.tokenRefreshThresholdSecs });
    await props.controller.reload();
    const message = `保活完成：刷新 ${result.refreshed}，跳过 ${result.skipped}，失败 ${result.failed}`;
    if (result.failed) Message.warning(message); else Message.success(message);
  });
}

async function syncCurrent(): Promise<void> {
  await props.controller.execute(async () => {
    await invoke("accounts_refresh_profile_tokens_from_codex_home", { codexHome: draft.codexHome || null, profileId: null });
    await props.controller.reload();
  }, "当前 Token 已同步");
}

onMounted(() => { if (!draft.codexHome) draft.codexHome = props.controller.scan?.codexHome || ""; });
</script>

<template>
  <Drawer v-model:visible="visible" title="Codex 账号设置" :mask-closable="false" :width="'min(660px, 100vw)'" unmount-on-close>
    <Form layout="vertical" :model="draft">
      <FormItem label="Codex 目录"><div class="accounts-inline"><Input v-model:value="draft.codexHome" /><Button :disabled="controller.busy" @click="scan">扫描</Button><Button :disabled="controller.busy" @click="controller.execute(() => invoke('accounts_open_codex_home', { codexHome: draft.codexHome || null }))">打开目录</Button></div></FormItem>
      <Space v-if="controller.scan" class="accounts-block"><Tag :color="controller.scan.exists ? 'green' : 'orange'">{{ controller.scan.exists ? '目录已找到' : '目录不存在' }}</Tag><Tag :color="controller.scan.hasAuth ? 'green' : 'gray'">{{ controller.scan.hasAuth ? '已检测到登录凭据' : '没有登录凭据' }}</Tag></Space>
      <FormItem label="探测与 Token 更新使用代理"><Switch v-model:checked="draft.enabled" /></FormItem><FormItem label="HTTP / SOCKS 代理地址"><Input v-model:value="draft.url" placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:1080" /></FormItem>
      <Space><Button :disabled="controller.busy" @click="saveProxy">保存代理</Button><Button :disabled="controller.busy" @click="testProxy">测试代理</Button></Space>
      <div class="accounts-form-grid accounts-block">
        <FormItem label="自动探测额度"><Switch v-model:checked="draft.autoProbeEnabled" /></FormItem><FormItem label="探测间隔（秒）"><InputNumber v-model:value="draft.autoProbeIntervalSecs" :min="30" /></FormItem>
        <FormItem label="其他账号 Token 保活"><Switch v-model:checked="draft.backgroundTokenRefreshEnabled" /></FormItem><FormItem label="保活间隔（秒）"><InputNumber v-model:value="draft.backgroundTokenRefreshIntervalSecs" :min="3600" /></FormItem>
        <FormItem label="提前刷新阈值（秒）"><InputNumber v-model:value="draft.tokenRefreshThresholdSecs" :min="0" /></FormItem>
      </div>
      <p class="accounts-muted">当前账号由 Codex 管理 Token；后台保活仅处理其他账号，避免重复刷新</p>
    </Form>
    <template #footer>
      <Button type="primary" :disabled="controller.busy" @click="saveAuto">保存自动设置</Button>
      <Button :disabled="controller.busy" @click="keepalive">立即保活其他账号</Button>
      <Button :disabled="controller.busy" @click="syncCurrent">同步当前 Token</Button>
      <Button @click="controller.execute(() => invoke('accounts_open_logs_directory'))">打开日志目录</Button>
    </template>
  </Drawer>
</template>
