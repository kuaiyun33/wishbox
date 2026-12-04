<script setup lang="ts">
/**
 * 分组列表里的一行：标签左对齐、控件右对齐，最小高 --app-list-row-height（44），行间 1px 分隔线
 *
 * 插槽：default = 右侧控件；extra = 行下方整宽内容（如错误提示）
 */
defineProps<{
  label: string;
  /** 控件区可伸展（flex: 1），给滑条这类要随宽度伸缩的控件；默认按内容收缩 */
  stretch?: boolean;
}>();
</script>

<template>
  <div class="settings-row">
    <div class="settings-row__main">
      <span class="settings-row__label">{{ label }}</span>
      <div class="settings-row__control" :class="{ 'settings-row__control--stretch': stretch }">
        <slot />
      </div>
    </div>
    <div v-if="$slots.extra" class="settings-row__extra">
      <slot name="extra" />
    </div>
  </div>
</template>
