<template>
  <div class="mm-rt" :class="{ 'is-readonly': readonly }">
    <div v-if="!readonly && editor" class="mm-rt-bar" role="toolbar" aria-label="富文本格式工具栏">
      <button
        type="button"
        class="mm-rt-btn"
        title="撤销 (⌘Z)"
        aria-label="撤销"
        :disabled="!editor.can().chain().focus().undo().run()"
        @mousedown.prevent
        @click="editor.chain().focus().undo().run()"
      >
        <Undo2 :size="14" aria-hidden="true" />
      </button>
      <button
        type="button"
        class="mm-rt-btn"
        title="重做 (⇧⌘Z)"
        aria-label="重做"
        :disabled="!editor.can().chain().focus().redo().run()"
        @mousedown.prevent
        @click="editor.chain().focus().redo().run()"
      >
        <Redo2 :size="14" aria-hidden="true" />
      </button>

      <span class="mm-rt-sep" aria-hidden="true" />

      <VuiPopover v-model:open="headingPopoverOpen" placement="bottom-start" :arrow="false" :offset="6">
        <button
          type="button"
          class="mm-rt-btn mm-rt-btn--text"
          :class="{ 'is-active': activeHeadingLevel > 0 }"
          title="文本层级"
          aria-label="选择正文或标题层级"
          @mousedown.prevent
        >
          <span>{{ activeHeadingLevel ? `H${activeHeadingLevel}` : "正文" }}</span>
          <ChevronDown :size="11" aria-hidden="true" />
        </button>
        <template #content>
          <div class="mm-pop-menu">
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': activeHeadingLevel === 0 }" @mousedown.prevent @click="setHeading(0)">
              <span>正文段落</span>
              <Check v-if="activeHeadingLevel === 0" :size="12" aria-hidden="true" />
            </button>
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': activeHeadingLevel === 1 }" @mousedown.prevent @click="setHeading(1)">
              <span class="mm-pop-h1">一级标题</span>
              <Check v-if="activeHeadingLevel === 1" :size="12" aria-hidden="true" />
            </button>
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': activeHeadingLevel === 2 }" @mousedown.prevent @click="setHeading(2)">
              <span class="mm-pop-h2">二级标题</span>
              <Check v-if="activeHeadingLevel === 2" :size="12" aria-hidden="true" />
            </button>
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': activeHeadingLevel === 3 }" @mousedown.prevent @click="setHeading(3)">
              <span class="mm-pop-h3">三级标题</span>
              <Check v-if="activeHeadingLevel === 3" :size="12" aria-hidden="true" />
            </button>
          </div>
        </template>
      </VuiPopover>

      <span class="mm-rt-sep" aria-hidden="true" />

      <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('bold') }" title="粗体 (⌘B)" aria-label="粗体" @mousedown.prevent @click="editor.chain().focus().toggleBold().run()">
        <Bold :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('italic') }" title="斜体 (⌘I)" aria-label="斜体" @mousedown.prevent @click="editor.chain().focus().toggleItalic().run()">
        <Italic :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('underline') }" title="下划线 (⌘U)" aria-label="下划线" @mousedown.prevent @click="editor.chain().focus().toggleUnderline().run()">
        <Underline :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('strike') }" title="删除线" aria-label="删除线" @mousedown.prevent @click="editor.chain().focus().toggleStrike().run()">
        <Strikethrough :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn mm-rt-extra" :class="{ 'is-active': editor.isActive('highlight') }" title="高亮标记" aria-label="高亮标记" @mousedown.prevent @click="editor.chain().focus().toggleHighlight().run()">
        <Highlighter :size="14" aria-hidden="true" />
      </button>

      <span class="mm-rt-sep" aria-hidden="true" />

      <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('bulletList') }" title="无序列表" aria-label="无序列表" @mousedown.prevent @click="editor.chain().focus().toggleBulletList().run()">
        <List :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('orderedList') }" title="有序列表" aria-label="有序列表" @mousedown.prevent @click="editor.chain().focus().toggleOrderedList().run()">
        <ListOrdered :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('taskList') }" title="待办清单" aria-label="待办清单" @mousedown.prevent @click="editor.chain().focus().toggleTaskList().run()">
        <ListTodo :size="14" aria-hidden="true" />
      </button>

      <span class="mm-rt-sep" aria-hidden="true" />

      <button type="button" class="mm-rt-btn mm-rt-extra" :class="{ 'is-active': editor.isActive('blockquote') }" title="引用块" aria-label="引用块" @mousedown.prevent @click="editor.chain().focus().toggleBlockquote().run()">
        <Quote :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn mm-rt-extra" :class="{ 'is-active': editor.isActive('code') }" title="行内代码" aria-label="行内代码" @mousedown.prevent @click="editor.chain().focus().toggleCode().run()">
        <Code :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn mm-rt-extra" :class="{ 'is-active': editor.isActive('codeBlock') }" title="代码块" aria-label="代码块" @mousedown.prevent @click="editor.chain().focus().toggleCodeBlock().run()">
        <SquareCode :size="14" aria-hidden="true" />
      </button>

      <VuiPopover placement="bottom-end" :open="linkPopoverOpen" :arrow="false" :offset="6" @update:open="toggleLinkPopover">
        <button type="button" class="mm-rt-btn" :class="{ 'is-active': editor.isActive('link') }" title="插入 / 编辑链接（按住 ⌘ 点击打开）" aria-label="插入或编辑链接" @mousedown.prevent>
          <Link2 :size="14" aria-hidden="true" />
        </button>
        <template #content>
          <div class="mm-rt-link-pop">
            <VuiInput v-model:value="linkDraftUrl" size="small" width="100%" placeholder="https://example.com" autofocus @keyup.enter="applyLink" />
            <p v-if="linkError" class="mm-rt-link-err">{{ linkError }}</p>
            <div class="mm-rt-link-ops">
              <VuiButton v-if="editor?.isActive('link')" size="small" variant="text" tone="error" @click="removeLink">
                <template #icon-before><Unlink :size="12" aria-hidden="true" /></template>
                移除
              </VuiButton>
              <div class="mm-spacer" />
              <VuiButton size="small" variant="text" tone="neutral" @click="linkPopoverOpen = false">取消</VuiButton>
              <VuiButton size="small" type="primary" @click="applyLink">确定</VuiButton>
            </div>
          </div>
        </template>
      </VuiPopover>

      <button type="button" class="mm-rt-btn mm-rt-extra" title="分隔线" aria-label="插入分隔线" @mousedown.prevent @click="editor.chain().focus().setHorizontalRule().run()">
        <Minus :size="14" aria-hidden="true" />
      </button>
      <button type="button" class="mm-rt-btn mm-rt-extra" title="清除格式" aria-label="清除格式" @mousedown.prevent @click="editor.chain().focus().unsetAllMarks().clearNodes().run()">
        <RemoveFormatting :size="14" aria-hidden="true" />
      </button>

      <!-- 紧凑编辑区自动收纳次要格式项，避免右侧硬截断 -->
      <VuiPopover v-model:open="morePopoverOpen" placement="bottom-end" :arrow="false" :offset="6">
        <button type="button" class="mm-rt-btn mm-rt-more" title="更多格式" aria-label="更多格式" @mousedown.prevent>
          <Ellipsis :size="14" aria-hidden="true" />
        </button>
        <template #content>
          <div class="mm-pop-menu mm-pop-menu--wide">
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': editor?.isActive('highlight') }" @mousedown.prevent @click="runExtra(() => editor?.chain().focus().toggleHighlight().run())">
              <span class="mm-pop-menu__lead"><Highlighter :size="13" aria-hidden="true" />高亮标记</span>
              <Check v-if="editor?.isActive('highlight')" :size="12" aria-hidden="true" />
            </button>
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': editor?.isActive('blockquote') }" @mousedown.prevent @click="runExtra(() => editor?.chain().focus().toggleBlockquote().run())">
              <span class="mm-pop-menu__lead"><Quote :size="13" aria-hidden="true" />引用块</span>
              <Check v-if="editor?.isActive('blockquote')" :size="12" aria-hidden="true" />
            </button>
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': editor?.isActive('code') }" @mousedown.prevent @click="runExtra(() => editor?.chain().focus().toggleCode().run())">
              <span class="mm-pop-menu__lead"><Code :size="13" aria-hidden="true" />行内代码</span>
              <Check v-if="editor?.isActive('code')" :size="12" aria-hidden="true" />
            </button>
            <button type="button" class="mm-pop-menu__item" :class="{ 'is-active': editor?.isActive('codeBlock') }" @mousedown.prevent @click="runExtra(() => editor?.chain().focus().toggleCodeBlock().run())">
              <span class="mm-pop-menu__lead"><SquareCode :size="13" aria-hidden="true" />代码块</span>
              <Check v-if="editor?.isActive('codeBlock')" :size="12" aria-hidden="true" />
            </button>
            <div class="mm-pop-menu__sep" />
            <button type="button" class="mm-pop-menu__item" @mousedown.prevent @click="runExtra(() => editor?.chain().focus().setHorizontalRule().run())">
              <span class="mm-pop-menu__lead"><Minus :size="13" aria-hidden="true" />分隔线</span>
            </button>
            <button type="button" class="mm-pop-menu__item" @mousedown.prevent @click="runExtra(() => editor?.chain().focus().unsetAllMarks().clearNodes().run())">
              <span class="mm-pop-menu__lead"><RemoveFormatting :size="13" aria-hidden="true" />清除格式</span>
            </button>
          </div>
        </template>
      </VuiPopover>
    </div>

    <div class="mm-rt-surface" @click="onSurfaceClick">
      <EditorContent v-if="editor" :editor="editor" class="mm-rt-host" />
    </div>
  </div>
</template>

<script lang="ts" src="./MemoRichEditor.ts"></script>
