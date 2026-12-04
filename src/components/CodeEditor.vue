<script setup lang="ts">
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { json } from "@codemirror/lang-json";
import { bracketMatching, HighlightStyle, indentOnInput, StreamLanguage, syntaxHighlighting } from "@codemirror/language";
import { toml } from "@codemirror/legacy-modes/mode/toml";
import { EditorState, Transaction } from "@codemirror/state";
import { drawSelection, EditorView, highlightActiveLine, keymap, lineNumbers } from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import "./code-editor.less";

const props = defineProps<{ language: "json" | "toml"; label: string }>();
const model = defineModel<string>({ required: true });
const container = ref<HTMLDivElement | null>(null);
let editor: EditorView | undefined;

/** 只提供本地语法着色，不上传或持久化编辑内容 */
const highlighting = HighlightStyle.define([
  { tag: [tags.propertyName, tags.definition(tags.propertyName)], class: "cm-token-key" },
  { tag: tags.string, class: "cm-token-string" },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], class: "cm-token-value" },
  { tag: tags.comment, class: "cm-token-comment" },
  { tag: [tags.keyword, tags.meta], class: "cm-token-keyword" },
]);

onMounted(() => {
  if (!container.value) return;
  editor = new EditorView({
    parent: container.value,
    state: EditorState.create({
      doc: model.value,
      extensions: [
        props.language === "json" ? json() : StreamLanguage.define(toml),
        syntaxHighlighting(highlighting),
        lineNumbers(), drawSelection(), highlightActiveLine(), bracketMatching(), indentOnInput(), history(),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        EditorView.lineWrapping,
        EditorView.contentAttributes.of({ "aria-label": props.label, spellcheck: "false", autocorrect: "off", autocomplete: "off", autocapitalize: "off" }),
        EditorView.updateListener.of(update => {
          if (update.docChanged) model.value = update.state.doc.toString();
        }),
      ],
    }),
  });
});

/** 同步读取与格式化结果，不将外部整份替换加入撤销记录 */
watch(model, value => {
  if (!editor || editor.state.doc.toString() === value) return;
  editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: value }, annotations: Transaction.addToHistory.of(false) });
});

// 文件切换使用独立实例；关闭抽屉时连同撤销历史一起释放。
onBeforeUnmount(() => { editor?.destroy(); editor = undefined; });
</script>

<template>
  <div ref="container" class="code-editor" />
</template>
