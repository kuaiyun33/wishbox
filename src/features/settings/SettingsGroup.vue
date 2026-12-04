<script setup lang="ts">
import "./settings-group.less";

defineProps<{
  title?: string;
}>();
</script>

<template>
  <section class="settings-group">
    <div v-if="title || $slots.actions" class="settings-group__header">
      <h2 v-if="title" class="settings-group__title">{{ title }}</h2>
      <div v-if="$slots.actions" class="settings-group__actions">
        <slot name="actions" />
      </div>
    </div>
    <div v-if="$slots.default" class="settings-group__list">
      <slot />
    </div>
  </section>
</template>
