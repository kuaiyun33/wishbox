<script setup lang="ts">
import { computed } from "vue";
import { getChineseDurationParts } from "./duration-format";

const props = withDefaults(
  defineProps<{
    seconds?: number | null;
    suffix?: string;
    fallback?: string;
  }>(),
  {
    seconds: null,
    suffix: "",
    fallback: "-",
  },
);

const parts = computed(() =>
  props.seconds != null ? getChineseDurationParts(props.seconds) : { segments: [], text: "" },
);

const fallbackText = computed(() => parts.value.text || props.fallback);
</script>

<template>
  <span class="account-duration">
    <template v-if="parts.segments.length">
      <span class="account-duration__segs">
        <span
          v-for="seg in parts.segments"
          :key="seg.unit"
          class="account-duration__seg"
        >
          <span class="account-duration__num">{{ seg.value }}</span>
          <span class="account-duration__unit">{{ seg.unit }}</span>
        </span>
      </span>
      <span v-if="suffix" class="account-duration__suffix">{{ suffix }}</span>
    </template>
    <span v-else class="account-duration__text">{{ fallbackText }}</span>
  </span>
</template>
