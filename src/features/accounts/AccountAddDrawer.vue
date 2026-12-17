<script setup lang="ts">
import { VuiButton as Button, VuiAccordion as Collapse, VuiAccordionItem as CollapseItem, VuiForm as Form, VuiFormItem as FormItem, VuiInput as Input, VuiInputPassword as InputPassword, VuiSelect as Select, VuiSpace as Space, VuiSwitch as Switch, VuiTabs as Tabs, VuiTabPanel as TabPane } from "vueui";
import { Alert, Drawer, Message } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { computed, defineAsyncComponent, reactive, ref, watch } from "vue";
import { OPENCODE_ZEN_BASE_URL, OPENCODE_ZEN_FREE_MODELS } from "./presets";

import { useAccountLogin } from "./useAccountLogin";
import { useAccountJsonImport } from "./useAccountJsonImport";
import type { AccountsController } from "./useAccounts";

const CodeEditor = defineAsyncComponent(() => import("../../components/CodeEditor.vue"));
const props = defineProps<{ controller: AccountsController }>();
const visible = defineModel<boolean>("visible", { required: true });
const tab = ref("oauth");
const alias = ref(props.controller.reauthProfile?.alias || "");
const joinApi = ref(true);
const jsonImportState = useAccountJsonImport(props.controller, alias, joinApi, () => { visible.value = false; });
const { fileInput } = jsonImportState;
const jsonImport = reactive(jsonImportState);
const zenModel = ref<string>(OPENCODE_ZEN_FREE_MODELS[0].id);
const api = reactive({ model: "", apiKey: "", alias: "", providerId: "", baseUrl: "", wireApi: "responses" });
const login = reactive(useAccountLogin(props.controller, alias, joinApi, () => { visible.value = false; }));
const protocols = [{ value: "responses", label: "OpenAI Responses" }, { value: "chat_completions", label: "Chat Completions" }, { value: "anthropic_messages", label: "Anthropic Messages" }];
const reauthSavedLogin = computed(() =>
  props.controller.reauthProfile ? props.controller.findSavedLogin(props.controller.reauthProfile) : null,
);
const reauthReloginState = computed(() =>
  props.controller.reauthProfile ? props.controller.quickReloginState(props.controller.reauthProfile) : null,
);

async function triggerQuickReloginFromDrawer(): Promise<void> {
  const target = props.controller.reauthProfile;
  if (!target) return;
  const ok = await props.controller.quickRelogin(target);
  if (ok) {
    visible.value = false;
  }
}

async function add(kind: string): Promise<void> {
  const result = await props.controller.execute(async () => {
    const before = props.controller.snapshotProfileVersions();
    if (kind === "import") await invoke("accounts_import_current_auth_as_profile", { alias: alias.value.trim() || null, codexHome: props.controller.store?.settings.codexHome || null });
    if (kind === "api") await invoke("accounts_add_api_profile", { ...api, alias: api.alias.trim() || api.model.trim() });
    if (kind === "switcher") await invoke("accounts_import_existing_profiles");
    await props.controller.reload();
    const fallbackIds = kind === "import" && props.controller.currentId ? [props.controller.currentId] : [];
    const joinedCount = joinApi.value ? await props.controller.appendImportedToApiPool(before, fallbackIds) : 0;
    return { joinedCount };
  });
  if (result) {
    Message.success(result.joinedCount > 0 ? `账号已保存，并自动加入 API 账号池（${result.joinedCount} 个）` : "账号已保存");
    visible.value = false;
  }
}

async function startCli(): Promise<void> {
  await props.controller.execute(() => invoke("accounts_start_codex_oauth_login"), "已打开 CLI 登录，请在完成后导入当前登录");
}

async function selectHome(): Promise<void> {
  const path = await open({ directory: true, title: "选择 Codex 目录" });
  if (typeof path === "string") {
    await props.controller.execute(async () => {
      await invoke("accounts_set_codex_home", { codexHome: path });
      await props.controller.reload();
    });
  }
}

watch(tab, () => { void login.cancel(); });
</script>

