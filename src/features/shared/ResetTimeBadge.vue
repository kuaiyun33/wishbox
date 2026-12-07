<script setup lang="ts">
import { VuiTooltip as Tooltip } from "vueui";
import { computed, useAttrs } from "vue";
import DurationText from "./DurationText.vue";
import { buildResetTimeDisplay } from "./duration-format";

defineOptions({ inheritAttrs: false });
const attrs = useAttrs();

const props = withDefaults(
  defineProps<{
    resetAt?: string | null;
    nowMs?: number;
    percentage?: number;
    blockedByWeekly?: boolean;
    showWaitingWhenFull?: boolean;
    emptyText?: string;
    tooltipPrefix?: string;
    align?: "start" | "end";
  }>(),
  {
    resetAt: null,
    nowMs: undefined,
    percentage: undefined,
    blockedByWeekly: false,
    showWaitingWhenFull: false,
    emptyText: "重置时间未知",
    tooltipPrefix: "重置时间：",
    align: "end",
  },
);

const info = computed(() =>
  buildResetTimeDisplay(props.resetAt, props.nowMs ?? Date.now(), {
    percentage: props.percentage,
    blockedByWeekly: props.blockedByWeekly,
    showWaitingWhenFull: props.showWaitingWhenFull,
    emptyText: props.emptyText,
  }),
);

const tooltipContent = computed(() => {
  if (!info.value.fullDateTime) return "";
  if (info.value.state === "waiting") return info.value.fullDateTime;
  return `${props.tooltipPrefix}${info.value.fullDateTime}`;
});
</script>

<template>
  <Tooltip v-if="tooltipContent" :content="tooltipContent">
    <span v-bind="attrs" class="account-reset" :class="[`is-${info.state}`, `account-reset--${align}`]">
      <template v-if="info.absolute">
        <span class="account-reset__abs">{{ info.absolute }}</span>
        <span v-if="info.countdownText" class="account-reset__pill">
          <DurationText
            v-if="info.remainingSeconds != null"
            :seconds="info.remainingSeconds"
            suffix="后"
          />
          <span v-else>{{ info.countdownText }}</span>
        </span>
      </template>
      <span v-else class="account-reset__fallback">{{ info.fallbackText }}</span>
    </span>
  </Tooltip>
  <span v-else v-bind="attrs" class="account-reset" :class="[`is-${info.state}`, `account-reset--${align}`]">
    <template v-if="info.absolute">
      <span class="account-reset__abs">{{ info.absolute }}</span>
      <span v-if="info.countdownText" class="account-reset__pill">
        <DurationText
          v-if="info.remainingSeconds != null"
          :seconds="info.remainingSeconds"
          suffix="后"
        />
        <span v-else>{{ info.countdownText }}</span>
      </span>
    </template>
    <span v-else class="account-reset__fallback">{{ info.fallbackText }}</span>
  </span>
</template>
