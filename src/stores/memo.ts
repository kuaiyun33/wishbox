import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { defineStore } from "pinia";
import { ref } from "vue";
import type {
  MemoCategory,
  MemoExportResult,
  MemoImportResult,
  MemoItem,
  MemoSnapshot,
  SaveCategoryInput,
  SaveMemoInput,
  SaveMemoResult,
} from "../types/memo";

const FALLBACK_KEY = "wishbox.memo.browser_fallback.v1";

function loadFallback(): MemoSnapshot {
  try {
    const raw = localStorage.getItem(FALLBACK_KEY);
    if (raw) return JSON.parse(raw) as MemoSnapshot;
  } catch {
    // ignore
  }
  const now = Date.now();
  const initial: MemoSnapshot = {
    categories: [
      { id: "cat_work", name: "工作", color: "#22a055", icon: "briefcase", sortOrder: 0, createdAt: now, updatedAt: now },
      { id: "cat_todo", name: "待办", color: "#3b82f6", icon: "check-square", sortOrder: 1, createdAt: now, updatedAt: now },
      { id: "cat_idea", name: "灵感", color: "#f59e0b", icon: "lightbulb", sortOrder: 2, createdAt: now, updatedAt: now },
      { id: "cat_snippet", name: "代码片段", color: "#8b5cf6", icon: "code", sortOrder: 3, createdAt: now, updatedAt: now },
    ],
    memos: [
      {
        id: "memo_welcome",
        categoryId: "cat_work",
        title: "欢迎使用分类备忘录",
        content:
          "# 欢迎使用随心百宝备忘录\n\n支持 **自定义分类拖拽排序**、富文本排版（兼顾 Markdown 快捷输入）、可勾选待办清单与本地持久化。\n\n- [x] 新建、编辑、配色、拖拽排序、删除分类\n- [ ] 使用 `⌘N` 快速记一条备忘\n- [ ] 直接点击复选框勾选待办项\n",
        tags: ["使用指南", "技巧"],
        color: "default",
        pinned: true,
        deletedAt: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    dataDir: "localStorage (预览模式)",
  };
  saveFallback(initial);
  return initial;
}

function saveFallback(snap: MemoSnapshot): void {
  try {
    localStorage.setItem(FALLBACK_KEY, JSON.stringify(snap));
  } catch {
    // ignore
  }
}

export const useMemoStore = defineStore("memo", () => {
  const categories = ref<MemoCategory[]>([]);
  const memos = ref<MemoItem[]>([]);
  const dataDir = ref("");
  const loaded = ref(false);
  const loading = ref(false);
  const error = ref("");
  let unlisten: UnlistenFn | null = null;
  let lastLocalApplyAt = 0;

  function applySnapshot(snap: MemoSnapshot, fromMutation = false): void {
    if (fromMutation) lastLocalApplyAt = Date.now();
    categories.value = [...snap.categories].sort((a, b) => a.sortOrder - b.sortOrder || a.createdAt - b.createdAt);
    memos.value = [...snap.memos].sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updatedAt - a.updatedAt);
    dataDir.value = snap.dataDir;
    loaded.value = true;
    error.value = "";
  }

  async function load(): Promise<void> {
    loading.value = true;
    try {
      if (!isTauri()) {
        applySnapshot(loadFallback());
        return;
      }
      const snap = await invoke<MemoSnapshot>("memo_snapshot");
      applySnapshot(snap);
    } catch (e) {
      error.value = String(e);
      throw e;
    } finally {
      loading.value = false;
    }
  }

  async function ensureListening(): Promise<void> {
    if (!isTauri() || unlisten) return;
    unlisten = await listen("memo://updated", () => {
      // Skip immediate echo emitted by our own mutation command that already returned MemoSnapshot
      if (Date.now() - lastLocalApplyAt < 600) return;
      void load().catch(() => {});
    });
  }

  async function saveCategory(input: SaveCategoryInput): Promise<void> {
    if (!isTauri()) {
      const snap = loadFallback();
      const name = input.name.trim();
      if (!name) throw new Error("分类名称不能为空");
      const now = Date.now();
      if (input.id) {
        const hit = snap.categories.find((c) => c.id === input.id);
        if (hit) {
          hit.name = name;
          hit.color = input.color || hit.color;
          hit.icon = input.icon || hit.icon;
          hit.updatedAt = now;
        }
      } else {
        snap.categories.push({
          id: `cat_${now}_${Math.random().toString(36).slice(2, 6)}`,
          name,
          color: input.color || "#22a055",
          icon: input.icon || "folder",
          sortOrder: snap.categories.length,
          createdAt: now,
          updatedAt: now,
        });
      }
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_save_category", { input });
    applySnapshot(snap, true);
  }

  async function reorderCategories(ids: string[]): Promise<void> {
    if (!isTauri()) {
      const snap = loadFallback();
      ids.forEach((id, idx) => {
        const c = snap.categories.find((x) => x.id === id);
        if (c) c.sortOrder = idx;
      });
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_reorder_categories", { ids });
    applySnapshot(snap, true);
  }

  async function deleteCategory(id: string, moveToCategoryId: string | null): Promise<void> {
    if (!isTauri()) {
      const snap = loadFallback();
      snap.memos.forEach((m) => {
        if (m.categoryId === id) m.categoryId = moveToCategoryId;
      });
      snap.categories = snap.categories.filter((c) => c.id !== id);
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_delete_category", {
      id,
      moveToCategoryId,
    });
    applySnapshot(snap, true);
  }

  async function saveItem(input: SaveMemoInput): Promise<MemoItem> {
    if (!isTauri()) {
      const snap = loadFallback();
      const now = Date.now();
      let item: MemoItem;
      const existing = input.id ? snap.memos.find((m) => m.id === input.id) : undefined;
      if (existing) {
        const nextTitle = input.title.trim();
        const nextColor = input.color || "default";
        const nextPinned = input.pinned !== undefined ? input.pinned : existing.pinned;
        const sameTags =
          existing.tags.length === input.tags.length &&
          existing.tags.every((t, i) => t === input.tags[i]);
        const unchanged =
          existing.categoryId === input.categoryId &&
          existing.title.trim() === nextTitle &&
          existing.content === input.content &&
          sameTags &&
          (existing.color || "default") === nextColor &&
          existing.pinned === nextPinned;
        if (unchanged) {
          return { ...existing };
        }
        existing.categoryId = input.categoryId;
        existing.title = nextTitle;
        existing.content = input.content;
        existing.tags = [...input.tags];
        existing.color = nextColor;
        existing.pinned = nextPinned;
        existing.updatedAt = now;
        item = { ...existing };
      } else {
        item = {
          id: input.id || `memo_${now}_${Math.random().toString(36).slice(2, 6)}`,
          categoryId: input.categoryId,
          title: input.title.trim(),
          content: input.content,
          tags: input.tags,
          color: input.color || "default",
          pinned: input.pinned ?? false,
          deletedAt: null,
          createdAt: now,
          updatedAt: now,
        };
        snap.memos.unshift(item);
      }
      saveFallback(snap);
      applySnapshot(snap);
      return item;
    }
    const res = await invoke<SaveMemoResult>("memo_save_item", { input });
    applySnapshot(res.snapshot, true);
    return res.item;
  }

  async function togglePin(id: string, pinned: boolean): Promise<void> {
    if (!isTauri()) {
      const snap = loadFallback();
      const hit = snap.memos.find((m) => m.id === id);
      if (hit) {
        hit.pinned = pinned;
      }
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_toggle_pin", { id, pinned });
    applySnapshot(snap, true);
  }

  async function moveCategory(ids: string[], categoryId: string | null): Promise<void> {
    if (!ids.length) return;
    if (!isTauri()) {
      const snap = loadFallback();
      const set = new Set(ids);
      const now = Date.now();
      snap.memos.forEach((m) => {
        if (set.has(m.id)) {
          m.categoryId = categoryId;
          m.updatedAt = now;
        }
      });
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_move_category", { ids, categoryId });
    applySnapshot(snap, true);
  }

  async function trashItems(ids: string[]): Promise<void> {
    if (!ids.length) return;
    if (!isTauri()) {
      const snap = loadFallback();
      const set = new Set(ids);
      const now = Date.now();
      snap.memos.forEach((m) => {
        if (set.has(m.id)) {
          m.deletedAt = now;
          m.pinned = false;
          m.updatedAt = now;
        }
      });
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_trash_items", { ids });
    applySnapshot(snap, true);
  }

  async function restoreItems(ids: string[]): Promise<void> {
    if (!ids.length) return;
    if (!isTauri()) {
      const snap = loadFallback();
      const set = new Set(ids);
      const now = Date.now();
      snap.memos.forEach((m) => {
        if (set.has(m.id)) {
          m.deletedAt = null;
          m.updatedAt = now;
        }
      });
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_restore_items", { ids });
    applySnapshot(snap, true);
  }

  async function deletePermanently(ids: string[]): Promise<void> {
    if (!ids.length) return;
    if (!isTauri()) {
      const snap = loadFallback();
      const set = new Set(ids);
      snap.memos = snap.memos.filter((m) => !set.has(m.id));
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_delete_permanently", { ids });
    applySnapshot(snap, true);
  }

  async function emptyTrash(): Promise<void> {
    if (!isTauri()) {
      const snap = loadFallback();
      snap.memos = snap.memos.filter((m) => m.deletedAt === null);
      saveFallback(snap);
      applySnapshot(snap);
      return;
    }
    const snap = await invoke<MemoSnapshot>("memo_empty_trash");
    applySnapshot(snap, true);
  }

  async function exportJson(path: string): Promise<MemoExportResult> {
    return invoke<MemoExportResult>("memo_export_json", { path });
  }

  async function importJson(path: string, merge = true): Promise<MemoImportResult> {
    const res = await invoke<MemoImportResult>("memo_import_json", { path, merge });
    applySnapshot(res.snapshot, true);
    return res;
  }

  async function exportMarkdown(path: string, content: string): Promise<string> {
    return invoke<string>("memo_export_markdown", { path, content });
  }

  async function openDataDir(): Promise<void> {
    if (!isTauri()) return;
    await invoke("memo_open_data_dir");
  }

  return {
    categories,
    memos,
    dataDir,
    loaded,
    loading,
    error,
    load,
    ensureListening,
    saveCategory,
    reorderCategories,
    deleteCategory,
    saveItem,
    togglePin,
    moveCategory,
    trashItems,
    restoreItems,
    deletePermanently,
    emptyTrash,
    exportJson,
    importJson,
    exportMarkdown,
    openDataDir,
  };
});
