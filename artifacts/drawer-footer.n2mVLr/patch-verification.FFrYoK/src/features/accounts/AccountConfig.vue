<script setup lang="ts">
import { VuiButton as Button, VuiSpace as Space, VuiTabs as Tabs, VuiTabPanel as TabPane } from "vueui";
import { Alert } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { confirmAction } from "../../components/app-dialog-state";
import { defineAsyncComponent, reactive, shallowRef, ref, onScopeDispose } from "vue";
import type { AccountsController } from "./useAccounts";
import type { CodexConfigFiles } from "../../types/accounts";


const CodeEditor = defineAsyncComponent(() => import("../../components/CodeEditor.vue"));
const props = defineProps<{ controller: AccountsController }>();
const config = shallowRef<CodexConfigFiles | null>(null);
const tab = ref("auth.json");
/** 配置内容仅保留在抽屉内存，关闭时清除 */
const drafts = reactive<Record<string, string>>({ "auth.json": "", "config.toml": "" });

function assign(files: CodexConfigFiles): void {
  config.value = files;
  drafts["auth.json"] = files.authJson.content;
  drafts["config.toml"] = files.configToml.content;
}

async function load(): Promise<void> {
  await props.controller.execute(async () => {
    assign(await invoke<CodexConfigFiles>("accounts_load_codex_config_files", { codexHome: props.controller.store?.settings.codexHome || null }));
  });
}

async function format(): Promise<void> {
  await props.controller.execute(async () => {
    drafts[tab.value] = await invoke<string>("accounts_format_codex_config_file", { fileName: tab.value, content: drafts[tab.value] });
  }, "格式已整理");
}

async function save(): Promise<void> {
  const fileName = tab.value;
  if (!await confirmAction({
    title: "保存 Codex 配置",
    content: `将保存 ${fileName} 到当前 Codex 目录。写入前保留回滚副本，正在运行的客户端可能需要重新启动。`,
    okText: "保存配置",
  })) return;
  await props.controller.execute(async () => {
    assign(await invoke<CodexConfigFiles>("accounts_save_codex_config_file", { codexHome: props.controller.store?.settings.codexHome || null, fileName, content: drafts[fileName] }));
    await props.controller.reload();
  }, "配置已保存");
}

async function restore(): Promise<void> {
  if (!await confirmAction({
    title: "恢复最近凭据备份",
    content: "恢复最近一次 auth.json 备份，将改变 Codex 当前登录凭据；账号库保持不变。",
    okText: "恢复备份",
  })) return;
  await props.controller.execute(async () => {
    await invoke("accounts_restore_backup", { codexHome: props.controller.store?.settings.codexHome || null, backupPath: null });
    await props.controller.reload();
    config.value = null;
    drafts["auth.json"] = "";
    drafts["config.toml"] = "";
  }, "最近凭据备份已恢复");
}

onScopeDispose(() => { drafts["auth.json"] = ""; drafts["config.toml"] = ""; });
</script>

<template>
  <div class="accounts-config">
    <div class="accounts-config__toolbar"><span class="accounts-muted">{{ config?.codexHome || controller.store?.settings.codexHome || '~/.codex' }}</span><Space wrap><Button :disabled="controller.busy" @click="load">读取配置</Button><Button :disabled="controller.busy" @click="restore">恢复最近备份</Button></Space></div>
    <Alert v-if="!config" type="info">点击读取后编辑当前设备的 auth.json 和 config.toml</Alert>
    <template v-else>
      <Tabs v-model:active-name="tab"><TabPane value="auth.json" label="auth.json" /><TabPane value="config.toml" label="config.toml" /></Tabs>
      <section class="accounts-config__file">
        <div class="accounts-config__file-head"><strong>{{ tab }}</strong><span>{{ tab === 'auth.json' ? 'JSON' : 'TOML' }}</span></div>
        <p class="accounts-config__path">{{ tab === 'auth.json' ? config.authJson.path : config.configToml.path }}</p>
        <CodeEditor :key="tab" v-model="drafts[tab]" :language="tab === 'auth.json' ? 'json' : 'toml'" :label="`${tab} 配置内容`" />
      </section>
      <Space wrap class="accounts-dialog-actions"><Button :disabled="controller.busy" @click="format">格式化</Button><Button type="primary" :disabled="controller.busy" @click="save">保存配置</Button></Space>
    </template>
  </div>
</template>