<template>
  <Drawer v-model:visible="visible" :title="controller.reauthProfile ? '重新授权账号' : '添加账号'" :footer="false" :width="'min(660px, 100vw)'" unmount-on-close :mask-closable="false" :closable="login.state !== 'exchanging'" :esc-to-close="login.state !== 'exchanging'">
    <Tabs v-model:active-name="tab">
      <TabPane value="oauth" label="OAuth 登录" :disabled="login.state === 'exchanging'" /><TabPane value="json" label="Token / JSON" :disabled="login.state === 'exchanging'" /><TabPane value="api" label="API Key" :disabled="login.state === 'exchanging'" /><TabPane value="import" label="导入账号" :disabled="login.state === 'exchanging'" />
    </Tabs>
    <Form layout="vertical" :model="api">
      <FormItem v-if="tab !== 'api' && !(tab === 'json' && jsonImport.multiple)" label="账号别名"><Input v-model:value="alias" placeholder="留空时使用账号身份" /></FormItem>
      <template v-if="tab === 'oauth'">
        <div v-if="reauthSavedLogin && reauthReloginState" class="accounts-quick-relogin-bar">
          <div class="accounts-quick-relogin-bar__copy">
            <strong>已在「Codex 登录」保存凭据</strong>
            <small>{{ reauthSavedLogin.email }} 可直接后台自动重新登录，无需手动打开浏览器。</small>
          </div>
          <Button
            size="small"
            type="primary"
            :icon-before="reauthReloginState.mode === 'idle' ? 'v-key-round' : undefined"
            :loading="controller.reloginProfileId === controller.reauthProfile?.id || reauthReloginState.mode === 'running'"
            @click="triggerQuickReloginFromDrawer"
          >
            {{ reauthReloginState.label }}
          </Button>
        </div>
        <p class="accounts-muted">在浏览器完成官方授权，成功后自动保存账号。使用无痕窗口时，选择“仅获取授权链接”后复制打开。</p>
        <label class="accounts-join-api-bar">
          <div>
            <strong>导入 / 添加后自动加入 API</strong>
            <small>完成后自动纳入 Codex 服务账号池参与调度</small>
          </div>
          <Switch v-model:checked="joinApi" aria-label="导入后自动加入 API" />
        </label>
        <Alert v-if="login.session" type="info">{{ login.state === 'exchanging' ? '正在交换授权并保存账号' : `等待授权完成 · ${login.remaining} 秒` }}</Alert>
        <Alert v-if="login.error" type="error" class="accounts-block">{{ login.error }}</Alert>
        <template v-if="login.session">
          <FormItem label="授权链接" class="accounts-block"><div class="accounts-inline"><Input :value="login.session.authUrl" read-only /><Button @click="login.copyUrl">复制</Button><Button @click="login.openUrl">重新打开</Button></div></FormItem>
          <FormItem label="手动回调"><div class="accounts-inline"><Input v-model:value="login.callback" placeholder="无法自动返回时粘贴完整回调地址" /><Button :disabled="!login.callback.trim() || login.state === 'exchanging'" @click="login.submitCallback">提交回调</Button></div></FormItem>
          <Space><Button v-if="login.state === 'error'" type="primary" @click="login.complete()">重试交换</Button><Button :disabled="login.state === 'exchanging'" @click="login.cancel">取消授权</Button></Space>
        </template>
        <Space v-else><Button type="primary" :loading="login.state === 'starting'" @click="login.start()">开始 OAuth 登录</Button><Button :disabled="login.state === 'starting'" @click="login.start(false)">仅获取授权链接</Button></Space>
        <Collapse class="accounts-block"><CollapseItem title="CLI 登录回退" value="cli"><p class="accounts-muted">原生授权不可用时，通过官方 CLI 登录，完成后导入当前账号</p><Space><Button :disabled="controller.busy" @click="startCli">打开 CLI 登录</Button><Button :disabled="controller.busy" @click="add('import')">登录完成，导入当前账号</Button></Space></CollapseItem></Collapse>
      </template>
      <template v-else-if="tab === 'json'">
        <p class="accounts-muted">支持 auth.json、单个账号、账号数组和 sub2api 导出。可多选文件，合计不超过 10 MB。批量导入保留各账号原名，重复账号以最后一份凭据为准。</p>
        <div class="accounts-import-file">
          <input ref="fileInput" type="file" multiple accept=".json,application/json" class="accounts-file-input" aria-label="选择账号 JSON 文件" @change="jsonImport.loadFiles" />
          <Button :loading="jsonImport.reading" :disabled="controller.busy || jsonImport.reading" @click="fileInput?.click()">选择 JSON 文件</Button>
          <template v-if="jsonImport.multiple">
            <span class="accounts-muted">已选 {{ jsonImport.fileOptions.length }} 个文件</span>
            <Select
              v-model:value="jsonImport.selected"
              :options="jsonImport.fileOptions"
              :clearable="false"
              :disabled="controller.busy || jsonImport.reading"
              aria-label="切换编辑的 JSON 文件"
            />
          </template>
          <span v-else class="accounts-muted">{{ jsonImport.current.name || '也可以在下方粘贴 JSON' }}</span>
          <Button v-if="jsonImport.current.name" variant="text" type="danger" :disabled="controller.busy || jsonImport.reading" @click="jsonImport.removeFile">移除当前文件</Button>
        </div>
        <FormItem label="账号 JSON">
          <CodeEditor
            :key="jsonImport.current.key"
            v-model="jsonImport.current.text"
            :class="{ 'accounts-import-editor': jsonImport.multiple }"
            language="json"
            label="账号 JSON"
          />
        </FormItem>
        <label class="accounts-join-api-bar">
          <div>
            <strong>导入后自动加入 API</strong>
            <small>开启后本次导入的账号将自动纳入 Codex 服务账号池</small>
          </div>
          <Switch v-model:checked="joinApi" aria-label="导入后自动加入 API" :disabled="controller.busy" />
        </label>
        <Button type="primary" :disabled="!jsonImport.current.text.trim() || controller.busy || jsonImport.reading" :loading="controller.busy" @click="jsonImport.importJson">
          {{ jsonImport.multiple ? `导入全部 ${jsonImport.fileOptions.length} 个文件` : "导入账号" }}
        </Button>
      </template>
      <template v-else-if="tab === 'api'">
        <div class="accounts-preset"><strong>OpenCode Zen 预设</strong><div class="accounts-inline"><Select v-model:value="zenModel" :options="OPENCODE_ZEN_FREE_MODELS.map(m => ({ value: m.id, label: m.name }))" /><Button @click="Object.assign(api, { model: zenModel, apiKey: 'public', alias: `OpenCode Zen / ${zenModel}`, baseUrl: OPENCODE_ZEN_BASE_URL, wireApi: 'chat_completions' })">应用预设</Button></div></div>
        <FormItem label="模型" required><Input v-model:value="api.model" placeholder="模型名称" /></FormItem><FormItem label="API Key" required><InputPassword v-model:value="api.apiKey" auto-complete="off" :show-generate="false" :max-length="4096" /></FormItem><FormItem label="账号别名"><Input v-model:value="api.alias" placeholder="留空时使用模型名" /></FormItem>
        <Collapse><CollapseItem title="高级设置" value="advanced"><FormItem label="Provider ID"><Input v-model:value="api.providerId" placeholder="留空自动生成" /></FormItem><FormItem label="Base URL"><Input v-model:value="api.baseUrl" placeholder="https://api.openai.com/v1" /></FormItem><FormItem label="协议"><Select v-model:value="api.wireApi" :options="protocols" /></FormItem></CollapseItem></Collapse>
        <label class="accounts-join-api-bar">
          <div>
            <strong>添加后自动加入 API</strong>
            <small>完成后自动纳入 Codex 服务账号池参与调度</small>
          </div>
          <Switch v-model:checked="joinApi" aria-label="添加后自动加入 API" />
        </label>
        <Button type="primary" :disabled="!api.model.trim() || !api.apiKey.trim() || controller.busy" @click="add('api')">添加 API 账号</Button>
      </template>
      <template v-else>
        <p class="accounts-muted">导入当前 Codex 登录，或读取原 CodexSwitcher 已保存的账号。原软件数据保持不变。</p>
        <FormItem label="Codex 目录"><div class="accounts-inline"><Input :value="controller.store?.settings.codexHome || '~/.codex'" read-only /><Button @click="selectHome">选择目录</Button></div></FormItem>
        <label class="accounts-join-api-bar">
          <div>
            <strong>导入后自动加入 API</strong>
            <small>开启后导入的账号将自动纳入 Codex 服务账号池</small>
          </div>
          <Switch v-model:checked="joinApi" aria-label="导入后自动加入 API" />
        </label>
        <Space wrap><Button type="primary" :disabled="controller.busy" @click="add('import')">导入当前登录</Button><Button :disabled="controller.busy" @click="add('switcher')">导入 CodexSwitcher 账号</Button></Space>
      </template>
    </Form>
  </Drawer>
</template>
