<script setup lang="ts">
import { VuiButton as Button, VuiCheckbox as Checkbox, VuiDescription as Descriptions, VuiDescriptionItem as DescriptionsItem, VuiInput as Input, VuiInputPassword as InputPassword, VuiSpace as Space, VuiSwitch as Switch, VuiTabs as Tabs, VuiTabPanel as TabPane } from "vueui";
import { Alert, CheckboxGroup, Drawer, Message, Table, TableColumn } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { confirmAction } from "../../components/app-dialog-state";
import { ref, shallowRef } from "vue";
import type { AccountsController } from "./useAccounts";
import type { BundleManifest } from "../../types/accounts";

const props = defineProps<{ controller: AccountsController; eventsOnly?: boolean }>();
const visible = defineModel<boolean>("visible", { required: true });
const tab = ref("export");
const password = ref("");
const conversations = ref(false);
const restoreConversations = ref(false);
const joinApi = ref(true);
const selectedIds = ref<string[]>(props.controller.store?.profiles.map(p => p.id) || []);
const path = ref("");
const preview = shallowRef<BundleManifest | null>(null);

async function exportBundle(): Promise<void> {
  const destination = await save({ title: "导出账号", defaultPath: password.value ? "codex-accounts.zip.enc" : "codex-accounts.zip", filters: [{ name: "账号包", extensions: ["zip", "enc"] }] });
  if (!destination) return;
  if (!password.value && !await confirmAction({
    title: "明文导出",
    content: "明文导出包包含账号登录凭据，请仅保存到自己的安全位置。继续导出？",
    okText: "明文导出",
  })) return;
  await props.controller.execute(() => invoke("accounts_export_all_accounts_bundle", { outputPath: destination, password: password.value, includeConversations: conversations.value, profileIds: selectedIds.value }), "账号包已导出");
}

async function chooseBundle(): Promise<void> {
  const selected = await open({ title: "选择账号包", multiple: false, filters: [{ name: "账号包", extensions: ["zip", "enc"] }] });
  if (typeof selected === "string") { path.value = selected; preview.value = null; }
}

async function previewBundle(): Promise<void> {
  await props.controller.execute(async () => { preview.value = await invoke<BundleManifest>("accounts_preview_bundle", { bundlePath: path.value, password: password.value }); });
}

async function importBundle(): Promise<void> {
  if (!preview.value || !await confirmAction({
    title: "导入账号包",
    content: `将导入 ${preview.value.profileCount} 个账号及所选配置文件，同身份账号会按原版规则合并。`,
    okText: "导入账号包",
  })) return;
  const result = await props.controller.execute(async () => {
    const before = props.controller.snapshotProfileVersions();
    await invoke("accounts_import_accounts_bundle", { bundlePath: path.value, password: password.value, restoreConversations: restoreConversations.value, codexHome: props.controller.store?.settings.codexHome || null });
    await props.controller.reload();
    const joinedCount = joinApi.value ? await props.controller.appendImportedToApiPool(before) : 0;
    return { joinedCount };
  });
  if (result) {
    Message.success(result.joinedCount > 0 ? `账号包已导入，并自动加入 API 账号池（${result.joinedCount} 个）` : "账号包已导入");
  }
}
</script>

<template>
  <Drawer v-model:visible="visible" :title="eventsOnly ? '账号操作记录' : '账号导入与导出'" :footer="false" :mask-closable="false" :width="'min(700px, 100vw)'" unmount-on-close>
    <Table v-if="eventsOnly" :data="controller.store?.events || []" :pagination="{ pageSize: 10 }" :bordered="false"><template #columns><TableColumn title="时间" data-index="ts" :width="190" /><TableColumn title="级别" data-index="level" :width="75" /><TableColumn title="操作" data-index="message" /></template></Table>
    <template v-else>
      <Tabs v-model:active-name="tab"><TabPane value="export" label="导出账号包" /><TabPane value="import" label="导入账号包" /></Tabs>
      <div class="accounts-block"><InputPassword v-model:value="password" placeholder="加密口令，留空使用明文包" :show-generate="false" :max-length="4096" /><small class="accounts-muted">设置口令时至少 8 位</small></div>
      <template v-if="tab === 'export'">
        <CheckboxGroup v-model:value="selectedIds" class="accounts-export-list"><Checkbox v-for="profile in controller.store?.profiles" :key="profile.id" :value="profile.id">{{ profile.alias }}</Checkbox></CheckboxGroup>
        <Space><Button size="small" @click="selectedIds = controller.store?.profiles.map(p => p.id) || []">全选</Button><Button size="small" @click="selectedIds = []">清空选择</Button></Space>
        <div class="accounts-block"><Checkbox v-model:checked="conversations" value="on">包含会话与历史记录</Checkbox></div>
      </template>
      <template v-else>
        <div class="accounts-inline accounts-block"><Input :value="path" read-only placeholder="选择 zip 或 zip.enc 账号包" /><Button @click="chooseBundle">选择文件</Button><Button :disabled="!path || controller.busy" @click="previewBundle">预览</Button></div>
        <Alert v-if="!preview" type="info">先预览内容，再确认导入</Alert>
        <Descriptions v-else :grid="2"><DescriptionsItem label="账号数量">{{ preview.profileCount }}</DescriptionsItem><DescriptionsItem label="配置文件">{{ preview.files.length }}</DescriptionsItem><DescriptionsItem label="导出时间">{{ preview.exportedAt }}</DescriptionsItem><DescriptionsItem label="来源平台">{{ preview.platform }}</DescriptionsItem></Descriptions>
        <div class="accounts-block"><Checkbox v-model:checked="restoreConversations" value="on">恢复包内的会话与历史记录</Checkbox></div>
        <label class="accounts-join-api-bar accounts-block">
          <div>
            <strong>导入后自动加入 API</strong>
            <small>开启后本次导入的账号将自动纳入 Codex 服务账号池</small>
          </div>
          <Switch v-model:checked="joinApi" aria-label="导入账号包后自动加入 API" />
        </label>
      </template>
    </template>
    <template v-if="!eventsOnly" #footer>
      <Button v-if="tab === 'export'" type="primary" :disabled="controller.busy || !selectedIds.length || (!!password && password.length < 8)" @click="exportBundle">导出所选账号</Button>
      <Button v-else type="primary" :disabled="!preview || controller.busy" @click="importBundle">确认导入</Button>
    </template>
  </Drawer>
</template>
