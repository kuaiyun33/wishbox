import { computed, defineComponent, ref, watch } from "vue";
import { EditorContent, useEditor } from "@tiptap/vue-3";
import StarterKit from "@tiptap/starter-kit";
import Highlight from "@tiptap/extension-highlight";
import Placeholder from "@tiptap/extension-placeholder";
import TaskItem from "@tiptap/extension-task-item";
import TaskList from "@tiptap/extension-task-list";
import { VuiButton, VuiInput, VuiPopover } from "vueui";
import {
  Bold,
  Check,
  ChevronDown,
  Code,
  Ellipsis,
  Highlighter,
  Italic,
  Link2,
  List,
  ListOrdered,
  ListTodo,
  Minus,
  Quote,
  Redo2,
  RemoveFormatting,
  SquareCode,
  Strikethrough,
  Underline,
  Undo2,
  Unlink,
} from "@lucide/vue";
import { memoContentToHtml } from "./markdown";

export default defineComponent({
  components: {
    Bold,
    Check,
    ChevronDown,
    Code,
    EditorContent,
    Ellipsis,
    Highlighter,
    Italic,
    Link2,
    List,
    ListOrdered,
    ListTodo,
    Minus,
    Quote,
    Redo2,
    RemoveFormatting,
    SquareCode,
    Strikethrough,
    Underline,
    Undo2,
    Unlink,
    VuiButton,
    VuiInput,
    VuiPopover,
  },
  props: {
    modelValue: { type: String, required: true },
    memoKey: { type: String, required: true },
    readonly: Boolean,
    placeholder: { type: String, default: "开始记录… 支持富文本排版与 Markdown 快捷输入" },
  },
  emits: {
    "update:modelValue": (value: string) => typeof value === "string",
    openLink: (href: string) => typeof href === "string",
  },
  setup(props, { emit, expose }) {
    const headingPopoverOpen = ref(false);
    const morePopoverOpen = ref(false);
    const linkPopoverOpen = ref(false);
    const linkDraftUrl = ref("");
    const linkError = ref("");

    let suppressEmit = false;
    let lastEmittedHtml = "";

    function normalizeEditorHtml(raw: string): string {
      return raw === "<p></p>" ? "" : raw;
    }

    const editor = useEditor({
      content: memoContentToHtml(props.modelValue),
      editable: !props.readonly,
      extensions: [
        StarterKit.configure({
          heading: { levels: [1, 2, 3] },
          link: {
            openOnClick: false,
            autolink: true,
            linkOnPaste: true,
            defaultProtocol: "https",
            protocols: ["http", "https"],
            HTMLAttributes: {
              rel: "noopener noreferrer",
              target: "_blank",
            },
          },
          underline: {},
        }),
        Highlight,
        TaskList,
        TaskItem.configure({ nested: true }),
        Placeholder.configure({
          placeholder: () => props.placeholder,
        }),
      ],
      editorProps: {
        attributes: {
          class: "mm-rt-prose",
          spellcheck: "false",
        },
      },
      onUpdate: ({ editor: ed }) => {
        if (suppressEmit) return;
        const normalized = normalizeEditorHtml(ed.getHTML());
        lastEmittedHtml = normalized;
        emit("update:modelValue", normalized);
      },
    });

    const activeHeadingLevel = computed<0 | 1 | 2 | 3>(() => {
      const ed = editor.value;
      if (!ed) return 0;
      if (ed.isActive("heading", { level: 1 })) return 1;
      if (ed.isActive("heading", { level: 2 })) return 2;
      if (ed.isActive("heading", { level: 3 })) return 3;
      return 0;
    });

    function setHeading(level: 0 | 1 | 2 | 3) {
      const ed = editor.value;
      if (!ed) return;
      if (level === 0) ed.chain().focus().setParagraph().run();
      else ed.chain().focus().setHeading({ level }).run();
      headingPopoverOpen.value = false;
    }

    function runExtra(action: () => void) {
      action();
      morePopoverOpen.value = false;
    }

    function syncFromProps(raw: string) {
      const ed = editor.value;
      if (!ed) return;
      const targetHtml = memoContentToHtml(raw);
      const currentHtml = normalizeEditorHtml(ed.getHTML());
      if (targetHtml === currentHtml) return;
      suppressEmit = true;
      try {
        ed.commands.setContent(targetHtml, { emitUpdate: false });
      } finally {
        suppressEmit = false;
      }
    }

    watch(
      () => props.memoKey,
      () => {
        headingPopoverOpen.value = false;
        morePopoverOpen.value = false;
        linkPopoverOpen.value = false;
        linkError.value = "";
        lastEmittedHtml = "";
        syncFromProps(props.modelValue);
      },
    );

    watch(
      () => props.modelValue,
      (val) => {
        if (val === lastEmittedHtml) return;
        syncFromProps(val);
      },
    );

    watch(
      () => props.readonly,
      (ro) => {
        editor.value?.setEditable(!ro);
        if (ro) {
          headingPopoverOpen.value = false;
          morePopoverOpen.value = false;
          linkPopoverOpen.value = false;
        }
      },
    );

    function toggleLinkPopover(show: boolean) {
      linkPopoverOpen.value = show;
      linkError.value = "";
      if (show) {
        const prev = editor.value?.getAttributes("link")?.href;
        linkDraftUrl.value = typeof prev === "string" && prev ? prev : "https://";
      }
    }

    function applyLink() {
      const ed = editor.value;
      if (!ed) return;
      const trimmed = linkDraftUrl.value.trim();
      if (!trimmed) {
        ed.chain().focus().extendMarkRange("link").unsetLink().run();
        linkPopoverOpen.value = false;
        return;
      }
      const normalized = /^https?:\/\//i.test(trimmed) ? trimmed : `https://${trimmed}`;
      if (!/^https?:\/\/\S+\.\S+/i.test(normalized) && !/^https?:\/\/localhost(?::\d+)?/i.test(normalized)) {
        linkError.value = "请输入有效的 http:// 或 https:// 链接";
        return;
      }
      if (ed.state.selection.empty && !ed.isActive("link")) {
        ed.chain()
          .focus()
          .insertContent({
            type: "text",
            text: normalized,
            marks: [{ type: "link", attrs: { href: normalized } }],
          })
          .run();
      } else {
        ed.chain().focus().extendMarkRange("link").setLink({ href: normalized }).run();
      }
      linkPopoverOpen.value = false;
      linkError.value = "";
    }

    function removeLink() {
      editor.value?.chain().focus().extendMarkRange("link").unsetLink().run();
      linkPopoverOpen.value = false;
      linkError.value = "";
    }

    function onSurfaceClick(e: MouseEvent) {
      const target = e.target as HTMLElement | null;
      if (!target) return;
      const anchor = target.closest<HTMLAnchorElement>("a[href]");
      if (anchor) {
        const href = (anchor.getAttribute("href") || "").trim();
        if (/^https?:\/\//i.test(href) && (props.readonly || e.ctrlKey || e.metaKey)) {
          e.preventDefault();
          e.stopPropagation();
          emit("openLink", href);
        }
        return;
      }
      if (!props.readonly && target.classList.contains("mm-rt-surface")) {
        editor.value?.commands.focus("end");
      }
    }

    function focus() {
      editor.value?.commands.focus();
    }

    expose({ focus });

    return {
      headingPopoverOpen,
      morePopoverOpen,
      activeHeadingLevel,
      setHeading,
      runExtra,
      linkPopoverOpen,
      linkDraftUrl,
      linkError,
      editor,
      toggleLinkPopover,
      applyLink,
      removeLink,
      onSurfaceClick,
    };
  },
});
