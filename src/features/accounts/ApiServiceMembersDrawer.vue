<script setup lang="ts">
import {
  VuiButton as Button,
  VuiCheckbox as Checkbox,
  VuiEmpty as Empty,
  VuiInput as Input,
  VuiSwitch as Switch,
  VuiTag as Tag,
} from "vueui";
import { Drawer, Message } from "../shared/account-controls";
import { Search } from "@lucide/vue";
import { computed, ref, watch } from "vue";
import MemberIcon from "../../components/MemberIcon.vue";
import { useCodexServiceStore } from "../../stores/codexService";
import type { AccountProfileView } from "../../types/accounts";
import { extractErrorMessage } from "../codex-service/format";
import {
  accountState,
  isApiKeyPlan,
  isProfileAbnormal,
  labels,
  limitRemainingPercent,
  localizedLimitLabel,
  planBadge,
  planBadgeColor,
} from "./profile-format";

const visible = defineModel<boolean>("visible", { default: false });

const props = defineProps<{
  profiles: AccountProfileView[];
}>();

const serviceStore = useCodexServiceStore();
const search = ref("");
const selectedIds = ref<string[]>([]);
const restrictFree = ref(false);
const saving = ref(false);

const col = computed(() => serviceStore.state?.collection ?? null);

watch(visible, (open) => {
  if (!open) return;
  search.value = "";
  selectedIds.value = [...(col.value?.accountIds ?? [])];
  restrictFree.value = Boolean(col.value?.restrictFreeAccounts);
});

const filteredProfiles = computed(() => {
  const query = search.value.trim().toLowerCase();
  if (!query) return props.profiles;
  return props.profiles.filter((p) =>
    [p.alias, p.summary.email, p.summary.plan, p.apiConfig?.baseUrl, p.note]
      .some((v) => String(v || "").toLowerCase().includes(query)),
  );
});

function toggleMember(id: string, checked: boolean): void {
  if (checked) {
    if (!selectedIds.value.includes(id)) selectedIds.value.push(id);
  } else {
    selectedIds.value = selectedIds.value.filter((item) => item !== id);
  }
}

function selectAllFiltered(): void {
  const next = new Set(selectedIds.value);
  for (const p of filteredProfiles.value) next.add(p.id);
  selectedIds.value = [...next];
}

function selectAvailableOnly(): void {
  selectedIds.value = props.profiles
    .filter((p) => p.enabled && accountState(p) === labels.available)
    .map((p) => p.id);
}

function formatQuickQuotas(profile: AccountProfileView): string {
  if (profile.apiConfig) return profile.apiConfig.model || "API 源";
  const parts = (profile.usage.detectedLimits ?? [])
    .slice(0, 2)
    .map((limit) => {
      const pct = limitRemainingPercent(limit);
      if (pct == null) return "";
      const lbl = localizedLimitLabel(limit.label || limit.window);
      return `${lbl === labels.fiveHours ? "5h" : lbl === labels.oneWeek ? "周" : lbl} ${pct}%`;
    })
    .filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : "待探测";
}

async function handleSave(): Promise<void> {
  if (saving.value) return;
  saving.value = true;
  try {
    await serviceStore.saveMembers(selectedIds.value, restrictFree.value);
    Message.success(`API 账号池成员已更新（共 ${selectedIds.value.length} 个）`);
    visible.value = false;
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="管理 API 账号池成员"
    :width="'min(560px, 100vw)'"
    :mask-closable="false"
    unmount-on-close
  >
    <div class="api-card-modal-stack">
      <Input v-model:value="search" placeholder="搜索账号别名、邮箱或套餐" clearable>
        <template #prefix><Search :size="14" /></template>
      </Input>

      <div class="api-members-toolbar">
        <div class="api-members-toolbar__btns">
          <Button size="small" @click="selectAllFiltered">全选</Button>
          <Button size="small" @click="selectAvailableOnly">仅选可用</Button>
          <Button size="small" @click="selectedIds = []">清空</Button>
        </div>
        <label class="api-members-toolbar__switch">
          <span>跳过 Free 账号</span>
          <Switch v-model:checked="restrictFree" />
        </label>
      </div>

      <Empty v-if="!filteredProfiles.length" :description="profiles.length ? '没有匹配的账号' : '请先在账号页添加账号'" />

      <div v-else class="api-members-pick-list">
        <label
          v-for="p in filteredProfiles"
          :key="p.id"
          class="api-members-pick-row"
          :class="{
            'is-selected': selectedIds.includes(p.id),
            'is-abnormal': isProfileAbnormal(p),
          }"
        >
          <div class="api-members-pick-row__left">
            <Checkbox
              :value="p.id"
              :checked="selectedIds.includes(p.id)"
              @change="checked => toggleMember(p.id, checked)"
            />
            <div class="api-members-pick-row__info">
              <strong :title="p.alias">{{ p.alias }}</strong>
              <small :title="p.summary.email || p.apiConfig?.baseUrl || ''">
                {{ p.summary.email || p.apiConfig?.baseUrl || "未识别身份" }}
              </small>
            </div>
          </div>
          <div class="api-members-pick-row__right">
            <span class="api-members-pick-row__quota">{{ formatQuickQuotas(p) }}</span>
            <Tag size="small" :color="p.apiConfig ? 'cyan' : planBadgeColor(p)">
              <template v-if="!p.apiConfig && !isApiKeyPlan(p.summary.plan)" #icon><MemberIcon /></template>
              {{ p.apiConfig ? "API 源" : planBadge(p) }}
            </Tag>
          </div>
        </label>
      </div>
    </div>

    <template #footer>
      <Button type="primary" :loading="saving" @click="handleSave">
        保存成员（{{ selectedIds.length }}）
      </Button>
      <Button :disabled="saving" @click="visible = false">取消</Button>
    </template>
  </Drawer>
</template>
