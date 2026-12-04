<script setup lang="ts">
import { VuiButton as Button, VuiSpace as Space, VuiTabs as Tabs, VuiTabPanel as TabPane } from "vueui";
import { Alert, Drawer } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { confirmAction } from "../../components/app-dialog-state";
import { defineAsyncComponent, reactive, shallowRef, watch } from "vue";
import type { AccountsController } from "./useAccounts";
import type { CodexConfigFiles } from "../../types/accounts";


const CodeEditor = defineAsyncComponent(() => import("../../components/CodeEditor.vue"));
const props = defineProps<{ controller: AccountsController }>();
type ConfigFile = "auth.json" | "config.toml";

function createDraft() {
  return reactive({
    config: null as CodexConfigFiles | null,
    tab: "auth.json" as ConfigFile,
    files: { "auth.json": "", "config.toml": "" },
  });
}

/** 每次打开使用独立草稿，迟到的读写结果不得进入下一次编辑 */
const draft = shallowRef(createDraft());
watch(() => props.controller.configVisible, (visible) => {
  if (!visible) draft.value = createDraft();
}, { flush: "sync" });

function assign(current: typeof draft.value, files: CodexConfigFiles): void {
  if (current !== draft.value) return;
  current.config = files;
  current.files["auth.json"] = files.authJson.content;
  current.files["config.toml"] = files.configToml.content;
}

async function load(): Promise<void> {
  const current = draft.value;
  await props.controller.execute(async () => {
    assign(current, await invoke<CodexConfigFiles>("accounts_load_codex_config_files", { codexHome: props.controller.store?.settings.codexHome || null }));
  });
}

async function format(): Promise<void> {
  const current = draft.value;
  const fileName = current.tab;
  await props.controller.execute(async () => {
    const content = await invoke<string>("accounts_format_codex_config_file", { fileName, content: current.files[fileName] });
    if (current === draft.value) current.files[fileName] = content;
  }, "格式已整理");
}

async function save(): Promise<void> {
  const current = draft.value;
  const fileName = current.tab;
  if (!await confirmAction({
    title: "保存 Codex 配置",
    content: `将保存 ${fileName} 到当前 Codex 目录。写入前保留回滚副本，正在运行的客户端可能需要重新启动。`,
    okText: "保存配置",
  })) return;
  await props.controller.execute(async () => {
    assign(current, await invoke<CodexConfigFiles>("accounts_save_codex_config_file", { codexHome: props.controller.store?.settings.codexHome || null, fileName, content: current.files[fileName] }));
    await props.controller.reload();
  }, "配置已保存");
}

async function restore(): Promise<void> {
  const current = draft.value;
  if (!await confirmAction({
    title: "恢复最近凭据备份",
    content: "恢复最近一次 auth.json 备份，将改变 Codex 当前登录凭据；账号库保持不变。",
    okText: "恢复备份",
  })) return;
  await props.controller.execute(async () => {
    await invoke("accounts_restore_backup", { codexHome: props.controller.store?.settings.codexHome || null, backupPath: null });
    await props.controller.reload();
    if (current === draft.value) draft.value = createDraft();
  }, "最近凭据备份已恢复");
}
</script>

<template>
  <Drawer v-model:visible="controller.configVisible" title="Codex 配置" :width="'min(640px, 100vw)'" :footer="false" unmount-on-close>
    <div class="accounts-config">
      <div class="accounts-config__toolbar"><span class="accounts-muted">{{ draft.config?.codexHome || controller.store?.settings.codexHome || '~/.codex' }}</span><Space wrap><Button :disabled="controller.busy" @click="load">读取配置</Button><Button :disabled="controller.busy" @click="restore">恢复最近备份</Button></Space></div>
      <Alert v-if="!draft.config" type="info">点击读取后编辑当前设备的 auth.json 和 config.toml</Alert>
      <template v-else>
        <Tabs v-model:active-name="draft.tab"><TabPane value="auth.json" label="auth.json" /><TabPane value="config.toml" label="config.toml" /></Tabs>
        <section class="accounts-config__file">
          <div class="accounts-config__file-head"><strong>{{ draft.tab }}</strong><span>{{ draft.tab === 'auth.json' ? 'JSON' : 'TOML' }}</span></div>
          <p class="accounts-config__path">{{ draft.tab === 'auth.json' ? draft.config.authJson.path : draft.config.configToml.path }}</p>
          <CodeEditor :key="draft.tab" v-model="draft.files[draft.tab]" :language="draft.tab === 'auth.json' ? 'json' : 'toml'" :label="`${draft.tab} 配置内容`" />
        </section>
      </template>
    </div>
    <template v-if="draft.config" #footer>
      <Button type="primary" :disabled="controller.busy" @click="save">保存配置</Button>
      <Button :disabled="controller.busy" @click="format">格式化</Button>
    </template>
  </Drawer>
</template>
