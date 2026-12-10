export interface MemoCategory {
  id: string;
  name: string;
  color: string;
  icon: string;
  sortOrder: number;
  createdAt: number;
  updatedAt: number;
}

export interface MemoItem {
  id: string;
  categoryId: string | null;
  title: string;
  content: string;
  tags: string[];
  color: string;
  pinned: boolean;
  deletedAt: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface MemoSnapshot {
  categories: MemoCategory[];
  memos: MemoItem[];
  dataDir: string;
}

export interface SaveCategoryInput {
  id?: string | null;
  name: string;
  color?: string;
  icon?: string;
}

export interface SaveMemoInput {
  id?: string | null;
  categoryId: string | null;
  title: string;
  content: string;
  tags: string[];
  color?: string;
  pinned?: boolean;
}

export interface SaveMemoResult {
  item: MemoItem;
  snapshot: MemoSnapshot;
}

export interface MemoExportResult {
  count: number;
  categoryCount: number;
  path: string;
}

export interface MemoImportResult {
  importedMemos: number;
  importedCategories: number;
  snapshot: MemoSnapshot;
}

export const MEMO_CATEGORY_COLORS = [
  "#22a055",
  "#3b82f6",
  "#f59e0b",
  "#8b5cf6",
  "#ef4444",
  "#14b8a6",
  "#ec4899",
  "#64748b",
] as const;

export const MEMO_CATEGORY_ICONS = [
  { id: "folder", label: "文件夹" },
  { id: "briefcase", label: "工作" },
  { id: "check-square", label: "待办" },
  { id: "lightbulb", label: "灵感" },
  { id: "code", label: "代码" },
  { id: "terminal", label: "命令" },
  { id: "bookmark", label: "收藏" },
  { id: "book-open", label: "笔记" },
  { id: "star", label: "重点" },
  { id: "key", label: "账号" },
  { id: "globe", label: "链接" },
  { id: "file-text", label: "文档" },
  { id: "flame", label: "紧急" },
  { id: "tag", label: "标签" },
  { id: "layers", label: "项目" },
  { id: "heart", label: "生活" },
] as const;

export const MEMO_CARD_COLORS = [
  { id: "default", label: "默认", swatch: "transparent" },
  { id: "green", label: "翡翠绿", swatch: "#22a055" },
  { id: "blue", label: "晴空蓝", swatch: "#3b82f6" },
  { id: "amber", label: "琥珀黄", swatch: "#f59e0b" },
  { id: "purple", label: "暮光紫", swatch: "#8b5cf6" },
  { id: "rose", label: "珊瑚红", swatch: "#ef4444" },
] as const;
