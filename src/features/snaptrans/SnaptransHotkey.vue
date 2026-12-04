<script setup lang="ts">
import { VuiAlert, VuiDropdownMenu, type DropdownMenuItem } from "vueui";
import { Ellipsis } from "@lucide/vue";
import { computed, onBeforeUnmount, ref } from "vue";
import type { HotkeyStatus } from "../../types/snaptrans";
import SettingsRow from "../settings/SettingsRow.vue";
import { acceleratorKeys } from "./accelerator";
import "./snaptrans-hotkey.less";

const props = withDefaults(
  defineProps<{
    status: HotkeyStatus | null;
    saving: boolean;
    /** 行首文字，设置页 4 个槽位各传一个 */
    label?: string;
    /** 进入录键前先问一次，返回 true 才录；不传时直接录（截图翻译页的原行为） */
    beforeRecord?: () => Promise<boolean>;
  }>(),
  { label: "快捷键" },
);

const emit = defineEmits<{
  change: [accelerator: string | null];
  reset: [];
  /** 进入 / 退出录键态，设置页用来暂停全局快捷键（settings.md §5 settings_suspend_hotkeys） */
  recording: [active: boolean];
}>();

/** 是否正在等用户按新组合 */
const recording = ref(false);
/** 是否正在等 beforeRecord 的答复 */
const preparing = ref(false);
let disposed = false;

/**
 * 键盘码换成快捷键字符串里的主键
 *
 * 注：global-hotkey 0.8.0 src/hotkey.rs 按大写比较，KeyA / Digit2 / F1 / ArrowUp / Space 这类 code 都能解析；
 * 字母和数字写成 "A"、"2"，和默认值 "Shift+Command+2" 的写法一致
 */
function mainKey(code: string): string | null {
  if (/^Key[A-Z]$/.test(code)) {
    return code.slice(3);
  }
  if (/^Digit[0-9]$/.test(code)) {
    return code.slice(5);
  }
  if (["ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight"].includes(code)) {
    return null;
  }
  return code;
}

function onKeydown(event: KeyboardEvent): void {
  if (!recording.value) {
    return;
  }
  event.preventDefault();
  event.stopPropagation();
  if (event.code === "Escape" && !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey) {
    stopRecording();
    return;
  }
  const key = mainKey(event.code);
  if (!key) {
    return;
  }
  const parts: string[] = [];
  if (event.ctrlKey) parts.push("Control");
  if (event.altKey) parts.push("Alt");
  if (event.shiftKey) parts.push("Shift");
  if (event.metaKey) parts.push("Command");
  if (parts.length === 0) {
    // 注：没有修饰键的单键会抢走全局输入，不接受
    return;
  }
  stopRecording();
  emit("change", [...parts, key].join("+"));
}

async function startRecording(): Promise<void> {
  if (preparing.value) {
    return;
  }
  if (props.beforeRecord) {
    preparing.value = true;
    let allowed = false;
    try {
      allowed = await props.beforeRecord();
    } catch {
      allowed = false;
    } finally {
      preparing.value = false;
    }
    if (!allowed || disposed) {
      return;
    }
  }
  recording.value = true;
  window.addEventListener("keydown", onKeydown, true);
  emit("recording", true);
}

function stopRecording(): void {
  const wasRecording = recording.value;
  recording.value = false;
  window.removeEventListener("keydown", onKeydown, true);
  if (wasRecording) {
    emit("recording", false);
  }
}

onBeforeUnmount(() => {
  disposed = true;
  stopRecording();
});

function clear(): void {
  stopRecording();
  emit("change", null);
}

function reset(): void {
  stopRecording();
  emit("reset");
}

/**
 * 红色错误只在后端给了 error 时显示（系统注册失败、后端已回滚）
 *
 * 注：registered = false 且 error 为空是暂停录键等正常状态（后端 52f1120 settings/hotkeys.rs status_set），不当错误
 */
function errorText(): string | null {
  return props.status?.error ?? null;
}

/** 快捷键菜单支持录制、清空与恢复默认。 */
const menus = computed<DropdownMenuItem[]>(() => [
  {
    value: "edit",
    label: recording.value ? "取消录制" : "修改快捷键",
    icon: recording.value ? "v-x" : "v-keyboard",
  },
  { value: "clear", label: "清空", icon: "v-trash", disabled: props.saving },
  { value: "reset", label: "恢复默认", icon: "v-rotate-ccw", disabled: props.saving },
]);

function onMenu(value: string): void {
  if (value === "edit") {
    toggleRecording();
  } else if (value === "clear") {
    clear();
  } else if (value === "reset") {
    reset();
  }
}

/**
 * 原「修改 / 取消」按钮的行为：录键中再点 = 取消，否则开始录键
 *
 * 注：原按钮 :loading="saving || preparing" 时点不动，这里同样拦下
 *
 * @returns void
 */
function toggleRecording(): void {
  if (props.saving || preparing.value) {
    return;
  }
  if (recording.value) {
    stopRecording();
  } else {
    void startRecording();
  }
}

/** 键帽文字（UI 规范 §3.5：键帽保持中性，不再按注册状态上色） */
const keys = computed(() => (props.status?.accelerator ? acceleratorKeys(props.status.accelerator) : []));
</script>

<template>
  <!-- 截图翻译页 v2：右侧只显示键帽（未设置为「点击录制」），点它进入录键；最右 ⋯ 菜单含修改/清空/恢复默认 -->
  <SettingsRow class="snaptrans-hotkey" :label="label">
    <button
      v-if="recording"
      type="button"
      class="snaptrans-hotkey__recording"
      :aria-label="`取消录制${label}快捷键`"
      @click="toggleRecording"
    >
      请按下新的组合键，Esc 取消
    </button>
    <button
      v-else
      type="button"
      class="snaptrans-hotkey__trigger"
      :class="{ 'snaptrans-hotkey__trigger--busy': saving || preparing }"
      :disabled="saving || preparing"
      :title="status?.accelerator ?? undefined"
      :aria-label="`修改${label}快捷键`"
      @click="toggleRecording"
    >
      <template v-if="status?.accelerator">
        <!-- 组合键合成一整块胶囊（如「⇧⌘2」），样式同「点击录制」 -->
        <span class="snaptrans-hotkey__cap snaptrans-hotkey__cap--combo">{{ keys.join("") }}</span>
        <span v-if="!status.registered && !status.error" class="snaptrans-hotkey__note">（未生效）</span>
      </template>
      <span v-else class="snaptrans-hotkey__cap snaptrans-hotkey__cap--empty">点击录制</span>
    </button>
    <VuiDropdownMenu :menus="menus" :disabled="saving || preparing" @select="onMenu">
      <template #label>
        <span class="wishbox-hotkey-menu-icon" :title="`${label}快捷键更多操作`"><Ellipsis :size="16" aria-hidden="true" /><span class="wishbox-sr-only">{{ label }}快捷键更多操作</span></span>
      </template>
    </VuiDropdownMenu>
    <template v-if="errorText()" #extra>
      <VuiAlert type="danger" :closable="false" flex :message="errorText() ?? undefined" />
    </template>
  </SettingsRow>
</template>
