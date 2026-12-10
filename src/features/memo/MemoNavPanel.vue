<script setup lang="ts">
import {
  Download,
  FileText,
  FolderOpen,
  GripVertical,
  Hash,
  Inbox,
  ListTodo,
  Pencil,
  Pin,
  Plus,
  Trash2,
  Upload,
  X,
} from "@lucide/vue";
import type { Component } from "vue";
import type { MemoCategory } from "../../types/memo";
import MemoCategoryList from "./MemoCategoryList.vue";

export type MemoSmartFilter = "all" | "pinned" | "todo" | "uncategorized" | "trash";
export type MemoFilterKey = MemoSmartFilter | `cat:${string}`;
type CategoryRowClass = string | Record<string, boolean> | Array<string | Record<string, boolean>>;

const props = defineProps<{
  drawer?: boolean;
  activeFilter: MemoFilterKey;
  activeTag: string;
  categories: MemoCategory[];
  counts: {
    all: number;
    pinned: number;
    todo: number;
    uncategorized: number;
    trash: number;
    byCat: Record<string, number>;
  };
  allTags: { name: string; count: number }[];
  categoryKey: (category: MemoCategory) => string;
  categoryRowClass: (category: MemoCategory) => CategoryRowClass;
  categoryIconComp: (icon?: string) => Component;
}>();

const emit = defineEmits<{
  close: [];
  selectFilter: [filter: MemoFilterKey, clearTag?: boolean];
  toggleTag: [tag: string];
  clearTag: [];
  createCategory: [];
  editCategory: [category: MemoCategory];
  deleteCategory: [category: MemoCategory];
  reorderCategories: [next: MemoCategory[]];
  exportBackup: [];
  importBackup: [];
  openDataDir: [];
}>();

const smartViews = [
  { id: "all" as const, label: "全部备忘", icon: Inbox, clearTag: true, alwaysShowCount: true },
  { id: "pinned" as const, label: "已置顶", icon: Pin, clearTag: false, alwaysShowCount: false },
  { id: "todo" as const, label: "待办清单", icon: ListTodo, clearTag: false, alwaysShowCount: false },
  { id: "uncategorized" as const, label: "未分类", icon: FileText, clearTag: false, alwaysShowCount: false },
];

function isViewActive(id: (typeof smartViews)[number]["id"]): boolean {
  if (id === "all") return props.activeFilter === "all" && !props.activeTag;
  return props.activeFilter === id;
}
</script>

