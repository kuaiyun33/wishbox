<script setup lang="ts">
import { VuiButton as Button, VuiCheckbox as Checkbox, VuiAccordion as Collapse, VuiAccordionItem as CollapseItem, VuiForm as Form, VuiFormItem as FormItem, VuiInput as Input, VuiInputNumber as InputNumber, VuiInputPassword as InputPassword, VuiSelect as Select, VuiTextarea as Textarea } from "vueui";
import { Drawer } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { reactive, useId } from "vue";
import type { AccountProfileView } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";
import { OPENCODE_ZEN_BASE_URL, OPENCODE_ZEN_FREE_MODELS } from "./presets";

const props = defineProps<{ profile: AccountProfileView; controller: AccountsController }>();
const formId = useId();
const draft = reactive({
  profileId: props.profile.id, alias: props.profile.alias, note: props.profile.note,
  hourlyLimit: props.profile.quotaRule.hourlyLimit ?? undefined, dailyLimit: props.profile.quotaRule.dailyLimit ?? undefined,
  cooldownMinutes: props.profile.quotaRule.cooldownMinutes, enabled: props.profile.enabled, priority: props.profile.priority,
  providerId: props.profile.apiConfig?.providerId, baseUrl: props.profile.apiConfig?.baseUrl,
  model: props.profile.apiConfig?.model, wireApi: props.profile.apiConfig?.wireApi, apiKey: "",
});

async function save(): Promise<void> {
  const result = await props.controller.execute(async () => {
    await invoke("accounts_update_profile_details", { ...draft, hourlyLimit: draft.hourlyLimit || null, dailyLimit: draft.dailyLimit || null, providerId: draft.providerId || null, baseUrl: draft.baseUrl || null, model: draft.model || null, wireApi: draft.wireApi || null, apiKey: draft.apiKey.trim() || null });
    await props.controller.reload();
    return true;
  }, "账号信息已保存");
  if (result) props.controller.editProfile = null;
}
</script>

<template>
  <Drawer :visible="true" title="编辑账号" :width="'min(640px, 100vw)'" unmount-on-close :mask-closable="false" @cancel="controller.editProfile = null">
    <Form :id="formId" layout="vertical" :model="draft" @submit-success="save">
      <FormItem label="账号别名" required><Input v-model:value="draft.alias" /></FormItem>
      <template v-if="profile.apiConfig">
        <FormItem label="OpenCode Zen 模型"><Select placeholder="选择预设，或在下方手动输入" :options="OPENCODE_ZEN_FREE_MODELS.map(m => ({ value: m.id, label: m.name }))" @change="value => Object.assign(draft, { model: value, baseUrl: OPENCODE_ZEN_BASE_URL, wireApi: 'chat_completions' })" /></FormItem>
        <FormItem label="模型" required><Input v-model:value="draft.model" /></FormItem>
        <FormItem label="新 API Key"><InputPassword v-model:value="draft.apiKey" placeholder="留空保留原 Key" auto-complete="off" :show-generate="false" :max-length="4096" /></FormItem>
        <Collapse><CollapseItem title="高级设置" value="advanced"><FormItem label="Provider ID"><Input v-model:value="draft.providerId" /></FormItem><FormItem label="Base URL"><Input v-model:value="draft.baseUrl" /></FormItem><FormItem label="协议"><Select v-model:value="draft.wireApi" :options="['responses', 'chat_completions', 'anthropic_messages'].map(value => ({ value, label: value }))" /></FormItem></CollapseItem></Collapse>
      </template>
      <FormItem label="备注"><Textarea v-model:value="draft.note" /></FormItem>
      <div class="accounts-form-grid">
        <FormItem label="每小时限额"><InputNumber v-model:value="draft.hourlyLimit" :min="0" placeholder="不限制" /></FormItem>
        <FormItem label="每日限额"><InputNumber v-model:value="draft.dailyLimit" :min="0" placeholder="不限制" /></FormItem>
        <FormItem label="冷却时间（分钟）"><InputNumber v-model:value="draft.cooldownMinutes" :min="1" /></FormItem>
        <FormItem label="优先级"><InputNumber v-model:value="draft.priority" /></FormItem>
      </div>
      <FormItem><Checkbox v-model:checked="draft.enabled" value="on">启用账号</Checkbox></FormItem>
    </Form>
    <template #footer>
      <Button type="primary" html-type="submit" :form="formId" :loading="controller.busy" :disabled="!draft.alias.trim() || (!!profile.apiConfig && !draft.model?.trim())">保存</Button>
      <Button @click="controller.editProfile = null">取消</Button>
    </template>
  </Drawer>
</template>
