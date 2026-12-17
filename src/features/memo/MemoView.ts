import {
  computed,
  defineComponent,
  nextTick,
  onBeforeUnmount,
  onMounted,
  reactive,
  ref,
  watch,
  type Component,
} from "vue";
import { onBeforeRouteLeave } from "vue-router";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  useContextMenu,
  VuiButton,
  VuiCheckbox,
  VuiContextMenuBase,
  VuiContextMenuItem,
  VuiContextMenuSeparator,
  VuiEmpty,
  VuiInput,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiPopconfirm,
  VuiPopover,
  VuiSelect,
  type SelectValue,
} from "vueui";
import {
  ArrowLeft,
  ArrowUpDown,
  Bookmark,
  BookOpen,
  Briefcase,
  Check,
  CheckSquare,
  ChevronDown,
  Code,
  Copy,
  CopyPlus,
  Download,
  FileText,
  Flame,
  Folder,
  FolderInput,
  Globe,
  Heart,
  KeyRound,
  Layers,
  Lightbulb,
  ListChecks,
  Maximize2,
  Minimize2,
  Palette,
  PanelLeft,
  Pin,
  PinOff,
  Plus,
  RotateCcw,
  Search,
  Star,
  Tag,
  Terminal,
  Trash2,
  X,
} from "@lucide/vue";
import { useMemoStore } from "../../stores/memo";
import { useThemeStore } from "../../stores/theme";
import {
  MEMO_CARD_COLORS,
  MEMO_CATEGORY_COLORS,
  MEMO_CATEGORY_ICONS,
  type MemoCategory,
  type MemoItem,
} from "../../types/memo";
import { notify as message } from "../../utils/notify";
import {
  countChecklistStats,
  htmlToMarkdown,
  memoContentToPlainText,
  stripMarkdownSnippet,
} from "./markdown";
import MemoNavPanel, { type MemoFilterKey } from "./MemoNavPanel.vue";
import MemoRichEditor from "./MemoRichEditor.vue";

type LayoutMode = "wide" | "compact" | "single";
const memoCardMenuId = "wishbox-memo-card-menu";

const CATEGORY_ICON_MAP: Record<string, Component> = {
  folder: Folder,
  briefcase: Briefcase,
  "check-square": CheckSquare,
  lightbulb: Lightbulb,
  code: Code,
  terminal: Terminal,
  bookmark: Bookmark,
  "book-open": BookOpen,
  star: Star,
  key: KeyRound,
  globe: Globe,
  "file-text": FileText,
  flame: Flame,
  tag: Tag,
  layers: Layers,
  heart: Heart,
};

function categoryIconComp(icon?: string): Component {
  return CATEGORY_ICON_MAP[icon || "folder"] || Folder;
}

function cardColorSwatch(colorId?: string): string {
  if (!colorId || colorId === "default") return "";
  return MEMO_CARD_COLORS.find((c) => c.id === colorId)?.swatch ?? "";
}