<template>
  <div class="mm-dir">
    <header v-if="drawer" class="mm-dir__head">
      <span class="mm-dir__title">视图与分类</span>
      <button
        type="button"
        class="mm-bare-btn"
        title="关闭"
        aria-label="关闭导航抽屉"
        @click="emit('close')"
      >
        <X :size="15" aria-hidden="true" />
      </button>
    </header>

    <div class="mm-dir__body">
      <!-- 快捷视图：沿用 Transfer 扁平单列导航 -->
      <section class="mm-nav-group" aria-label="快捷视图">
        <div class="mm-nav-group__head">
          <span>视图</span>
        </div>
        <button
          v-for="view in smartViews"
          :key="view.id"
          type="button"
          class="mm-nav-row"
          :class="{ 'is-active': isViewActive(view.id) }"
          @click="emit('selectFilter', view.id, view.clearTag)"
        >
          <span class="mm-nav-row__icon" aria-hidden="true">
            <component :is="view.icon" :size="15" />
          </span>
          <span class="mm-nav-row__label">{{ view.label }}</span>
          <span v-if="view.alwaysShowCount || counts[view.id] > 0" class="mm-nav-row__count">
            {{ counts[view.id] }}
          </span>
        </button>
      </section>

      <!-- 自定义分类 -->
      <section class="mm-nav-group" aria-label="自定义分类">
        <div class="mm-nav-group__head">
          <span>分类 ({{ categories.length }})</span>
          <button
            type="button"
            class="mm-nav-group__add"
            title="新建分类"
            aria-label="新建分类"
            @click="emit('createCategory')"
          >
            <Plus :size="14" aria-hidden="true" />
          </button>
        </div>

        <MemoCategoryList
          v-if="categories.length > 0"
          :model-value="categories"
          :item-key="categoryKey"
          list-class="mm-cat-list"
          :item-class="categoryRowClass"
          @reorder="emit('reorderCategories', $event)"
        >
          <template #default="{ item: cat }">
            <div
              role="button"
              tabindex="0"
              class="mm-cat-row"
              :title="categories.length > 1 ? `${cat.name}（拖拽调整顺序）` : cat.name"
              @click="emit('selectFilter', `cat:${cat.id}`)"
              @keydown.enter="emit('selectFilter', `cat:${cat.id}`)"
            >
              <span class="mm-nav-row__icon" :style="{ color: cat.color }" aria-hidden="true">
                <component :is="categoryIconComp(cat.icon)" :size="15" />
              </span>
              <span class="mm-nav-row__label">{{ cat.name }}</span>
              <span class="mm-nav-row__count mm-cat-row__count">{{ counts.byCat[cat.id] || 0 }}</span>
              <span class="mm-cat-row__ops" data-no-drag @click.stop>
                <GripVertical
                  v-if="categories.length > 1"
                  :size="12"
                  class="tb-drag-handle mm-cat-row__grip"
                  title="拖拽排序"
                  aria-hidden="true"
                />
                <button
                  type="button"
                  class="mm-cat-row__btn"
                  title="编辑分类"
                  aria-label="编辑分类"
                  @click="emit('editCategory', cat)"
                >
                  <Pencil :size="11" aria-hidden="true" />
                </button>
                <button
                  type="button"
                  class="mm-cat-row__btn is-danger"
                  title="删除分类"
                  aria-label="删除分类"
                  @click="emit('deleteCategory', cat)"
                >
                  <Trash2 :size="11" aria-hidden="true" />
                </button>
              </span>
            </div>
          </template>
        </MemoCategoryList>

        <button
          v-else
          type="button"
          class="mm-nav-row mm-nav-row--muted"
          @click="emit('createCategory')"
        >
          <span class="mm-nav-row__icon" aria-hidden="true"><Plus :size="14" /></span>
          <span class="mm-nav-row__label">创建第一个分类</span>
        </button>
      </section>

      <!-- 标签筛选 -->
      <section v-if="allTags.length > 0" class="mm-nav-group" aria-label="标签筛选">
        <div class="mm-nav-group__head">
          <span>标签</span>
          <button
            v-if="activeTag"
            type="button"
            class="mm-nav-group__add"
            title="清除标签筛选"
            aria-label="清除标签筛选"
            @click="emit('clearTag')"
          >
            <X :size="12" aria-hidden="true" />
          </button>
        </div>
        <div class="mm-tag-list">
          <button
            v-for="tag in allTags"
            :key="tag.name"
            type="button"
            class="mm-dir-tag"
            :class="{ 'is-active': activeTag === tag.name }"
            @click="emit('toggleTag', tag.name)"
          >
            <Hash :size="10" aria-hidden="true" />
            <span>{{ tag.name }}</span>
            <em>{{ tag.count }}</em>
          </button>
        </div>
      </section>
    </div>

    <footer class="mm-dir__foot">
      <button
        type="button"
        class="mm-nav-row"
        :class="{ 'is-active': activeFilter === 'trash' }"
        @click="emit('selectFilter', 'trash')"
      >
        <span class="mm-nav-row__icon" aria-hidden="true"><Trash2 :size="15" /></span>
        <span class="mm-nav-row__label">回收站</span>
        <span v-if="counts.trash > 0" class="mm-nav-row__count">{{ counts.trash }}</span>
      </button>

      <div class="mm-dir__tools">
        <button type="button" class="mm-foot-tool" title="导出 JSON 备份" @click="emit('exportBackup')">
          <Download :size="12" aria-hidden="true" />
          <span>导出</span>
        </button>
        <button type="button" class="mm-foot-tool" title="导入 JSON 备份" @click="emit('importBackup')">
          <Upload :size="12" aria-hidden="true" />
          <span>导入</span>
        </button>
        <button type="button" class="mm-foot-tool" title="打开本地数据目录" @click="emit('openDataDir')">
          <FolderOpen :size="12" aria-hidden="true" />
          <span>目录</span>
        </button>
      </div>
    </footer>
  </div>
</template>
