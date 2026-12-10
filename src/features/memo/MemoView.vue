<template>
  <section
    ref="shellRef"
    class="mm-shell"
    :class="[
      `is-${layoutMode}`,
      {
        'is-nav-inline': showInlineNav,
        'is-expanded': layoutMode !== 'single' && focusEditor,
      },
    ]"
    aria-label="备忘录"
  >
    <!-- 宽屏内联分类栏 -->
    <aside v-if="showInlineNav" class="mm-sidebar" aria-label="备忘录分类导航">
      <MemoNavPanel
        :active-filter="activeFilter"
        :active-tag="activeTag"
        :categories="displayCategories"
        :counts="counts"
        :all-tags="allTags"
        :category-key="categoryKey"
        :category-row-class="categoryRowClass"
        :category-icon-comp="categoryIconComp"
        @select-filter="handleSelectFilter"
        @toggle-tag="handleToggleTag"
        @clear-tag="activeTag = ''"
        @create-category="openCreateCategory"
        @edit-category="openEditCategory"
        @delete-category="openDeleteCategory"
        @reorder-categories="onReorderCategories"
        @export-backup="handleExportBackup"
        @import-backup="handleImportBackup"
        @open-data-dir="store.openDataDir()"
      />
    </aside>

    <!-- 紧凑/窄屏分类抽屉：严格位于 macOS 40px 顶栏下方，彻底避开红黄绿灯 -->
    <Teleport to="body">
      <Transition name="mm-sheet">
        <div
          v-if="layoutMode !== 'wide' && navDrawerOpen"
          class="mm-sheet-layer"
          :class="{ 'is-desktop': desktop }"
          @mousedown.self="navDrawerOpen = false"
        >
          <aside
            ref="sheetPanelRef"
            class="mm-sheet"
            role="dialog"
            aria-modal="true"
            aria-label="备忘录视图与分类"
            tabindex="-1"
            @keydown.esc.stop="navDrawerOpen = false"
          >
            <MemoNavPanel
              drawer
              :active-filter="activeFilter"
              :active-tag="activeTag"
              :categories="displayCategories"
              :counts="counts"
              :all-tags="allTags"
              :category-key="categoryKey"
              :category-row-class="categoryRowClass"
              :category-icon-comp="categoryIconComp"
              @close="navDrawerOpen = false"
              @select-filter="handleSelectFilter"
              @toggle-tag="handleToggleTag"
              @clear-tag="activeTag = ''"
              @create-category="openCreateCategory"
              @edit-category="openEditCategory"
              @delete-category="openDeleteCategory"
              @reorder-categories="onReorderCategories"
              @export-backup="handleExportBackup"
              @import-backup="handleImportBackup"
              @open-data-dir="store.openDataDir()"
            />
          </aside>
        </div>
      </Transition>
    </Teleport>

    <!-- 备忘录列表栏（操作栏固定在底部，顶部直接展示卡片） -->
    <section v-if="showListPane" class="mm-list-col" aria-label="备忘录列表">
      <div class="mm-list-scroll">
        <div v-if="filteredMemos.length === 0" class="mm-list-empty">
          <VuiEmpty
            :image="false"
            :description="
              search || activeTag
                ? '没有匹配的备忘录'
                : activeFilter === 'trash'
                  ? '回收站为空'
                  : '还没有备忘录'
            "
          >
            <template v-if="activeFilter !== 'trash' && !search" #extra>
              <VuiButton size="small" variant="soft" tone="brand" @click="createMemo">
                <template #icon-before><Plus :size="12" aria-hidden="true" /></template>
                新建一条
              </VuiButton>
            </template>
          </VuiEmpty>
        </div>

        <article
          v-for="item in filteredMemos"
          :key="item.id"
          class="mm-card"
          :class="{
            'is-active': !batchMode && selectedId === item.id,
            'is-checked': batchMode && batchIds.includes(item.id),
            'is-menu-open': menuMemoId === item.id,
          }"
          tabindex="0"
          @click="selectMemo(item)"
          @contextmenu.prevent="openMemoMenu($event, item)"
          @keydown.enter.self="selectMemo(item)"
        >
          <div class="mm-card__head">
            <VuiCheckbox
              v-if="batchMode"
              :value="item.id"
              :aria-label="displayTitle(item)"
              :checked="batchIds.includes(item.id)"
              @click.stop
              @update:checked="selectMemo(item)"
            />
            <span
              v-if="cardColorSwatch(item.color)"
              class="mm-dot-mark"
              :style="{ background: cardColorSwatch(item.color) }"
              aria-hidden="true"
            />
            <span class="mm-card__title">{{ displayTitle(item) }}</span>
            <Pin v-if="item.pinned && item.deletedAt == null" :size="12" class="mm-card__pin" aria-hidden="true" />
          </div>

          <p class="mm-card__snippet">
            {{ stripMarkdownSnippet(item.content) || "暂无正文内容" }}
          </p>

          <div class="mm-card__foot">
            <div class="mm-card__meta">
              <span v-if="item.categoryId && categoryMap.has(item.categoryId)" class="mm-card__cat">
                <i class="mm-dot-xs" :style="{ background: categoryMap.get(item.categoryId)?.color }" />
                <span>{{ categoryMap.get(item.categoryId)?.name }}</span>
              </span>
              <span
                v-if="countChecklistStats(item.content).total > 0"
                class="mm-card__task"
                :class="{ 'is-done': countChecklistStats(item.content).pending === 0 }"
              >
                <CheckSquare :size="11" aria-hidden="true" />
                {{ countChecklistStats(item.content).done }}/{{ countChecklistStats(item.content).total }}
              </span>
            </div>
            <span class="mm-card__time">{{ formatRelTime(item.updatedAt) }}</span>
          </div>
        </article>
      </div>

      <div v-if="(activeTag && activeFilter !== 'trash') || (search.trim() && !searchPopoverOpen)" class="mm-active-tag-bar">
        <span v-if="activeTag && activeFilter !== 'trash'" class="mm-active-tag">
          <span># {{ activeTag }}</span>
          <button type="button" aria-label="清除标签筛选" title="清除标签筛选" @click="activeTag = ''">
            <X :size="11" aria-hidden="true" />
          </button>
        </span>
        <span v-if="search.trim() && !searchPopoverOpen" class="mm-active-tag">
          <Search :size="10" aria-hidden="true" />
          <span class="mm-active-tag__text">{{ search.trim() }}</span>
          <button type="button" aria-label="清除搜索关键词" title="清除搜索关键词" @click="search = ''">
            <X :size="11" aria-hidden="true" />
          </button>
        </span>
      </div>

      <div v-if="batchMode" class="mm-batch-bar">
        <VuiCheckbox
          value="all"
          :label="`已选 ${batchIds.length}`"
          aria-label="全选备忘录"
          :checked="filteredMemos.length > 0 && batchIds.length === filteredMemos.length"
          :indeterminate="batchIds.length > 0 && batchIds.length < filteredMemos.length"
          @update:checked="selectAllBatch"
        />
        <div class="mm-batch-bar__ops">
          <VuiButton
            v-if="activeFilter !== 'trash'"
            size="small"
            variant="text"
            tone="neutral"
            :disabled="!batchIds.length"
            @click="batchMoveModal.target = '__none__'; batchMoveModal.show = true"
          >
            <template #icon-before><FolderInput :size="12" aria-hidden="true" /></template>
            移动
          </VuiButton>
          <VuiButton
            v-if="activeFilter === 'trash'"
            size="small"
            variant="text"
            tone="brand"
            :disabled="!batchIds.length"
            @click="batchTrashOrRestore"
          >
            恢复
          </VuiButton>
          <VuiPopconfirm
            v-else
            ok-text="移入回收站"
            cancel-text="取消"
            type="error"
            :disabled="!batchIds.length"
            :content="`将选中的 ${batchIds.length} 条备忘录移入回收站？`"
            @confirm="batchTrashOrRestore"
          >
            <VuiButton size="small" variant="text" tone="error" :disabled="!batchIds.length">删除</VuiButton>
          </VuiPopconfirm>
          <VuiPopconfirm
            v-if="activeFilter === 'trash' && batchIds.length > 0"
            ok-text="彻底删除"
            cancel-text="取消"
            type="error"
            :content="`彻底删除已选中的 ${batchIds.length} 条备忘录？此操作不可撤销。`"
            @confirm="batchDeleteForever"
          >
            <VuiButton size="small" variant="text" tone="error">销毁</VuiButton>
          </VuiPopconfirm>
        </div>
      </div>

      <Transition name="mm-search-pop">
        <div
          v-if="searchPopoverOpen"
          ref="searchPopRef"
          class="mm-search-pop-bar"
          role="search"
          @keydown.esc.stop="searchPopoverOpen = false"
        >
          <VuiInput
            v-model:value="search"
            size="small"
            clearable
            width="100%"
            placeholder="搜索备忘或标签…"
            aria-label="搜索关键词"
          >
            <template #prefix><Search :size="13" aria-hidden="true" /></template>
          </VuiInput>
          <button
            type="button"
            class="mm-bare-btn"
            title="收起搜索框 (Esc)"
            aria-label="收起搜索框"
            @click="searchPopoverOpen = false"
          >
            <X :size="14" aria-hidden="true" />
          </button>
        </div>
      </Transition>

      <footer class="mm-list-foot" aria-label="备忘录列表操作">
        <button
          type="button"
          class="mm-scope-btn"
          :title="layoutMode === 'wide' ? (showInlineNav ? '收起分类栏' : '展开分类栏') : '切换视图、分类与标签'"
          @click="toggleCategoryNav"
        >
          <span v-if="activeCategory" class="mm-dot-mark" :style="{ background: activeCategory.color }" aria-hidden="true" />
          <PanelLeft v-else :size="14" class="mm-scope-btn__icon" aria-hidden="true" />
          <span class="mm-scope-btn__label">{{ currentHeading }}</span>
          <span class="mm-scope-btn__count">{{ filteredMemos.length }}</span>
          <ChevronDown v-if="layoutMode !== 'wide'" :size="12" class="mm-scope-btn__caret" aria-hidden="true" />
        </button>

        <div class="mm-list-foot__ops">
          <button
            type="button"
            class="mm-bare-btn"
            :class="{ 'is-active': searchPopoverOpen || Boolean(search.trim()) }"
            title="搜索备忘录 (⌘F)"
            aria-label="搜索备忘录"
            :aria-pressed="searchPopoverOpen"
            @click="searchPopoverOpen = !searchPopoverOpen"
          >
            <Search :size="14" aria-hidden="true" />
          </button>

          <VuiPopover v-model:open="sortPopoverOpen" placement="top-end" :arrow="false" :offset="8">
            <button
              type="button"
              class="mm-bare-btn"
              :title="`排序方式：${currentSortLabel}`"
              aria-label="切换排序方式"
            >
              <ArrowUpDown :size="14" aria-hidden="true" />
            </button>
            <template #content>
              <div class="mm-pop-menu">
                <button
                  v-for="opt in sortOptions"
                  :key="opt.value"
                  type="button"
                  class="mm-pop-menu__item"
                  :class="{ 'is-active': sortMode === opt.value }"
                  @click="sortMode = opt.value; sortPopoverOpen = false"
                >
                  <span>{{ opt.label }}</span>
                  <Check v-if="sortMode === opt.value" :size="12" aria-hidden="true" />
                </button>
              </div>
            </template>
          </VuiPopover>

          <button
            type="button"
            class="mm-bare-btn"
            :class="{ 'is-active': batchMode }"
            :aria-label="batchMode ? '退出批量管理' : '批量管理'"
            :title="batchMode ? '退出批量管理' : '批量移动或删除'"
            :aria-pressed="batchMode"
            @click="toggleBatchMode"
          >
            <ListChecks :size="14" aria-hidden="true" />
          </button>

          <VuiPopconfirm
            v-if="activeFilter === 'trash' && counts.trash > 0"
            ok-text="清空回收站"
            cancel-text="取消"
            type="error"
            :content="`彻底清空回收站中的 ${counts.trash} 条备忘录？此操作不可撤销。`"
            @confirm="handleEmptyTrash"
          >
            <button type="button" class="mm-bare-btn is-danger" title="清空回收站" aria-label="清空回收站">
              <Trash2 :size="14" aria-hidden="true" />
            </button>
          </VuiPopconfirm>

          <button
            v-else-if="activeFilter !== 'trash'"
            type="button"
            class="mm-bare-btn is-active"
            title="新建备忘 (⌘N)"
            aria-label="新建备忘"
            @click="createMemo"
          >
            <Plus :size="16" aria-hidden="true" />
          </button>
        </div>
      </footer>
    </section>

    <!-- 右侧内容编辑工作台（支持一键放大占满整个右侧） -->
    <section v-if="showEditorPane" class="mm-editor-col" aria-label="备忘录编辑器">
      <div v-if="!selectedMemo" class="mm-empty-stage">
        <VuiEmpty :image="false" :description="activeFilter === 'trash' ? '回收站中没有选中的备忘录' : '选择左侧备忘录开始阅读或编辑'">
          <template v-if="activeFilter !== 'trash'" #extra>
            <VuiButton size="small" type="primary" @click="createMemo">
              <template #icon-before><Plus :size="13" aria-hidden="true" /></template>
              新建备忘
            </VuiButton>
          </template>
        </VuiEmpty>
      </div>

      <template v-else>
        <div v-if="isViewingTrash" class="mm-trash-banner">
          <span>该备忘录位于回收站中（只读），恢复后可继续编辑。</span>
          <div class="mm-trash-banner__ops">
            <VuiButton size="small" type="primary" @click="restoreCurrent">
              <template #icon-before><RotateCcw :size="12" aria-hidden="true" /></template>
              恢复
            </VuiButton>
            <VuiPopconfirm
              ok-text="彻底删除"
              cancel-text="取消"
              type="error"
              content="彻底删除这条备忘录？此操作不可撤销。"
              @confirm="deleteCurrentForever"
            >
              <VuiButton size="small" variant="soft" tone="error">彻底删除</VuiButton>
            </VuiPopconfirm>
          </div>
        </div>

        <header class="mm-editor-bar">
          <div class="mm-editor-bar__left">
            <button
              v-if="layoutMode === 'single'"
              type="button"
              class="mm-back-btn"
              @click="singlePane = 'list'"
            >
              <ArrowLeft :size="14" aria-hidden="true" />
              <span>列表</span>
            </button>
            <button
              v-else
              type="button"
              class="mm-bare-btn"
              :class="{ 'is-active': focusEditor }"
              :title="focusEditor ? '还原分栏视图 (⇧⌘F)' : '放大内容区占满右侧 (⇧⌘F)'"
              :aria-label="focusEditor ? '还原分栏视图' : '放大内容区'"
              :aria-pressed="focusEditor"
              @click="focusEditor = !focusEditor"
            >
              <Minimize2 v-if="focusEditor" :size="14" aria-hidden="true" />
              <Maximize2 v-else :size="14" aria-hidden="true" />
            </button>

            <VuiSelect
              :value="draft.categoryId || '__none__'"
              :options="categorySelectOptions"
              :disabled="isViewingTrash"
              size="small"
              width="98px"
              aria-label="所属分类"
              class="mm-editor-category"
              @update:value="onChangeDraftCategory"
            />

            <VuiPopover v-if="!isViewingTrash" placement="bottom-start" :arrow="false" :offset="6">
              <button type="button" class="mm-bare-btn" title="标记颜色" aria-label="设置标记颜色">
                <span v-if="activeColorSwatch" class="mm-color-dot-trigger" :style="{ background: activeColorSwatch }" aria-hidden="true" />
                <Palette v-else :size="14" aria-hidden="true" />
              </button>
              <template #content>
                <div class="mm-color-dots">
                  <button
                    v-for="c in MEMO_CARD_COLORS"
                    :key="c.id"
                    type="button"
                    class="mm-color-dot"
                    :class="{ 'is-active': draft.color === c.id }"
                    :title="c.label"
                    :aria-label="c.label"
                    :style="{ background: c.id === 'default' ? 'var(--app-fill-strong)' : c.swatch }"
                    @click="onChangeDraftColor(c.id)"
                  >
                    <Check
                      v-if="draft.color === c.id"
                      :size="10"
                      :style="{ color: c.id === 'default' ? 'var(--app-text)' : '#ffffff' }"
                      aria-hidden="true"
                    />
                  </button>
                </div>
              </template>
            </VuiPopover>
          </div>

          <div class="mm-editor-bar__right">
            <button
              v-if="!isViewingTrash"
              type="button"
              class="mm-bare-btn"
              :class="{ 'is-active': draft.pinned }"
              :title="draft.pinned ? '取消置顶' : '置顶备忘'"
              :aria-label="draft.pinned ? '取消置顶' : '置顶备忘'"
              @click="toggleDraftPin"
            >
              <PinOff v-if="draft.pinned" :size="14" aria-hidden="true" />
              <Pin v-else :size="14" aria-hidden="true" />
            </button>

            <button
              type="button"
              class="mm-bare-btn"
              title="复制全文"
              aria-label="复制全文"
              @click="copyCurrentMemo"
            >
              <Copy :size="14" aria-hidden="true" />
            </button>

            <button
              type="button"
              class="mm-bare-btn"
              title="导出为 Markdown 文件"
              aria-label="导出为 Markdown 文件"
              @click="downloadSingleMarkdown"
            >
              <Download :size="14" aria-hidden="true" />
            </button>

            <VuiPopconfirm
              v-if="!isViewingTrash"
              placement="bottom-end"
              ok-text="移入回收站"
              cancel-text="取消"
              type="error"
              :content="`将「${displayTitle(selectedMemo)}」移入回收站？`"
              @confirm="trashCurrent"
            >
              <button
                type="button"
                class="mm-bare-btn is-danger"
                title="移入回收站"
                aria-label="移入回收站"
              >
                <Trash2 :size="14" aria-hidden="true" />
              </button>
            </VuiPopconfirm>
          </div>
        </header>

        <div class="mm-meta-strip">
          <div class="mm-meta-strip__inner">
            <input
              v-model="draft.title"
              class="mm-title-input"
              type="text"
              :readonly="isViewingTrash"
              placeholder="输入标题…"
              maxlength="120"
            />

            <div class="mm-tags-row">
              <span v-for="tag in draft.tags" :key="tag" class="mm-tag-pill">
                <span># {{ tag }}</span>
                <button v-if="!isViewingTrash" type="button" aria-label="移除标签" @click="removeTag(tag)">
                  <X :size="11" aria-hidden="true" />
                </button>
              </span>
              <input
                v-if="!isViewingTrash && draft.tags.length < 12"
                v-model="newTagText"
                class="mm-tag-input"
                type="text"
                placeholder="+ 添加标签"
                maxlength="24"
                @keydown.enter.prevent="addTag"
                @blur="addTag"
              />
            </div>
          </div>
        </div>

        <MemoRichEditor
          ref="richEditorRef"
          v-model="draft.content"
          :memo-key="draft.id"
          :readonly="isViewingTrash"
          @open-link="openMemoLink"
        />

        <footer class="mm-editor-foot">
          <div class="mm-editor-foot__left">
            <span>{{ draftCharCount }} 字 · {{ draftLineCount }} 行</span>
            <span
              v-if="draftTaskStats.total > 0"
              class="mm-foot-task"
              :class="{ 'is-done': draftTaskStats.pending === 0 }"
            >
              <CheckSquare :size="11" aria-hidden="true" />
              {{ draftTaskStats.done }}/{{ draftTaskStats.total }}
            </span>
          </div>
          <div
            class="mm-editor-foot__right"
            :title="`创建于 ${formatFullTime(selectedMemo.createdAt)} · 更新于 ${formatFullTime(selectedMemo.updatedAt)}`"
          >
            <span class="mm-foot-created">创建 {{ formatCompactTime(selectedMemo.createdAt) }}</span>
            <span>更新 {{ formatCompactTime(selectedMemo.updatedAt) }}</span>
          </div>
        </footer>
      </template>
    </section>

    <!-- 分类新建/编辑弹窗 -->
    <VuiModalDialog v-model:open="catModal.show" :aria-label="catModal.id ? '编辑分类' : '新建分类'" width="416px">
      <VuiModalHeader :title="catModal.id ? '编辑分类' : '新建分类'" />
      <VuiModalBody>
        <div class="mm-dialog-fields">
          <div class="mm-dialog-field">
            <label for="memo-category-name">分类名称</label>
            <VuiInput
              id="memo-category-name"
              v-model:value="catModal.name"
              width="100%"
              placeholder="例如：项目资料、账号备注、学习笔记"
              :max-length="24"
              @keyup.enter="submitCategoryModal"
            />
          </div>

          <div class="mm-dialog-field">
            <span>标识颜色</span>
            <div class="mm-palette-grid">
              <button
                v-for="color in MEMO_CATEGORY_COLORS"
                :key="color"
                type="button"
                class="mm-palette-swatch"
                :class="{ 'is-active': catModal.color === color }"
                :style="{ background: color }"
                @click="catModal.color = color"
              >
                <Check v-if="catModal.color === color" :size="12" aria-hidden="true" />
              </button>
            </div>
          </div>

          <div class="mm-dialog-field">
            <span>图标</span>
            <div class="mm-icon-grid">
              <button
                v-for="ic in MEMO_CATEGORY_ICONS"
                :key="ic.id"
                type="button"
                class="mm-icon-choice"
                :class="{ 'is-active': catModal.icon === ic.id }"
                :title="ic.label"
                @click="catModal.icon = ic.id"
              >
                <component
                  :is="categoryIconComp(ic.id)"
                  :size="16"
                  :style="catModal.icon === ic.id ? { color: catModal.color } : undefined"
                  aria-hidden="true"
                />
              </button>
            </div>
          </div>
        </div>
      </VuiModalBody>
      <VuiModalFooter
        :btns="[
          { key: 'cancel', variant: 'soft', tone: 'neutral', children: '取消', onClick: () => { catModal.show = false; } },
          { key: 'save', type: 'primary', children: catModal.id ? '保存修改' : '创建分类', loading: catModal.saving, onClick: submitCategoryModal },
        ]"
      />
    </VuiModalDialog>

    <!-- 删除分类弹窗 -->
    <VuiModalDialog v-model:open="deleteCatModal.show" aria-label="删除分类" width="396px">
      <VuiModalHeader title="删除分类" />
      <VuiModalBody>
        <div class="mm-dialog-fields">
          <p>
            确定删除分类「<strong>{{ deleteCatModal.category?.name }}</strong>」？该分类的备忘录将保留并移动到下方选定的分类。
          </p>
          <VuiSelect
            v-model:value="deleteCatModal.moveTo"
            width="100%"
            size="small"
            :options="categorySelectOptions.filter((o) => o.value !== deleteCatModal.category?.id)"
          />
        </div>
      </VuiModalBody>
      <VuiModalFooter
        :btns="[
          { key: 'cancel', variant: 'soft', tone: 'neutral', children: '取消', onClick: () => { deleteCatModal.show = false; } },
          { key: 'delete', variant: 'soft', tone: 'error', children: '确认删除', loading: deleteCatModal.deleting, onClick: confirmDeleteCategory },
        ]"
      />
    </VuiModalDialog>

    <!-- 移动分类弹窗（批量与右键单条共用） -->
    <VuiModalDialog v-model:open="batchMoveModal.show" :aria-label="singleMoveIds.length ? '移动到分类' : '批量移动分类'" width="380px">
      <VuiModalHeader :title="singleMoveIds.length ? '移动到分类' : '批量移动分类'" />
      <VuiModalBody>
        <div class="mm-dialog-fields">
          <p v-if="singleMoveIds.length">请选择目标分类：</p>
          <p v-else>
            将已选中的 <strong>{{ batchIds.length }}</strong> 条备忘录移动到下方选定的分类。
          </p>
          <VuiSelect
            v-model:value="batchMoveModal.target"
            width="100%"
            size="small"
            :options="categorySelectOptions"
          />
        </div>
      </VuiModalBody>
      <VuiModalFooter
        :btns="[
          { key: 'cancel', variant: 'soft', tone: 'neutral', children: '取消', onClick: () => { batchMoveModal.show = false; } },
          { key: 'move', type: 'primary', children: '确认移动', loading: batchMoveModal.moving, onClick: confirmBatchMove },
        ]"
      />
    </VuiModalDialog>

    <!-- 彻底删除单条备忘确认弹窗 -->
    <VuiModalDialog
      :open="Boolean(pendingDeleteMemo)"
      aria-label="彻底删除备忘录"
      width="360px"
      @update:open="onDeleteConfirmOpenChange"
    >
      <VuiModalHeader title="彻底删除备忘录" />
      <VuiModalBody>
        <p class="mm-confirm-copy">
          确定彻底删除「<strong>{{ pendingDeleteMemo ? displayTitle(pendingDeleteMemo) : '' }}</strong>」？此操作不可撤销。
        </p>
      </VuiModalBody>
      <VuiModalFooter
        :btns="[
          { key: 'cancel', variant: 'soft', tone: 'neutral', children: '取消', disabled: pendingDeleteBusy, onClick: () => { pendingDeleteMemo = null; } },
          { key: 'delete', variant: 'soft', tone: 'error', children: '彻底删除', loading: pendingDeleteBusy, onClick: confirmDeleteSingleForever },
        ]"
      />
    </VuiModalDialog>

    <!-- 备忘录列表卡片右键菜单 -->
    <VuiContextMenuBase :id="memoCardMenuId" :theme="theme.dark ? 'dark' : 'light'" @visibility-change="onMemoMenuVisibility">
      <template v-if="menuMemo">
        <template v-if="menuMemo.deletedAt == null">
          <VuiContextMenuItem @click="menuTogglePin">
            <span class="mm-ctx-item">
              <PinOff v-if="menuMemo.pinned" :size="13" aria-hidden="true" />
              <Pin v-else :size="13" aria-hidden="true" />
              <span>{{ menuMemo.pinned ? "取消置顶" : "置顶备忘" }}</span>
            </span>
          </VuiContextMenuItem>
          <VuiContextMenuItem @click="menuMoveCategory">
            <span class="mm-ctx-item">
              <FolderInput :size="13" aria-hidden="true" />
              <span>移动到分类…</span>
            </span>
          </VuiContextMenuItem>
          <VuiContextMenuSeparator />
          <VuiContextMenuItem @click="menuCopyMemo">
            <span class="mm-ctx-item">
              <Copy :size="13" aria-hidden="true" />
              <span>复制全文</span>
            </span>
          </VuiContextMenuItem>
          <VuiContextMenuItem @click="menuDuplicateMemo">
            <span class="mm-ctx-item">
              <CopyPlus :size="13" aria-hidden="true" />
              <span>创建副本</span>
            </span>
          </VuiContextMenuItem>
          <VuiContextMenuItem @click="menuExportMarkdown">
            <span class="mm-ctx-item">
              <Download :size="13" aria-hidden="true" />
              <span>导出 Markdown</span>
            </span>
          </VuiContextMenuItem>
          <VuiContextMenuSeparator />
          <VuiContextMenuItem class="mm-menu-danger" @click="menuTrashMemo">
            <span class="mm-ctx-item">
              <Trash2 :size="13" aria-hidden="true" />
              <span>移入回收站</span>
            </span>
          </VuiContextMenuItem>
        </template>
        <template v-else>
          <VuiContextMenuItem @click="menuRestoreMemo">
            <span class="mm-ctx-item">
              <RotateCcw :size="13" aria-hidden="true" />
              <span>恢复备忘</span>
            </span>
          </VuiContextMenuItem>
          <VuiContextMenuSeparator />
          <VuiContextMenuItem class="mm-menu-danger" @click="menuRequestDeleteForever">
            <span class="mm-ctx-item">
              <Trash2 :size="13" aria-hidden="true" />
              <span>彻底删除</span>
            </span>
          </VuiContextMenuItem>
        </template>
      </template>
    </VuiContextMenuBase>
  </section>
</template>

<script lang="ts" src="./MemoView.ts"></script>
<style src="./memo.css"></style>
