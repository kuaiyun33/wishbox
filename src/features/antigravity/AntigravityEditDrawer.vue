<script setup lang="ts">
import { VuiButton as Button, VuiInput as Input, VuiTextarea as Textarea } from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { Plus, X } from "@lucide/vue";
import { ref, watch } from "vue";
import { useAntigravityStore } from "../../stores/antigravity";
import type { AntigravityAccountView } from "../../types/antigravity";
import { extractErrorMessage } from "./format";

const props = defineProps<{
  account: AntigravityAccountView | null;
}>();

const emit = defineEmits<{
  close: [];
}>();

const store = useAntigravityStore();

const name = ref("");
const notes = ref("");
const tags = ref<string[]>([]);
const tagInput = ref("");
const saving = ref(false);

watch(
  () => props.account,
  (acc) => {
    if (!acc) return;
    name.value = acc.name ?? "";
    notes.value = acc.notes ?? "";
    tags.value = [...acc.tags];
    tagInput.value = "";
  },
  { immediate: true },
);

function addTag(): void {
  const cleaned = tagInput.value.trim();
  if (!cleaned) return;
  if (!tags.value.includes(cleaned)) {
    tags.value = [...tags.value, cleaned];
  }
  tagInput.value = "";
}

function removeTag(tag: string): void {
  tags.value = tags.value.filter((item) => item !== tag);
}

async function handleSave(): Promise<void> {
  if (!props.account) return;
  if (tagInput.value.trim()) {
    addTag();
  }
  saving.value = true;
  try {
    await store.updateAccountMeta({
      accountId: props.account.id,
      name: name.value,
      notes: notes.value,
      tags: tags.value,
    });
    Message.success("账号信息已更新");
    emit("close");
  } catch (err) {
    Message.error(extractErrorMessage(err));
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Drawer
    :visible="Boolean(account)"
    title="编辑账号信息"
    :width="'min(460px, 94vw)'"
    ok-text="保存"
    cancel-text="取消"
    :ok-loading="saving"
    unmount-on-close
    @ok="handleSave"
    @cancel="emit('close')"
  >
    <div v-if="account" class="ag-edit-form">
      <div class="ag-field">
        <label class="ag-field-label">账号邮箱</label>
        <Input :value="account.email" disabled />
      </div>

      <div class="ag-field">
        <label class="ag-field-label">自定义显示名称</label>
        <Input v-model:value="name" placeholder="例如：主力 Pro 账号" clearable />
      </div>

      <div class="ag-field">
        <label class="ag-field-label">标签</label>
        <div class="ag-tag-editor">
          <div class="ag-tag-editor__list">
            <span v-for="tag in tags" :key="tag" class="ag-tag-chip is-editable">
              {{ tag }}
              <button type="button" aria-label="删除标签" @click="removeTag(tag)">
                <X :size="11" />
              </button>
            </span>
          </div>
          <div class="ag-tag-editor__input">
            <Input
              v-model:value="tagInput"
              placeholder="输入标签后按回车添加"
              @press-enter="addTag"
            />
            <Button variant="soft" tone="neutral" @click="addTag">
              <template #icon-before><Plus :size="14" /></template>
              添加
            </Button>
          </div>
        </div>
      </div>

      <div class="ag-field">
        <label class="ag-field-label">备注</label>
        <Textarea
          v-model:value="notes"
          placeholder="记录订阅到期时间、用途或其他说明"
        />
      </div>
    </div>
  </Drawer>
</template>
