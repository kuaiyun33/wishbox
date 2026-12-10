<template>
  <VueDraggable
    v-model="internalList"
    :tag="props.tag"
    :class="[
      'tb-sortable-list',
      props.listClass,
      {
        'is-draggable': !props.disabled && internalList.length > 1 && !props.handle,
        'is-sorting': isDragging,
      },
    ]"
    :disabled="props.disabled || internalList.length < 2"
    :handle="props.handle"
    :filter="props.filter"
    :prevent-on-filter="false"
    :animation="props.animation"
    easing="cubic-bezier(0.22, 1, 0.36, 1)"
    :force-fallback="true"
    :fallback-on-body="true"
    :fallback-tolerance="4"
    :scroll="true"
    :bubble-scroll="true"
    ghost-class="tb-sortable-ghost"
    chosen-class="tb-sortable-chosen"
    drag-class="tb-sortable-drag"
    fallback-class="tb-sortable-fallback"
    @start="onStart"
    @end="onEnd"
    @update="onUpdate"
  >
    <div
      v-for="(item, index) in internalList"
      :key="props.itemKey(item, index)"
      class="tb-sortable-item"
      :class="resolveItemClass(item, index)"
    >
      <slot :item="item" :index="index" :dragging="isDragging" />
    </div>
  </VueDraggable>
</template>

<script lang="ts" src="./MemoCategoryList.ts"></script>
<style src="./memo-category-list.css"></style>
