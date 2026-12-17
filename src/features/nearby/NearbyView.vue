<template>
  <section ref="root" class="nb-shell" :class="{ 'is-rail-hidden': isNarrow || railCollapsed }" aria-label="局域网传输">
    <aside v-if="!isNarrow && !railCollapsed" class="nb-rail" aria-label="局域网传输导航">
      <NearbyNavPanel
        :section="section"
        :members="store.members"
        :status="store.status"
        :online-label="onlineLabel"
        :unread="unread"
        :active-transfer-count="activeTransfers.length"
        :endpoint="endpoint"
        :desktop="desktop"
        :initializing="store.initializing"
        :settings-unavailable="Boolean(store.settingsError)"
        @select="selectSection"
        @join="openJoin"
        @copy-endpoint="copy(endpoint)"
      />
    </aside>

    <VuiDrawer
      class="nb-below-titlebar"
      :open="isNarrow && navDrawerOpen"
      placement="left"
      width="min(252px, 84vw)"
      aria-label="局域网传输导航"
      mask-closable
      @close="navDrawerOpen = false"
      @update:open="navDrawerOpen = $event"
    >
      <VuiDrawerHeader title="局域网传输" @close="navDrawerOpen = false" />
      <VuiDrawerBody class="nb-nav-drawer-body">
        <NearbyNavPanel
          :section="section"
          :members="store.members"
          :status="store.status"
          :online-label="onlineLabel"
          :unread="unread"
          :active-transfer-count="activeTransfers.length"
          :endpoint="endpoint"
          :desktop="desktop"
          :initializing="store.initializing"
          :settings-unavailable="Boolean(store.settingsError)"
          @select="selectSection"
          @join="openJoin"
          @copy-endpoint="copy(endpoint)"
        />
      </VuiDrawerBody>
    </VuiDrawer>

    <div class="nb-main">
      <header class="nb-topbar">
        <div class="nb-topbar__left">
          <button
            type="button"
            class="nb-bare-btn"
            :aria-label="isNarrow ? '打开导航菜单' : railCollapsed ? '展开左侧栏' : '放大右侧内容区'"
            :title="isNarrow ? '打开导航菜单' : railCollapsed ? '还原分栏' : '收起侧栏，放大内容区'"
            @click="toggleRail"
          >
            <PanelLeftOpen v-if="isNarrow || railCollapsed" :size="15" aria-hidden="true" />
            <PanelLeftClose v-else :size="15" aria-hidden="true" />
          </button>

          <h1 class="nb-topbar__title">{{ currentSectionTitle }}</h1>

          <span v-if="store.initializing" class="nb-topbar__loading" role="status">
            <RefreshCw :size="12" class="nb-spin" aria-hidden="true" />
            正在加载
          </span>
          <button
            v-else-if="profile && !store.settingsError"
            type="button"
            class="nb-status-link"
            :title="`${profile.serverName} · ${onlineLabel}（点击查看群成员）`"
            @click="selectSection('members')"
          >
            <i class="nb-dot" :class="`is-${store.status}`" aria-hidden="true" />
            <span class="nb-status-link__host">{{ profile.serverName }}</span>
            <template v-if="store.status !== 'connecting'">
              <span class="nb-status-link__sep" aria-hidden="true">·</span>
              <span>{{ onlineLabel }}</span>
            </template>
          </button>
          <span v-else-if="!store.settingsError" class="nb-topbar__hint">局域网设备实时同步</span>
        </div>

        <div v-if="store.initializing" class="nb-topbar__actions nb-skeleton-actions" aria-hidden="true">
          <VuiSkeleton v-for="item in 3" :key="item" :width="15" :height="15" active round />
        </div>
        <div v-else-if="!store.settingsError" class="nb-topbar__actions">
          <button
            v-if="profile"
            type="button"
            class="nb-bare-btn"
            aria-label="刷新同步"
            title="刷新同步 (⌘R)"
            :disabled="store.status === 'connecting'"
            @click="store.reconnect()"
          >
            <RefreshCw :size="15" :class="{ 'nb-spin': store.status === 'connecting' }" aria-hidden="true" />
          </button>

          <button
            v-if="section === 'chat' && profile"
            type="button"
            class="nb-bare-btn"
            aria-label="搜索历史记录"
            title="搜索历史记录 (⌘F)"
            @click="openHistorySearch"
          >
            <Search :size="15" aria-hidden="true" />
          </button>

          <button
            v-if="profile"
            type="button"
            class="nb-bare-btn nb-activity-btn"
            :class="{ 'is-accent': drawerOpen }"
            aria-label="传输与最近文件"
            title="传输与最近文件"
            :aria-expanded="drawerOpen"
            @click="drawerOpen = !drawerOpen"
          >
            <PanelRight :size="15" aria-hidden="true" />
            <i v-if="activeTransfers.length" class="nb-activity-btn__dot" aria-hidden="true" />
          </button>
        </div>
      </header>

      <div v-if="!store.initializing && !store.settingsError && store.connectionError" class="nb-offline-bar" role="status">
        <VuiAlert type="warning" show-icon :message="store.connectionError" :closable="false" flex />
        <VuiButton v-if="desktop" variant="soft" tone="neutral" size="small" @click="openJoin">重新配对</VuiButton>
      </div>

      <div v-if="store.initializing" class="nb-chat" aria-busy="true">
        <div class="nearby-timeline-frame" aria-hidden="true">
          <div class="nearby-timeline nb-skeleton-timeline">
            <VuiSkeleton class="nb-skeleton-time" :width="58" :height="9" active round />
            <div class="nb-skeleton-message">
              <VuiSkeleton :width="28" circle active />
              <div class="nb-skeleton-message__body">
                <VuiSkeleton :width="56" :height="9" active round />
                <VuiSkeleton class="nb-skeleton-bubble" width="100%" :height="46" active />
              </div>
            </div>
            <div class="nb-skeleton-message nb-skeleton-message--outgoing">
              <VuiSkeleton :width="28" circle active />
              <div class="nb-skeleton-message__body">
                <VuiSkeleton :width="42" :height="9" active round />
                <VuiSkeleton class="nb-skeleton-bubble" width="100%" :height="36" active />
              </div>
            </div>
            <div class="nb-skeleton-message">
              <VuiSkeleton :width="28" circle active />
              <div class="nb-skeleton-message__body">
                <VuiSkeleton :width="56" :height="9" active round />
                <VuiSkeleton class="nb-skeleton-bubble" width="76%" :height="36" active />
              </div>
            </div>
          </div>
        </div>
        <footer class="nb-composer" aria-hidden="true">
          <div class="nb-composer__box">
            <div class="nb-skeleton-input">
              <VuiSkeleton width="44%" :height="11" active round />
            </div>
            <div class="nb-composer__bar">
              <div class="nb-composer__tools nb-skeleton-actions">
                <VuiSkeleton v-for="item in 3" :key="item" :width="15" :height="15" active round />
              </div>
              <VuiSkeleton :width="54" :height="26" active round />
            </div>
          </div>
        </footer>
      </div>
      <div v-else-if="store.settingsError" class="nb-chat">
        <div class="nearby-timeline-frame">
          <div class="nearby-timeline">
            <div class="nb-empty">
              <div class="nb-settings-error" role="alert">
                <CircleAlert :size="26" class="nb-empty__glyph" aria-hidden="true" />
                <h2>无法读取局域网传输设置</h2>
                <p>{{ store.settingsError }}</p>
              </div>
              <VuiButton type="primary" @click="store.start()">
                <template #icon-before><RefreshCw :size="15" aria-hidden="true" /></template>
                重试
              </VuiButton>
            </div>
          </div>
        </div>
      </div>
      <!-- 共享群组会话 -->
      <div v-else-if="section === 'chat'" class="nb-chat">
        <div class="nearby-timeline-frame">
          <div ref="timeline" class="nearby-timeline" aria-label="群组消息" role="log" @scroll.passive="updateScroll">
            <div v-if="!store.messages.length" class="nb-empty">
              <Link2 v-if="!profile" :size="28" class="nb-empty__glyph" aria-hidden="true" />
              <MessageSquare v-else :size="26" class="nb-empty__glyph" aria-hidden="true" />
              <h2>{{ !profile ? "加入共享群组" : connected ? "还没有消息记录" : "暂无可显示的消息" }}</h2>
              <p v-if="!profile">
                {{ desktop ? "在局域网电脑端打开 Transfer 的近传功能，通过扫码、导入二维码图片或粘贴邀请串即可接入。" : "请在随心百宝 macOS 桌面应用中加入共享群组。" }}
              </p>
              <p v-else-if="connected">直接输入文字、粘贴截图，或将文件与文件夹拖放到此处实时同步。</p>
              <VuiButton v-if="!profile && desktop" type="primary" @click="openJoin">
                <template #icon-before><QrCode :size="15" aria-hidden="true" /></template>
                加入共享群组
              </VuiButton>
            </div>

            <div v-else class="nearby-message-list">
              <div v-if="store.loadingHistory" class="nearby-history-status">正在加载更早消息…</div>
              <VuiButton v-else-if="store.hasMore" class="nearby-older" variant="text" size="small" :disabled="!connected" @click="older">
                上滑或点击加载更早消息
              </VuiButton>
              <div v-else-if="store.messages.length >= historyPageSize" class="nearby-history-status">已显示全部消息</div>
              <template v-for="{ message, time, grouped, outgoing, transfer, action } in chatRows" :key="message.id">
                <div v-if="time" class="nearby-time">{{ time }}</div>
                <NearbyMessageRow
                  :message="message"
                  :transfer="transfer"
                  :grouped="grouped"
                  :outgoing="outgoing"
                  :highlighted="highlighted === message.id"
                  :file-label="message.kind === 'file' ? messageFileLabel(message) : undefined"
                  :action-label="action && transferActionLabels[action]"
                  :action-primary="action === 'accept'"
                  :action-disabled="!connected || fileBusy.has(message.id)"
                  @context="openMessageMenu"
                  @jump="jump"
                  @link="openLink"
                  @preview="openPreview(message, $event)"
                  @open="localAction(message.id, 'open')"
                  @action="action && fileAction(message.id, action)"
                  @resize="preserveTimeline"
                />
              </template>
            </div>
          </div>
          <VuiButton
            v-if="!atBottom && store.messages.length"
            class="nearby-latest"
            :class="{ 'has-unread': unread }"
            :type="unread ? 'primary' : undefined"
            :variant="unread ? undefined : 'soft'"
            :tone="unread ? undefined : 'neutral'"
            shape="round"
            size="small"
            @click="scrollLatest"
          >
            <template #icon-before><ArrowDown :size="13" /></template>
            {{ unread ? (unread > 99 ? '99+' : unread) + ' 条新消息' : '回到底部' }}
          </VuiButton>
        </div>

        <footer v-if="profile" class="nb-composer">
          <div class="nb-composer__box" :class="{ 'is-disabled': !connected || sendBusy }">
            <div v-if="reply" class="nb-reply-strip">
              <div class="nb-reply-strip__copy">
                <Reply :size="12" class="nb-reply-strip__icon" aria-hidden="true" />
                <strong>{{ reply.senderName }}</strong>
                <span>{{ messageSnippet(reply) }}</span>
              </div>
              <button type="button" class="nb-bare-btn nb-bare-btn--xs" aria-label="取消引用" title="取消引用" @click="reply = null">
                <X :size="13" aria-hidden="true" />
              </button>
            </div>

            <div v-if="pending.length" class="nb-pending-chips">
              <button
                v-for="item in pending"
                :key="item.id"
                type="button"
                class="nb-file-chip"
                :title="`点击移除：${item.name}`"
                :disabled="sendBusy"
                @click="pending = pending.filter(({ id }) => id !== item.id)"
              >
                <component :is="fileTypeIcon(item.name)" :size="13" aria-hidden="true" />
                <span>{{ item.name }}</span>
                <X :size="12" aria-hidden="true" />
              </button>
            </div>

            <textarea
              ref="editor"
              v-model="text"
              class="nb-composer__input"
              rows="1"
              aria-label="输入群组消息"
              :disabled="!connected || sendBusy"
              :placeholder="connected ? '输入消息，⌘V 粘贴截图，或拖放文件到这里…' : undefined"
              @keydown="composerKey"
              @paste="paste"
              @input="resizeEditor"
            />

            <div class="nb-composer__bar">
              <div class="nb-composer__tools">
                <button
                  type="button"
                  class="nb-tool-btn"
                  title="发送文件 (⌘O)"
                  aria-label="发送文件"
                  :disabled="!connected || sendBusy"
                  @click="chooseFiles()"
                >
                  <Paperclip :size="14" aria-hidden="true" />
                  <span>文件</span>
                </button>
                <button
                  type="button"
                  class="nb-tool-btn"
                  title="发送文件夹"
                  aria-label="发送文件夹"
                  :disabled="!connected || sendBusy"
                  @click="chooseFiles(true)"
                >
                  <Folder :size="14" aria-hidden="true" />
                  <span>文件夹</span>
                </button>
                <button
                  type="button"
                  class="nb-tool-btn"
                  title="读取剪贴板截图"
                  aria-label="发送截图"
                  :disabled="!connected || sendBusy"
                  @click="chooseClipboardImage"
                >
                  <Image :size="14" aria-hidden="true" />
                  <span>截图</span>
                </button>
                <VuiPopover
                  v-model:open="emojiOpen"
                  placement="top-start"
                  :arrow="false"
                  :offset="8"
                  :disabled="!connected || sendBusy"
                >
                  <button
                    type="button"
                    class="nb-tool-btn"
                    title="插入表情"
                    aria-label="插入表情"
                    :disabled="!connected || sendBusy"
                    :aria-expanded="emojiOpen"
                  >
                    <Smile :size="14" aria-hidden="true" />
                    <span>表情</span>
                  </button>
                  <template #content>
                    <div class="nb-emoji-grid">
                      <button
                        v-for="emoji in emojis"
                        :key="emoji"
                        type="button"
                        class="nb-emoji-btn"
                        @click="insertEmoji(emoji)"
                      >
                        {{ emoji }}
                      </button>
                    </div>
                  </template>
                </VuiPopover>
              </div>

              <div class="nb-composer__submit">
                <span class="nb-shortcut-hint">Enter 发送</span>
                <VuiButton
                  v-if="text.trim() && pending.length"
                  size="small"
                  variant="soft"
                  tone="neutral"
                  :disabled="!canSubmit"
                  @click="send(true)"
                >
                  仅发文件
                </VuiButton>
                <VuiButton
                  type="primary"
                  size="small"
                  :loading="sendBusy"
                  :disabled="!canSubmit"
                  @click="send()"
                >
                  <template #icon-after><Send :size="13" aria-hidden="true" /></template>
                  发送
                </VuiButton>
              </div>
            </div>
          </div>
        </footer>
      </div>

      <section v-else-if="section === 'transfers'" class="nb-subpage" aria-label="传输任务">
        <div class="nb-subpage__inner">
          <div class="nb-toolbar">
            <div class="nb-segmented" role="tablist" aria-label="传输状态筛选">
              <button
                v-for="filter in transferFilters"
                :key="filter.id"
                type="button"
                role="tab"
                :aria-selected="transferFilter === filter.id"
                :class="{ 'is-active': transferFilter === filter.id }"
                @click="transferFilter = filter.id"
              >
                <span>{{ filter.name }}</span>
                <em v-if="transferCounts[filter.id] > 0">{{ transferCounts[filter.id] }}</em>
              </button>
            </div>
          </div>

          <div v-if="!transferRows.length" class="nb-card-empty">
            <VuiEmpty :image="false" description="当前筛选下暂无传输任务" />
          </div>

          <div v-else class="nb-panel-list">
            <article v-for="item in transferRows" :key="item.id" class="nb-list-row nb-transfer-row">
              <button
                type="button"
                class="nb-transfer-row__preview"
                :aria-label="`快速查看 ${item.name}`"
                :title="item.status === 'complete' ? '快速查看' : undefined"
                :disabled="item.status !== 'complete'"
                @click="localAction(item.id, 'preview')"
              >
                <NearbyFileThumb :file="item" :available="item.status === 'complete'" />
              </button>

              <div class="nb-list-row__main">
                <strong class="nb-transfer-row__name" :title="item.name">{{ item.name }}</strong>
                <div class="nb-transfer-row__details">
                  <small class="nb-meta-inline">
                    <VuiTag size="small" :color="transferStatusColor(item.status)">
                      {{ statusLabels[item.status] }}
                    </VuiTag>
                    <ArrowUpRight v-if="item.upload" :size="12" aria-hidden="true" />
                    <ArrowDownLeft v-else :size="12" aria-hidden="true" />
                    <span>{{ item.upload ? "发送" : "接收" }}</span>
                    <span>·</span>
                    <span>{{ formatBytes(item.size) }}</span>
                    <template v-if="item.status === 'running' || item.status === 'paused'">
                      <span>·</span>
                      <span>{{ formatBytes(item.offset) }} ({{ transferProgress(item) }}%)</span>
                    </template>
                  </small>
                  <div
                    v-if="item.status !== 'cancelled' || !item.upload"
                    class="nb-list-row__actions"
                    role="group"
                    :aria-label="`${item.name} 的操作`"
                  >
                    <template v-if="item.status === 'complete'">
                      <VuiButton size="small" variant="text" tone="neutral" @click="localAction(item.id, 'open')">打开</VuiButton>
                      <VuiButton size="small" variant="text" tone="neutral" @click="localAction(item.id, 'reveal')">定位</VuiButton>
                      <VuiButton size="small" variant="text" tone="neutral" @click="localAction(item.id, 'save')">另存</VuiButton>
                    </template>
                    <template v-else>
                      <VuiButton
                        v-if="item.status === 'running'"
                        size="small"
                        variant="text"
                        tone="neutral"
                        :disabled="fileBusy.has(item.id)"
                        @click="fileAction(item.id, 'pause')"
                      >
                        暂停
                      </VuiButton>
                      <VuiButton
                        v-else-if="item.status === 'paused'"
                        size="small"
                        variant="text"
                        tone="brand"
                        :disabled="!connected || fileBusy.has(item.id)"
                        @click="fileAction(item.id, 'resume')"
                      >
                        继续
                      </VuiButton>
                      <VuiButton
                        v-else-if="item.status === 'failed' || (item.status === 'cancelled' && !item.upload)"
                        size="small"
                        variant="text"
                        tone="brand"
                        :disabled="!connected || fileBusy.has(item.id)"
                        @click="fileAction(item.id, 'retry')"
                      >
                        重试
                      </VuiButton>
                      <VuiButton
                        v-if="item.status !== 'cancelled'"
                        size="small"
                        variant="text"
                        tone="error"
                        :disabled="fileBusy.has(item.id)"
                        @click="fileAction(item.id, 'cancel')"
                      >
                        取消
                      </VuiButton>
                    </template>
                  </div>
                </div>
                <small v-if="item.error" class="nb-row-error">{{ item.error }}</small>
                <VuiProgress
                  v-if="item.status === 'running' || item.status === 'paused'"
                  class="nb-progress"
                  type="line"
                  size="small"
                  width="100%"
                  :value="transferProgress(item)"
                  :progress-color="item.status === 'paused' ? 'var(--app-muted)' : 'var(--app-accent)'"
                  :show-label="false"
                  aria-label="附件传输进度"
                />
              </div>
            </article>
          </div>
        </div>
      </section>

      <!-- 历史记录 -->
      <section v-else-if="section === 'history'" class="nb-subpage" aria-label="历史记录">
        <div class="nb-subpage__inner">
          <div class="nb-history-bar">
            <VuiInput
              v-model:value="query"
              size="small"
              clearable
              width="100%"
              class="nb-history-bar__search"
              placeholder="搜索消息、文件或成员…"
              aria-label="搜索历史记录"
            >
              <template #prefix><Search :size="13" aria-hidden="true" /></template>
            </VuiInput>

            <VuiSelect
              :value="historySender || '__all__'"
              size="small"
              width="124px"
              class="nb-history-bar__sender"
              :options="senderSelectOptions"
              aria-label="按成员筛选"
              @update:value="onSenderFilterChange"
            />

            <div class="nb-segmented" role="tablist" aria-label="消息类型筛选">
              <button
                v-for="filter in historyFilters"
                :key="filter.id"
                type="button"
                role="tab"
                :aria-selected="historyFilter === filter.id"
                :class="{ 'is-active': historyFilter === filter.id }"
                @click="historyFilter = filter.id"
              >
                {{ filter.name }}
              </button>
            </div>
          </div>

          <div v-if="!historyRows.length && !store.loadingHistory" class="nb-card-empty">
            <VuiEmpty
              :image="false"
              :description="query || historySender || historyFilter !== 'all' ? '没有匹配的历史记录' : '暂无历史记录'"
            />
          </div>

          <div v-else class="nb-panel-list">
            <article v-for="message in historyRows" :key="message.id" class="nb-list-row">
              <component
                :is="message.kind === 'file' ? fileTypeIcon(message.name) : MessageSquare"
                :size="17"
                class="nb-file-glyph"
                :class="message.kind === 'file' ? fileToneClass(message.name) : 'is-muted'"
                aria-hidden="true"
              />

              <div class="nb-list-row__main">
                <strong class="nb-history-snippet" :title="messageSnippet(message)">{{ messageSnippet(message) }}</strong>
                <small class="nb-meta-inline">
                  <span>{{ message.senderName }}</span>
                  <span>·</span>
                  <span>{{ formatDate.format(new Date(message.createdAt)) }}</span>
                  <template v-if="message.kind === 'file'">
                    <span>·</span>
                    <span>{{ formatBytes(message.size) }}</span>
                  </template>
                </small>
              </div>

              <div class="nb-list-row__actions">
                <VuiButton size="small" variant="text" tone="neutral" @click="jump(message.id)">定位</VuiButton>
                <VuiButton size="small" variant="text" tone="neutral" @click="startReply(message)">引用</VuiButton>
                <VuiButton v-if="message.kind === 'text'" size="small" variant="text" tone="neutral" @click="copy(message.text || '')">复制</VuiButton>
                <VuiButton
                  v-else-if="message.status === 'complete' && !store.byTransferId.has(message.id)"
                  size="small"
                  variant="soft"
                  tone="brand"
                  :disabled="!connected || fileBusy.has(message.id)"
                  @click="fileAction(message.id, 'accept')"
                >
                  接收
                </VuiButton>
                <VuiButton
                  v-else-if="store.byTransferId.get(message.id)?.status === 'complete'"
                  size="small"
                  variant="soft"
                  tone="neutral"
                  @click="openPreview(message)"
                >
                  预览
                </VuiButton>
                <VuiButton
                  size="small"
                  variant="text"
                  tone="error"
                  class="nb-icon-btn"
                  title="同步删除"
                  aria-label="同步删除"
                  :disabled="!connected"
                  @click="deleteMessage(message)"
                >
                  <template #icon-before><Trash2 :size="13" aria-hidden="true" /></template>
                </VuiButton>
              </div>
            </article>
          </div>

          <div v-if="store.hasMore" class="nb-load-more">
            <VuiButton size="small" variant="soft" tone="neutral" :loading="store.loadingHistory" @click="older">
              {{ store.loadingHistory ? "加载中…" : "加载更多记录" }}
            </VuiButton>
          </div>
        </div>
      </section>

      <!-- 群成员 -->
      <section v-else-if="section === 'members'" class="nb-subpage" aria-label="群成员">
        <div class="nb-subpage__inner">
          <div v-if="!store.members.length" class="nb-card-empty">
            <VuiEmpty :image="false" description="尚未加入群组，暂无成员信息">
              <template v-if="desktop && !profile" #extra>
                <VuiButton size="small" type="primary" @click="openJoin">加入共享群组</VuiButton>
              </template>
            </VuiEmpty>
          </div>

          <div v-else class="nb-member-grid">
            <article v-for="member in store.members" :key="member.id" class="nb-member-card">
              <component
                :is="memberDeviceIcon(member)"
                :size="18"
                class="nb-member-card__glyph"
                :class="{ 'is-online': connected && member.isOnline }"
                aria-hidden="true"
              />
              <div class="nb-copy-col">
                <div class="nb-member-card__head">
                  <strong :title="member.name">{{ member.name }}</strong>
                  <VuiTag v-if="member.isSelf" size="small" color="blue">本机</VuiTag>
                  <VuiTag v-else-if="member.isHost" size="small" color="neutral">群组电脑</VuiTag>
                </div>
                <small>
                  {{ memberRoleLabel(member) }}
                  <template v-if="connected && member.isOnline"> · 在线</template>
                  <template v-else-if="member.lastSeen"> · 最后在线 {{ formatDate.format(new Date(member.lastSeen)) }}</template>
                  <template v-else> · 离线</template>
                </small>
              </div>
              <i class="nb-dot" :class="connected && member.isOnline ? 'is-online' : 'is-offline'" aria-hidden="true" />
            </article>
          </div>
        </div>
      </section>

      <!-- 设置 -->
      <section v-else class="nb-subpage" aria-label="局域网传输设置">
        <div class="nb-subpage__inner nb-settings-stack">
          <SettingsGroup title="接收与提醒">
            <SettingsRow v-for="preference in receivePreferences" :key="preference.id" :label="preference.title">
              <VuiSwitch
                :aria-label="preference.title"
                :checked="store[preference.id]"
                :disabled="!desktop"
                @change="store.setPreference(preference.id, $event)"
              />
              <template #extra>
                <small class="nb-setting-desc">{{ preference.detail }}</small>
              </template>
            </SettingsRow>

            <SettingsRow label="接收目录">
              <div class="nb-setting-actions">
                <VuiButton size="small" variant="soft" tone="neutral" :disabled="!desktop" @click="changeReceiveFolder()">更改</VuiButton>
                <VuiButton size="small" variant="soft" tone="neutral" :disabled="!desktop" @click="openReceiveFolder">打开</VuiButton>
                <VuiButton size="small" variant="text" tone="neutral" :disabled="!desktop" @click="changeReceiveFolder(true)">恢复默认</VuiButton>
              </div>
              <template #extra>
                <code class="nb-setting-code">{{ store.settings.receiveFolder || "使用应用默认目录" }}</code>
              </template>
            </SettingsRow>
          </SettingsGroup>

          <SettingsGroup v-if="profile" title="共享群组">
            <SettingsRow label="设备名称">
              <form class="nb-setting-form" @submit.prevent="rename">
                <VuiInput v-model:value="renameValue" width="156px" size="small" :max-length="64" aria-label="设备名称" />
                <VuiButton
                  size="small"
                  type="primary"
                  html-type="submit"
                  :disabled="!connected || !renameValue.trim() || renameValue.trim() === selfMemberName"
                >
                  保存
                </VuiButton>
              </form>
            </SettingsRow>

            <SettingsRow label="群组电脑">
              <div class="nb-setting-actions">
                <VuiButton size="small" variant="soft" tone="neutral" @click="openJoin">更换群组</VuiButton>
                <VuiButton size="small" variant="soft" tone="error" @click="disconnect">退出群组</VuiButton>
              </div>
              <template #extra>
                <small class="nb-setting-desc">{{ profile.serverName }} · {{ onlineLabel }}</small>
              </template>
            </SettingsRow>

            <SettingsRow label="电脑地址">
              <VuiButton size="small" variant="soft" tone="neutral" @click="copy(endpoint)">
                <template #icon-before><Copy :size="13" aria-hidden="true" /></template>
                复制
              </VuiButton>
              <template #extra>
                <code class="nb-setting-code">{{ endpoint }}</code>
              </template>
            </SettingsRow>

            <SettingsRow label="证书指纹">
              <VuiButton size="small" variant="soft" tone="neutral" @click="copy(profile.pin)">
                <template #icon-before><Copy :size="13" aria-hidden="true" /></template>
                复制
              </VuiButton>
              <template #extra>
                <code class="nb-setting-code">{{ profile.pin }}</code>
              </template>
            </SettingsRow>

            <SettingsRow label="群组聊天记录">
              <VuiButton size="small" variant="soft" tone="error" :disabled="!connected" @click="clearGroup">
                清空记录
              </VuiButton>
              <template #extra>
                <small class="nb-setting-desc">将从群组内所有设备中同步移除历史消息与附件记录。</small>
              </template>
            </SettingsRow>
          </SettingsGroup>

          <SettingsGroup v-else title="共享群组">
            <SettingsRow label="当前状态">
              <VuiButton v-if="desktop" size="small" type="primary" @click="openJoin">
                <template #icon-before><QrCode :size="13" aria-hidden="true" /></template>
                加入群组
              </VuiButton>
              <template #extra>
                <small class="nb-setting-desc">尚未连接任何局域网电脑群组。</small>
              </template>
            </SettingsRow>
          </SettingsGroup>
        </div>
      </section>

      <div v-if="drag" class="nb-drop-mask" aria-live="polite">
        <div class="nb-drop-mask__card">
          <Paperclip :size="24" aria-hidden="true" />
          <strong>松手添加到待发送列表</strong>
          <small>支持单个或多个文件与文件夹</small>
        </div>
      </div>
    </div>

    <NearbyActivityDrawer
      v-if="!store.initializing && !store.settingsError && profile"
      v-model:open="drawerOpen"
      :connected="connected"
      :active-transfers="activeTransfers"
      :latest-files="latestFiles"
      :by-transfer-id="store.byTransferId"
      :file-busy="fileBusy"
      :message-file-label="messageFileLabel"
      @view-transfers="drawerOpen = false; selectSection('transfers')"
      @view-files-history="drawerOpen = false; historyFilter = 'file'; selectSection('history')"
      @file-action="fileAction"
      @open-file="handleDrawerFileClick"
    />

    <NearbyJoinDrawer
      :open="showJoin"
      :device-name="deviceName"
      :invitation="invitation"
      :join-busy="joinBusy"
      :waiting="waiting"
      :join-error="joinError"
      :camera-active="cameraActive"
      :computers="computers"
      :scanning="scanning"
      :scan-error="scanError"
      :paired-server-id="profile?.serverId"
      @update:device-name="deviceName = $event"
      @update:invitation="invitation = $event"
      @close="closeJoin"
      @submit="runJoin()"
      @scan-computers="scanComputers"
      @reconnect-computer="reconnectComputer"
      @start-camera="startCamera"
      @stop-camera="stopCamera"
      @pick-qr="readQr"
      @paste-invitation="pasteInvitation"
      @video-ready="setQrVideo"
    />

    <VuiModalDialog
      :open="Boolean(confirmation)"
      width="400px"
      aria-label="确认群组操作"
      aria-modal="true"
      @update:open="updateConfirmationOpen"
    >
      <VuiModalHeader :title="confirmation?.title ?? ''" />
      <VuiModalBody>
        <p v-if="confirmation" class="nb-confirm-text">{{ confirmation.detail }}</p>
      </VuiModalBody>
      <VuiModalFooter
        :btns="[
          { key: 'cancel', variant: 'soft', tone: 'neutral', children: '取消', disabled: confirmBusy, onClick: () => { confirmation = null; } },
          { key: 'confirm', variant: 'soft', tone: 'error', children: '确认执行', loading: confirmBusy, onClick: confirm },
        ]"
      />
    </VuiModalDialog>

    <VuiContextMenuBase :id="messageMenuId" :theme="theme.dark ? 'dark' : 'light'" @visibility-change="onContextMenuVisibility">
      <template v-if="menuMessage">
        <VuiContextMenuItem v-if="menuMessage.kind === 'text'" @click="copy(menuMessage?.text || '')">
          <Copy :size="13" /> 复制文字
        </VuiContextMenuItem>
        <template v-else>
          <template v-if="store.byTransferId.get(menuMessage.id)?.status === 'complete'">
            <VuiContextMenuItem v-if="menuTarget?.thumbnail" @click="menuMessage && openPreview(menuMessage, menuTarget?.thumbnail ?? undefined)">
              <Eye :size="13" /> 查看详情预览
            </VuiContextMenuItem>
            <VuiContextMenuItem @click="menuMessage && localAction(menuMessage.id, 'open')">打开</VuiContextMenuItem>
            <VuiContextMenuItem @click="menuMessage && localAction(menuMessage.id, 'save')">另存</VuiContextMenuItem>
            <VuiContextMenuItem @click="menuMessage && localAction(menuMessage.id, 'reveal')">定位</VuiContextMenuItem>
            <VuiContextMenuSeparator />
          </template>
          <template v-else-if="fileActions(menuMessage).length">
            <VuiContextMenuItem
              v-for="action in fileActions(menuMessage)"
              :key="action"
              :disabled="!connected || fileBusy.has(menuMessage.id)"
              :class="{ 'nearby-menu-danger': action === 'cancel' }"
              @click="menuMessage && fileAction(menuMessage.id, action)"
            >{{ transferActionLabels[action] }}</VuiContextMenuItem>
            <VuiContextMenuSeparator />
          </template>
        </template>
        <VuiContextMenuItem @click="menuMessage && startReply(menuMessage)"><Reply :size="13" /> 引用回复</VuiContextMenuItem>
        <template v-if="menuMessage.kind === 'file'">
          <VuiContextMenuItem @click="copy(menuMessage?.name || '')"><Copy :size="13" /> 复制文件名</VuiContextMenuItem>
          <VuiContextMenuItem v-if="store.byTransferId.get(menuMessage.id)?.status === 'complete'" @click="menuMessage && copyFilePath(menuMessage.id)">
            <Folder :size="13" /> 复制文件路径
          </VuiContextMenuItem>
        </template>
        <VuiContextMenuSeparator />
        <VuiContextMenuItem class="nearby-menu-danger" :disabled="!connected" @click="onContextMenuDelete">
          <Trash2 :size="13" /> 同步删除
        </VuiContextMenuItem>
      </template>
    </VuiContextMenuBase>

    <NearbyPreviewLightbox
      :preview="preview"
      :path="previewPath"
      :file-label="preview ? messageFileLabel(preview.message) : ''"
      :connected="connected"
      :desktop="desktop"
      :index="previewIndex"
      :total="previewableMessages.length"
      @close="closePreview"
      @step="stepPreview"
      @open="previewAction('open')"
      @reveal="previewAction('reveal')"
      @save="previewAction('save')"
      @reply="replyFromPreview"
      @copy="copy"
      @delete="deleteFromPreview"
    />
  </section>
</template>

<script lang="ts" src="./NearbyView.ts"></script>
<style src="./nearby.css"></style>