export default defineComponent({
  name: "MemoView",
  components: {
    ArrowLeft,
    ArrowUpDown,
    Check,
    CheckSquare,
    ChevronDown,
    Copy,
    CopyPlus,
    Download,
    FolderInput,
    ListChecks,
    Maximize2,
    MemoNavPanel,
    MemoRichEditor,
    Minimize2,
    Palette,
    PanelLeft,
    Pin,
    PinOff,
    Plus,
    RotateCcw,
    Search,
    Trash2,
    VuiButton,
    VuiCheckbox,
    VuiContextMenuBase,
    VuiContextMenuItem,
    VuiContextMenuSeparator,
    VuiEmpty,
    VuiInput,
    VuiModalBody,
    VuiModalDialog,
    VuiModalFooter,
    VuiModalHeader,
    VuiPopconfirm,
    VuiPopover,
    VuiSelect,
    X,
  },
  setup() {
    const store = useMemoStore();
    const theme = useThemeStore();
    const contextMenu = useContextMenu({ id: memoCardMenuId });
    const desktop = isTauri();
    const menuMemoId = ref<string | null>(null);
    const menuMemo = computed(() =>
      menuMemoId.value ? store.memos.find((m) => m.id === menuMemoId.value) ?? null : null,
    );
    const singleMoveIds = ref<string[]>([]);
    const pendingDeleteMemo = ref<MemoItem | null>(null);
    const pendingDeleteBusy = ref(false);

    // ── 自适应三档分栏：宽屏三栏、紧凑双栏+抽屉、极窄单栏切换 ──────────────
    const shellRef = ref<HTMLElement | null>(null);
    const sheetPanelRef = ref<HTMLElement | null>(null);
    const layoutMode = ref<LayoutMode>("compact");
    const navDrawerOpen = ref(false);
    const wideNavCollapsed = ref(false);
    const focusEditor = ref(false);
    const singlePane = ref<"list" | "editor">("list");
    const sortPopoverOpen = ref(false);
    const searchPopoverOpen = ref(false);
    const searchPopRef = ref<HTMLElement | null>(null);
    let resizeObserver: ResizeObserver | undefined;

    watch(searchPopoverOpen, (open) => {
      if (!open) return;
      void nextTick(() => {
        window.setTimeout(() => {
          searchPopRef.value?.querySelector("input")?.focus();
        }, 20);
      });
    });

    const showInlineNav = computed(() => layoutMode.value === "wide" && !wideNavCollapsed.value && !focusEditor.value);
    const showListPane = computed(() => (
      layoutMode.value === "single" ? singlePane.value === "list" : !focusEditor.value
    ));
    const showEditorPane = computed(() => (
      layoutMode.value === "single" ? singlePane.value === "editor" : true
    ));

    function toggleCategoryNav(): void {
      if (layoutMode.value === "wide") {
        wideNavCollapsed.value = !wideNavCollapsed.value;
      } else {
        navDrawerOpen.value = !navDrawerOpen.value;
      }
    }

    // 抽屉打开时将焦点落在面板本体，避免首行按钮被自动套上高亮焦点框。
    watch(navDrawerOpen, (open) => {
      if (open) {
        void nextTick(() => sheetPanelRef.value?.focus({ preventScroll: true }));
      }
    });

    // ── 导航与筛选 ───────────────────────────────────────────────────────────
    const activeFilter = ref<MemoFilterKey>("all");
    const activeTag = ref<string>("");
    const search = ref("");
    const sortMode = ref("updated");
    const batchMode = ref(false);
    const batchIds = ref<string[]>([]);
    const optimisticCategories = ref<MemoCategory[] | null>(null);
    const displayCategories = computed(() => optimisticCategories.value ?? store.categories);
    const categoryKey = (category: MemoCategory) => category.id;
    const categoryRowClass = (category: MemoCategory) => [
      "mm-cat-item",
      { "is-active": activeFilter.value === `cat:${category.id}` },
    ];

    function handleSelectFilter(filter: MemoFilterKey, clearTag = false): void {
      activeFilter.value = filter;
      if (clearTag) activeTag.value = "";
      navDrawerOpen.value = false;
      if (layoutMode.value === "single") singlePane.value = "list";
    }

    function handleToggleTag(tag: string): void {
      activeTag.value = activeTag.value === tag ? "" : tag;
      navDrawerOpen.value = false;
      if (layoutMode.value === "single") singlePane.value = "list";
    }

    // ── 当前编辑草稿 ─────────────────────────────────────────────────────────
    const selectedId = ref<string>("");
    const draft = reactive({
      id: "",
      categoryId: null as string | null,
      title: "",
      content: "",
      tags: [] as string[],
      color: "default",
      pinned: false,
    });
    const newTagText = ref("");
    const richEditorRef = ref<InstanceType<typeof MemoRichEditor> | null>(null);
    let autosaveTimer: number | undefined;
    let hydrating = false;
    let draftRev = 0;
    let saveInFlight: Promise<boolean> | null = null;
    let selectionRequest = 0;
    let lastAutoSaveToastAt = 0;

    // ── 分类与批量弹窗 ───────────────────────────────────────────────────────
    const catModal = reactive({
      show: false,
      id: null as string | null,
      name: "",
      color: "#22a055",
      icon: "folder",
      saving: false,
    });

    const deleteCatModal = reactive({
      show: false,
      category: null as MemoCategory | null,
      moveTo: "__none__",
      deleting: false,
    });

    const batchMoveModal = reactive({
      show: false,
      target: "__none__",
      moving: false,
    });

    // ── 派生数据 ─────────────────────────────────────────────────────────────
    const categoryMap = computed(() => {
      const m = new Map<string, MemoCategory>();
      for (const c of store.categories) m.set(c.id, c);
      return m;
    });

    const activeCategory = computed(() => (
      activeFilter.value.startsWith("cat:")
        ? categoryMap.value.get(activeFilter.value.slice(4)) ?? null
        : null
    ));

    const activeColorSwatch = computed(() => cardColorSwatch(draft.color));

    const activeMemos = computed(() => store.memos.filter((m) => m.deletedAt === null));
    const trashedMemos = computed(() => store.memos.filter((m) => m.deletedAt !== null));

    const counts = computed(() => {
      const byCat: Record<string, number> = {};
      let pinned = 0;
      let todo = 0;
      let uncategorized = 0;
      for (const m of activeMemos.value) {
        if (m.pinned) pinned += 1;
        if (countChecklistStats(m.content).total > 0) todo += 1;
        if (!m.categoryId || !categoryMap.value.has(m.categoryId)) {
          uncategorized += 1;
        } else {
          byCat[m.categoryId] = (byCat[m.categoryId] || 0) + 1;
        }
      }
      return {
        all: activeMemos.value.length,
        pinned,
        todo,
        uncategorized,
        trash: trashedMemos.value.length,
        byCat,
      };
    });

    const allTags = computed(() => {
      const map = new Map<string, number>();
      for (const m of activeMemos.value) {
        for (const t of m.tags) {
          map.set(t, (map.get(t) || 0) + 1);
        }
      }
      return [...map.entries()]
        .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0], "zh-CN"))
        .map(([name, count]) => ({ name, count }));
    });

    const currentHeading = computed(() => {
      const f = activeFilter.value;
      if (f === "all") return "全部备忘";
      if (f === "pinned") return "已置顶";
      if (f === "todo") return "待办清单";
      if (f === "uncategorized") return "未分类";
      if (f === "trash") return "回收站";
      return categoryMap.value.get(f.slice(4))?.name || "分类";
    });

    const sortOptions = [
      { label: "最近更新", value: "updated" },
      { label: "创建时间", value: "created" },
      { label: "标题排序", value: "title" },
    ];

    const currentSortLabel = computed(() => (
      sortOptions.find((opt) => opt.value === sortMode.value)?.label ?? "最近更新"
    ));

    const filteredMemos = computed(() => {
      const f = activeFilter.value;
      let list = f === "trash" ? [...trashedMemos.value] : [...activeMemos.value];
      if (f === "pinned") list = list.filter((m) => m.pinned);
      else if (f === "todo") list = list.filter((m) => countChecklistStats(m.content).total > 0);
      else if (f === "uncategorized") list = list.filter((m) => !m.categoryId || !categoryMap.value.has(m.categoryId));
      else if (f.startsWith("cat:")) {
        const cid = f.slice(4);
        list = list.filter((m) => m.categoryId === cid);
      }

      if (activeTag.value && f !== "trash") {
        list = list.filter((m) => m.tags.includes(activeTag.value));
      }

      const q = search.value.trim().toLowerCase();
      if (q) {
        list = list.filter((m) => {
          const catName = m.categoryId ? categoryMap.value.get(m.categoryId)?.name || "" : "";
          return (
            m.title.toLowerCase().includes(q) ||
            memoContentToPlainText(m.content).toLowerCase().includes(q) ||
            catName.toLowerCase().includes(q) ||
            m.tags.some((t) => t.toLowerCase().includes(q))
          );
        });
      }

      list.sort((a, b) => {
        if (f !== "trash" && a.pinned !== b.pinned) return a.pinned ? -1 : 1;
        if (sortMode.value === "created") return b.createdAt - a.createdAt;
        if (sortMode.value === "title") {
          return displayTitle(a).localeCompare(displayTitle(b), "zh-CN");
        }
        return b.updatedAt - a.updatedAt;
      });
      return list;
    });

    const selectedMemo = computed<MemoItem | null>(
      () => store.memos.find((m) => m.id === selectedId.value) ?? null,
    );

    const isViewingTrash = computed(() => selectedMemo.value?.deletedAt != null);

    const categorySelectOptions = computed(() => [
      { label: "未分类", value: "__none__", color: "#71717a" },
      ...store.categories.map((c) => ({ label: c.name, value: c.id, color: c.color })),
    ]);

    const draftPlainText = computed(() => memoContentToPlainText(draft.content));
    const draftTaskStats = computed(() => countChecklistStats(draft.content));
    const draftCharCount = computed(() => draftPlainText.value.replace(/\s/g, "").length);
    const draftLineCount = computed(() => (draftPlainText.value ? draftPlainText.value.split(/\r?\n/).length : 0));

    // ── 工具函数 ─────────────────────────────────────────────────────────────
    function displayTitle(m: MemoItem): string {
      if (m.title.trim()) return m.title.trim();
      const firstLine = memoContentToPlainText(m.content)
        .split(/\r?\n/)
        .map((l) => l.replace(/^\s*(?:#{1,6}\s+|[-*+]\s+(?:\[[ xX]\]\s+)?|\[[ xX]\]\s+|>\s?)/, "").trim())
        .find(Boolean);
      return firstLine ? firstLine.slice(0, 42) : "未命名备忘";
    }

    function formatRelTime(ts: number): string {
      const diff = Date.now() - ts;
      if (diff < 60_000) return "刚刚";
      if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
      if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`;
      const d = new Date(ts);
      const now = new Date();
      const sameYear = d.getFullYear() === now.getFullYear();
      const mm = String(d.getMonth() + 1).padStart(2, "0");
      const dd = String(d.getDate()).padStart(2, "0");
      return sameYear ? `${mm}-${dd}` : `${d.getFullYear()}-${mm}-${dd}`;
    }

    function formatCompactTime(ts: number): string {
      const d = new Date(ts);
      const sameYear = d.getFullYear() === new Date().getFullYear();
      return d.toLocaleString("zh-CN", {
        ...(sameYear ? {} : { year: "numeric" }),
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      });
    }

    function formatFullTime(ts: number): string {
      return new Date(ts).toLocaleString("zh-CN", {
        year: "numeric",
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      });
    }

    function normalizeMemoCategoryId(catId: string | null | undefined): string | null {
      return catId && categoryMap.value.has(catId) ? catId : null;
    }

    function isDraftChanged(memo: MemoItem | null): boolean {
      if (!memo) return false;
      if (draft.title.trim() !== memo.title.trim()) return true;
      if (draft.content !== memo.content) return true;
      if (normalizeMemoCategoryId(draft.categoryId) !== normalizeMemoCategoryId(memo.categoryId)) {
        return true;
      }
      if ((draft.color || "default") !== (memo.color || "default")) return true;
      if (draft.pinned !== memo.pinned) return true;
      if (draft.tags.length !== memo.tags.length) return true;
      for (let i = 0; i < draft.tags.length; i += 1) {
        if (draft.tags[i] !== memo.tags[i]) return true;
      }
      return false;
    }

    function hydrateDraft(item: MemoItem | null): void {
      window.clearTimeout(autosaveTimer);
      autosaveTimer = undefined;
      hydrating = true;
      if (!item) {
        draft.id = "";
        draft.categoryId = null;
        draft.title = "";
        draft.content = "";
        draft.tags = [];
        draft.color = "default";
        draft.pinned = false;
      } else {
        draft.id = item.id;
        draft.categoryId = normalizeMemoCategoryId(item.categoryId);
        draft.title = item.title;
        draft.content = item.content;
        draft.tags = [...item.tags];
        draft.color = item.color || "default";
        draft.pinned = item.pinned;
      }
      newTagText.value = "";
      hydrating = false;
    }

    /** 等待正在写入的版本，再保存期间发生的新编辑，保存结果通过轻量 toast 提示。 */
    async function flushSave(silent = true, toastText?: string): Promise<boolean> {
      window.clearTimeout(autosaveTimer);
      autosaveTimer = undefined;
      const id = draft.id;
      const activeSave = saveInFlight;
      if (activeSave && !(await activeSave)) return false;
      if (!id || draft.id !== id) return true;
      if (saveInFlight) return flushSave(silent, toastText);
      const target = store.memos.find((memo) => memo.id === id);
      if (!target || target.deletedAt != null) return true;
      if (!isDraftChanged(target)) {
        if (!silent && !toastText && !activeSave) message.info("内容已是最新，无需保存");
        return true;
      }

      const revision = draftRev;
      saveInFlight = store.saveItem({
        id,
        categoryId: draft.categoryId,
        title: draft.title,
        content: draft.content,
        tags: [...draft.tags],
        color: draft.color,
        pinned: draft.pinned,
      }).then(() => true).catch((error) => {
        message.error(`保存失败：${String(error)}`);
        return false;
      }).finally(() => { saveInFlight = null; });

      if (!(await saveInFlight)) return false;
      if (draft.id !== id) return true;
      if (draftRev !== revision) return flushSave(silent, toastText);
      if (!silent || (toastText && Date.now() - lastAutoSaveToastAt >= 3500)) {
        lastAutoSaveToastAt = Date.now();
        message.success(toastText ?? "保存成功");
      }
      return true;
    }

    function scheduleAutosave(): void {
      if (hydrating || !draft.id || isViewingTrash.value) return;
      if (!saveInFlight && !isDraftChanged(selectedMemo.value)) {
        window.clearTimeout(autosaveTimer);
        autosaveTimer = undefined;
        return;
      }
      draftRev += 1;
      window.clearTimeout(autosaveTimer);
      autosaveTimer = window.setTimeout(() => {
        void flushSave(true, "已自动保存");
      }, 700);
    }

    watch(
      () => [draft.title, draft.content],
      () => scheduleAutosave(),
      { flush: "sync" },
    );

    async function selectMemo(item: MemoItem): Promise<void> {
      if (batchMode.value) {
        const idx = batchIds.value.indexOf(item.id);
        if (idx >= 0) batchIds.value.splice(idx, 1);
        else batchIds.value.push(item.id);
        return;
      }
      if (selectedId.value === item.id) {
        if (layoutMode.value === "single") singlePane.value = "editor";
        return;
      }
      const request = ++selectionRequest;
      if (!(await flushSave(true)) || request !== selectionRequest) return;
      selectedId.value = item.id;
      hydrateDraft(store.memos.find((memo) => memo.id === item.id) ?? item);
      if (layoutMode.value === "single") singlePane.value = "editor";
    }

    async function createMemo(): Promise<void> {
      if (!(await flushSave(true))) return;
      const defaultCat = activeFilter.value.startsWith("cat:")
        ? activeFilter.value.slice(4)
        : null;
      if (activeFilter.value === "trash") {
        activeFilter.value = "all";
      }
      const initialTags = activeTag.value ? [activeTag.value] : [];
      const initialContent =
        activeFilter.value === "todo"
          ? '<ul data-type="taskList"><li data-type="taskItem" data-checked="false"><p></p></li></ul>'
          : "";
      try {
        const created = await store.saveItem({
          categoryId: defaultCat,
          title: "",
          content: initialContent,
          tags: initialTags,
          color: "default",
          pinned: activeFilter.value === "pinned",
        });
        selectedId.value = created.id;
        hydrateDraft(created);
        if (layoutMode.value === "single") singlePane.value = "editor";
        await nextTick();
        shellRef.value?.querySelector<HTMLInputElement>(".mm-title-input")?.focus();
      } catch (e) {
        message.error(`新建失败：${String(e)}`);
      }
    }

    async function onChangeDraftCategory(val: SelectValue): Promise<void> {
      if (typeof val !== "string") return;
      if (!draft.id || isViewingTrash.value) return;
      const nextCat = val === "__none__" ? null : val;
      if (normalizeMemoCategoryId(draft.categoryId) === normalizeMemoCategoryId(nextCat)) return;
      draft.categoryId = nextCat;
      draftRev += 1;
      await flushSave(false, "已更新分类");
    }

    async function onChangeDraftColor(colorId: string): Promise<void> {
      if (!draft.id || isViewingTrash.value) return;
      if ((draft.color || "default") === (colorId || "default")) return;
      draft.color = colorId;
      draftRev += 1;
      await flushSave(false, "已更新标记色");
    }

    async function toggleDraftPin(): Promise<void> {
      if (!draft.id || isViewingTrash.value) return;
      draft.pinned = !draft.pinned;
      draftRev += 1;
      await flushSave(false, draft.pinned ? "已置顶该备忘" : "已取消置顶");
    }

    function addTag(): void {
      const clean = newTagText.value.trim().replace(/^#+/, "").trim();
      if (!clean) return;
      if (draft.tags.length >= 12) {
        message.warning("单条备忘最多 12 个标签");
        return;
      }
      if (!draft.tags.some((t) => t.toLowerCase() === clean.toLowerCase())) {
        draft.tags.push(clean);
        draftRev += 1;
        void flushSave(false, "已添加标签");
      }
      newTagText.value = "";
    }

    function removeTag(tag: string): void {
      draft.tags = draft.tags.filter((t) => t !== tag);
      draftRev += 1;
      void flushSave(false, "已移除标签");
    }

    async function trashCurrent(): Promise<void> {
      if (!draft.id) return;
      const id = draft.id;
      if (!(await flushSave(true))) return;
      await store.trashItems([id]);
      message.info("已移入回收站");
      const next = filteredMemos.value[0] ?? null;
      selectedId.value = next?.id ?? "";
      hydrateDraft(next);
      if (!next && layoutMode.value === "single") singlePane.value = "list";
    }

    async function restoreCurrent(): Promise<void> {
      if (!draft.id) return;
      const id = draft.id;
      await store.restoreItems([id]);
      message.success("已恢复备忘录");
      const next = filteredMemos.value[0] ?? null;
      selectedId.value = next?.id ?? "";
      hydrateDraft(next);
      if (!next && layoutMode.value === "single") singlePane.value = "list";
    }

    async function deleteCurrentForever(): Promise<void> {
      if (!draft.id) return;
      const id = draft.id;
      await store.deletePermanently([id]);
      message.info("已彻底删除");
      const next = filteredMemos.value[0] ?? null;
      selectedId.value = next?.id ?? "";
      hydrateDraft(next);
      if (!next && layoutMode.value === "single") singlePane.value = "list";
    }

    async function handleEmptyTrash(): Promise<void> {
      await store.emptyTrash();
      message.success("已清空回收站");
      if (activeFilter.value === "trash") {
        selectedId.value = "";
        hydrateDraft(null);
      }
    }

    function openMemoLink(href: string): void {
      if (!/^https?:\/\//i.test(href)) return;
      if (isTauri()) {
        void invoke("antigravity_open_url", { url: href }).catch((err) =>
          message.error(`无法打开链接：${String(err)}`),
        );
        return;
      }
      window.open(href, "_blank", "noopener,noreferrer");
    }

    async function copyCurrentMemo(): Promise<void> {
      if (!selectedMemo.value) return;
      const body = memoContentToPlainText(draft.content);
      const text = draft.title.trim() ? `${draft.title.trim()}\n\n${body}` : body;
      await navigator.clipboard.writeText(text);
      message.success("已复制备忘录全文");
    }

    async function exportMemoToMarkdown(item: MemoItem, rawTitle: string, rawContent: string): Promise<void> {
      const title = displayTitle(item).replace(/[\\/:*?"<>|]/g, "_");
      const body = htmlToMarkdown(rawContent);
      const text = rawTitle.trim() ? `# ${rawTitle.trim()}\n\n${body}` : body;
      if (isTauri()) {
        const path = await saveDialog({
          title: "导出为 Markdown 文件",
          defaultPath: `${title}.md`,
          filters: [{ name: "Markdown 文档", extensions: ["md"] }],
        });
        if (!path) return;
        try {
          await store.exportMarkdown(path, text);
          message.success(`已导出 ${title}.md`);
        } catch (e) {
          message.error(String(e));
        }
        return;
      }
      const blob = new Blob([text], { type: "text/markdown;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `${title}.md`;
      a.click();
      URL.revokeObjectURL(url);
      message.success(`已导出 ${title}.md`);
    }

    async function downloadSingleMarkdown(): Promise<void> {
      if (!selectedMemo.value) return;
      if (!(await flushSave(true))) return;
      await exportMemoToMarkdown(selectedMemo.value, draft.title, draft.content);
    }

    function selectNextAfterRemoval(removedIds: string[]): void {
      if (!selectedId.value || !removedIds.includes(selectedId.value)) return;
      const next = filteredMemos.value[0] ?? null;
      selectedId.value = next?.id ?? "";
      hydrateDraft(next);
      if (!next && layoutMode.value === "single") singlePane.value = "list";
    }

    function openMemoMenu(event: MouseEvent, item: MemoItem): void {
      menuMemoId.value = item.id;
      contextMenu.show({ event });
    }

    function onMemoMenuVisibility(visible: boolean): void {
      if (!visible) menuMemoId.value = null;
    }

    async function resolveLatestMemoFields(item: MemoItem): Promise<{ title: string; content: string } | null> {
      if (draft.id === item.id) {
        if (!(await flushSave(true))) return null;
        return { title: draft.title, content: draft.content };
      }
      return { title: item.title, content: item.content };
    }

    async function menuTogglePin(): Promise<void> {
      const item = menuMemo.value;
      if (!item || item.deletedAt != null) return;
      const nextPinned = !item.pinned;
      if (draft.id === item.id) {
        draft.pinned = nextPinned;
        draftRev += 1;
        await flushSave(false, nextPinned ? "已置顶该备忘" : "已取消置顶");
        return;
      }
      await store.togglePin(item.id, nextPinned);
      message.success(nextPinned ? "已置顶该备忘" : "已取消置顶");
    }

    function menuMoveCategory(): void {
      const item = menuMemo.value;
      if (!item || item.deletedAt != null) return;
      singleMoveIds.value = [item.id];
      batchMoveModal.target = item.categoryId ?? "__none__";
      batchMoveModal.show = true;
    }

    async function menuCopyMemo(): Promise<void> {
      const item = menuMemo.value;
      if (!item) return;
      const source = draft.id === item.id ? { title: draft.title, content: draft.content } : item;
      const body = memoContentToPlainText(source.content);
      const text = source.title.trim() ? `${source.title.trim()}\n\n${body}` : body;
      await navigator.clipboard.writeText(text);
      message.success("已复制备忘录全文");
    }

    async function menuDuplicateMemo(): Promise<void> {
      const item = menuMemo.value;
      if (!item || item.deletedAt != null) return;
      const fields = await resolveLatestMemoFields(item);
      if (!fields) return;
      try {
        const baseTitle = fields.title.trim();
        const created = await store.saveItem({
          categoryId: item.categoryId,
          title: baseTitle ? `${baseTitle} 副本` : "",
          content: fields.content,
          tags: [...item.tags],
          color: item.color || "default",
          pinned: false,
        });
        selectedId.value = created.id;
        hydrateDraft(created);
        if (layoutMode.value === "single") singlePane.value = "editor";
        message.success("已创建副本");
      } catch (e) {
        message.error(`复制失败：${String(e)}`);
      }
    }

    async function menuExportMarkdown(): Promise<void> {
      const item = menuMemo.value;
      if (!item) return;
      const fields = await resolveLatestMemoFields(item);
      if (!fields) return;
      await exportMemoToMarkdown(item, fields.title, fields.content);
    }

    async function menuTrashMemo(): Promise<void> {
      const item = menuMemo.value;
      if (!item || item.deletedAt != null) return;
      if (draft.id === item.id && !(await flushSave(true))) return;
      await store.trashItems([item.id]);
      message.info("已移入回收站");
      selectNextAfterRemoval([item.id]);
    }

    async function menuRestoreMemo(): Promise<void> {
      const item = menuMemo.value;
      if (!item || item.deletedAt == null) return;
      await store.restoreItems([item.id]);
      message.success("已恢复备忘录");
      selectNextAfterRemoval([item.id]);
    }

    function menuRequestDeleteForever(): void {
      const item = menuMemo.value;
      if (!item || item.deletedAt == null) return;
      pendingDeleteMemo.value = item;
    }

    function onDeleteConfirmOpenChange(open: boolean): void {
      if (!open && !pendingDeleteBusy.value) pendingDeleteMemo.value = null;
    }

    async function confirmDeleteSingleForever(): Promise<void> {
      const item = pendingDeleteMemo.value;
      if (!item) return;
      pendingDeleteBusy.value = true;
      try {
        await store.deletePermanently([item.id]);
        pendingDeleteMemo.value = null;
        message.info("已彻底删除");
        selectNextAfterRemoval([item.id]);
      } finally {
        pendingDeleteBusy.value = false;
      }
    }

    watch(menuMemo, (item) => {
      if (!item && menuMemoId.value) contextMenu.hideAll();
    });

    watch(() => batchMoveModal.show, (open) => {
      if (!open) singleMoveIds.value = [];
    });

    function openCreateCategory(): void {
      catModal.id = null;
      catModal.name = "";
      catModal.color = MEMO_CATEGORY_COLORS[store.categories.length % MEMO_CATEGORY_COLORS.length];
      catModal.icon = "folder";
      catModal.show = true;
    }

    function openEditCategory(cat: MemoCategory): void {
      catModal.id = cat.id;
      catModal.name = cat.name;
      catModal.color = cat.color;
      catModal.icon = cat.icon;
      catModal.show = true;
    }

    async function submitCategoryModal(): Promise<void> {
      const name = catModal.name.trim();
      if (!name) {
        message.warning("请输入分类名称");
        return;
      }
      catModal.saving = true;
      try {
        await store.saveCategory({
          id: catModal.id,
          name,
          color: catModal.color,
          icon: catModal.icon,
        });
        catModal.show = false;
        message.success(catModal.id ? "分类已更新" : `已创建分类「${name}」`);
      } catch (e) {
        message.error(String(e));
      } finally {
        catModal.saving = false;
      }
    }

    async function onReorderCategories(next: MemoCategory[]): Promise<void> {
      optimisticCategories.value = next;
      try {
        await store.reorderCategories(next.map((c) => c.id));
      } catch (e) {
        message.error(`分类排序保存失败：${String(e)}`);
      } finally {
        optimisticCategories.value = null;
      }
    }

    function openDeleteCategory(cat: MemoCategory): void {
      deleteCatModal.category = cat;
      deleteCatModal.moveTo = "__none__";
      deleteCatModal.show = true;
    }

    async function confirmDeleteCategory(): Promise<void> {
      if (!deleteCatModal.category) return;
      const target = deleteCatModal.category;
      deleteCatModal.deleting = true;
      try {
        const moveTo = deleteCatModal.moveTo === "__none__" ? null : deleteCatModal.moveTo;
        await store.deleteCategory(target.id, moveTo);
        if (activeFilter.value === `cat:${target.id}`) {
          activeFilter.value = moveTo ? `cat:${moveTo}` : "all";
        }
        if (draft.categoryId === target.id) {
          draft.categoryId = moveTo;
        }
        deleteCatModal.show = false;
        message.success(`已删除分类「${target.name}」，原有备忘录已保留`);
      } catch (e) {
        message.error(String(e));
      } finally {
        deleteCatModal.deleting = false;
      }
    }

    function toggleBatchMode(): void {
      batchMode.value = !batchMode.value;
      batchIds.value = [];
    }

    function selectAllBatch(): void {
      if (batchIds.value.length === filteredMemos.value.length) {
        batchIds.value = [];
      } else {
        batchIds.value = filteredMemos.value.map((m) => m.id);
      }
    }

    async function confirmBatchMove(): Promise<void> {
      const isSingle = singleMoveIds.value.length > 0;
      const ids = isSingle ? [...singleMoveIds.value] : [...batchIds.value];
      if (!ids.length) return;
      batchMoveModal.moving = true;
      try {
        const cid = batchMoveModal.target === "__none__" ? null : batchMoveModal.target;
        await store.moveCategory(ids, cid);
        if (draft.id && ids.includes(draft.id)) {
          draft.categoryId = cid;
        }
        message.success(isSingle ? "已移动分类" : `已移动 ${ids.length} 条备忘录`);
        batchMoveModal.show = false;
        singleMoveIds.value = [];
        if (!isSingle) {
          batchMode.value = false;
          batchIds.value = [];
        }
      } finally {
        batchMoveModal.moving = false;
      }
    }

    async function batchTrashOrRestore(): Promise<void> {
      if (!batchIds.value.length) return;
      const affected = [...batchIds.value];
      const count = affected.length;
      if (!(await flushSave(true))) return;
      if (activeFilter.value === "trash") {
        await store.restoreItems(affected);
        message.success(`已恢复 ${count} 条备忘录`);
      } else {
        await store.trashItems(affected);
        message.info(`已将 ${count} 条备忘录移入回收站`);
      }
      batchMode.value = false;
      batchIds.value = [];
      if (selectedId.value && affected.includes(selectedId.value)) {
        const next = filteredMemos.value[0] ?? null;
        selectedId.value = next?.id ?? "";
        hydrateDraft(next);
      }
    }

    async function batchDeleteForever(): Promise<void> {
      if (!batchIds.value.length) return;
      const affected = [...batchIds.value];
      const count = affected.length;
      await store.deletePermanently(affected);
      message.info(`已彻底删除 ${count} 条备忘录`);
      batchMode.value = false;
      batchIds.value = [];
      if (selectedId.value && affected.includes(selectedId.value)) {
        const next = filteredMemos.value[0] ?? null;
        selectedId.value = next?.id ?? "";
        hydrateDraft(next);
      }
    }

    async function handleExportBackup(): Promise<void> {
      if (!(await flushSave(true))) return;
      if (!isTauri()) {
        const blob = new Blob(
          [JSON.stringify({ version: 1, exportedAt: Date.now(), categories: store.categories, memos: store.memos }, null, 2)],
          { type: "application/json" },
        );
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = `wishbox-memos-${new Date().toISOString().slice(0, 10)}.json`;
        a.click();
        URL.revokeObjectURL(url);
        message.success("已导出备忘录 JSON 备份");
        return;
      }
      const path = await saveDialog({
        title: "导出备忘录备份",
        defaultPath: `wishbox-memos-${new Date().toISOString().slice(0, 10)}.json`,
        filters: [{ name: "JSON 备份", extensions: ["json"] }],
      });
      if (!path) return;
      try {
        const res = await store.exportJson(path);
        message.success(`已导出 ${res.categoryCount} 个分类、${res.count} 条备忘录`);
      } catch (e) {
        message.error(String(e));
      }
    }

    async function handleImportBackup(): Promise<void> {
      if (!isTauri()) {
        message.info("请在桌面端窗口中使用 JSON 备份导入");
        return;
      }
      const path = await openDialog({
        title: "导入备忘录 JSON 备份（合并模式）",
        multiple: false,
        filters: [{ name: "JSON 备份", extensions: ["json"] }],
      });
      if (!path || Array.isArray(path)) return;
      try {
        const res = await store.importJson(path, true);
        message.success(`已合并导入 ${res.importedCategories} 个分类、${res.importedMemos} 条备忘录`);
      } catch (e) {
        message.error(String(e));
      }
    }

    function onKeydown(e: KeyboardEvent): void {
      if (catModal.show || deleteCatModal.show || batchMoveModal.show) return;
      if (e.key === "Escape" && navDrawerOpen.value) {
        navDrawerOpen.value = false;
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        if (draft.id) {
          e.preventDefault();
          void flushSave(false, "保存成功");
        }
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        void createMemo();
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "f") {
        if (layoutMode.value !== "single" && selectedMemo.value) {
          e.preventDefault();
          focusEditor.value = !focusEditor.value;
        }
      } else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "f") {
        e.preventDefault();
        if (layoutMode.value === "single") singlePane.value = "list";
        else if (focusEditor.value) focusEditor.value = false;
        void nextTick(() => {
          searchPopoverOpen.value = true;
        });
      }
    }

    watch(activeFilter, () => {
      batchMode.value = false;
      batchIds.value = [];
      if (activeFilter.value === "trash") activeTag.value = "";
      const existsInList = filteredMemos.value.some((m) => m.id === selectedId.value);
      if (!existsInList) {
        const request = ++selectionRequest;
        void flushSave(true).then((saved) => {
          if (!saved || request !== selectionRequest) return;
          const first = filteredMemos.value[0] ?? null;
          selectedId.value = first?.id ?? "";
          hydrateDraft(first);
        });
      }
    });

    onMounted(async () => {
      if (shellRef.value && typeof ResizeObserver !== "undefined") {
        const syncLayout = (width: number) => {
          if (width <= 0) return;
          const next: LayoutMode = width >= 920 ? "wide" : width >= 520 ? "compact" : "single";
          if (next === "wide") navDrawerOpen.value = false;
          layoutMode.value = next;
        };
        syncLayout(shellRef.value.getBoundingClientRect().width);
        resizeObserver = new ResizeObserver((entries) => {
          for (const entry of entries) syncLayout(entry.contentRect.width);
        });
        resizeObserver.observe(shellRef.value);
      }

      window.addEventListener("keydown", onKeydown);
      await store.ensureListening();
      try {
        await store.load();
        if (!selectedId.value && filteredMemos.value.length > 0) {
          selectedId.value = filteredMemos.value[0].id;
          hydrateDraft(filteredMemos.value[0]);
        }
      } catch (e) {
        message.error(`读取备忘录失败：${String(e)}`);
      }
    });

    onBeforeRouteLeave(() => flushSave(true));

    onBeforeUnmount(() => {
      resizeObserver?.disconnect();
      window.removeEventListener("keydown", onKeydown);
      void flushSave(true);
    });

    return {
      desktop,
      MEMO_CARD_COLORS,
      MEMO_CATEGORY_COLORS,
      MEMO_CATEGORY_ICONS,
      countChecklistStats,
      stripMarkdownSnippet,
      categoryIconComp,
      cardColorSwatch,
      store,
      shellRef,
      sheetPanelRef,
      layoutMode,
      navDrawerOpen,
      focusEditor,
      singlePane,
      sortPopoverOpen,
      searchPopoverOpen,
      searchPopRef,
      showInlineNav,
      showListPane,
      showEditorPane,
      toggleCategoryNav,
      handleSelectFilter,
      handleToggleTag,
      activeFilter,
      activeTag,
      search,
      sortMode,
      batchMode,
      batchIds,
      displayCategories,
      categoryKey,
      categoryRowClass,
      selectedId,
      draft,
      newTagText,
      richEditorRef,
      catModal,
      deleteCatModal,
      batchMoveModal,
      categoryMap,
      activeCategory,
      activeColorSwatch,
      counts,
      allTags,
      currentHeading,
      currentSortLabel,
      filteredMemos,
      selectedMemo,
      isViewingTrash,
      categorySelectOptions,
      sortOptions,
      draftTaskStats,
      draftCharCount,
      draftLineCount,
      displayTitle,
      formatRelTime,
      formatCompactTime,
      formatFullTime,
      selectMemo,
      createMemo,
      onChangeDraftCategory,
      onChangeDraftColor,
      toggleDraftPin,
      addTag,
      removeTag,
      trashCurrent,
      restoreCurrent,
      deleteCurrentForever,
      handleEmptyTrash,
      openMemoLink,
      copyCurrentMemo,
      downloadSingleMarkdown,
      openCreateCategory,
      openEditCategory,
      submitCategoryModal,
      onReorderCategories,
      openDeleteCategory,
      confirmDeleteCategory,
      toggleBatchMode,
      selectAllBatch,
      confirmBatchMove,
      batchTrashOrRestore,
      batchDeleteForever,
      handleExportBackup,
      handleImportBackup,
      theme,
      memoCardMenuId,
      menuMemoId,
      menuMemo,
      singleMoveIds,
      pendingDeleteMemo,
      pendingDeleteBusy,
      openMemoMenu,
      onMemoMenuVisibility,
      menuTogglePin,
      menuMoveCategory,
      menuCopyMemo,
      menuDuplicateMemo,
      menuExportMarkdown,
      menuTrashMemo,
      menuRestoreMemo,
      menuRequestDeleteForever,
      onDeleteConfirmOpenChange,
      confirmDeleteSingleForever,
    };
  },
});
