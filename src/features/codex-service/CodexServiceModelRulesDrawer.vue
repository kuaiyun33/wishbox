<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiTextarea as Textarea,
} from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { ref, watch } from "vue";
import { useCodexServiceStore } from "../../stores/codexService";
import {
  CLAUDE_CODE_ALIAS_PRESET,
  extractErrorMessage,
  parseAliasRules,
  parseLinesList,
  serializeAliasRules,
} from "./format";

const visible = defineModel<boolean>("visible", { default: false });

const store = useCodexServiceStore();
const busy = ref(false);
const aliasesText = ref("");
const excludedText = ref("");

watch(visible, (open) => {
  const col = store.state?.collection;
  if (!open || !col) return;
  aliasesText.value = serializeAliasRules(col.modelAliases);
  excludedText.value = col.excludedModels.join("\n");
});

function appendClaudePreset(): void {
  const current = parseAliasRules(aliasesText.value);
  const existingAliases = new Set(current.map((r) => r.alias.toLowerCase()));
  const merged = [...current];
  for (const preset of CLAUDE_CODE_ALIAS_PRESET) {
    if (!existingAliases.has(preset.alias.toLowerCase())) {
      merged.push(preset);
    }
  }
  aliasesText.value = serializeAliasRules(merged);
  Message.info("已填入 Claude Code 别名预设，点击“保存规则”生效");
}

async function saveRules(): Promise<void> {
  busy.value = true;
  try {
    await store.updateModelRules(parseAliasRules(aliasesText.value), parseLinesList(excludedText.value));
    visible.value = false;
    Message.success("模型别名与过滤规则已保存");
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="模型别名与过滤规则"
    :width="'min(560px, 100vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <div class="cs-grid-stack">
      <div class="cs-panel__head">
        <p class="cs-hint">
          每行一条：<code>源模型 =&gt; 别名 +</code>（末尾带 <code>+</code> 表示同时保留源模型）。
        </p>
        <Button size="small" variant="soft" tone="neutral" :disabled="busy" @click="appendClaudePreset">
          填入 Claude Code 预设
        </Button>
      </div>

      <Form layout="vertical" :model="{ aliasesText, excludedText }">
        <FormItem label="模型别名映射">
          <Textarea
            v-model:value="aliasesText"
            :rows="7"
            placeholder="例如：&#10;gpt-5.4 => claude-sonnet-4-6 +&#10;gpt-5.3-codex => fast-coder +"
          />
        </FormItem>
        <FormItem label="全局隐藏模型（每行一个，支持 * 通配符）">
          <Textarea
            v-model:value="excludedText"
            :rows="4"
            placeholder="例如：&#10;o3&#10;gpt-5.1-*"
          />
        </FormItem>
      </Form>
    </div>

    <template #footer>
      <Button type="primary" :loading="busy" @click="saveRules">保存规则</Button>
      <Button @click="visible = false">取消</Button>
    </template>
  </Drawer>
</template>
