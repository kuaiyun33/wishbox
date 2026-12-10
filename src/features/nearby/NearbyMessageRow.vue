<template>
  <article
    :id="'nearby-msg-' + message.id"
    class="nearby-message"
    :class="{ outgoing, grouped, highlighted }"
  >
    <span v-if="!outgoing && !grouped" class="nearby-message-sender">{{ message.senderName }}</span>
    <div
      ref="bubble"
      class="nearby-bubble"
      :class="{ 'nearby-file': message.kind === 'file', 'nearby-media': media }"
      tabindex="0"
      title="右键查看更多操作"
      @contextmenu.prevent.stop="$emit('context', $event, message, thumbnail)"
      @keydown="keyMenu"
      @dblclick="openFile"
    >
      <button v-if="message.replyToId" type="button" class="nearby-quote" title="点击定位原消息" @click="$emit('jump', message.replyToId)">
        <span class="nearby-quote__head">
          <Reply :size="11" aria-hidden="true" />
          <strong>{{ message.replySender || "原消息" }}</strong>
        </span>
        <span class="nearby-quote__text">{{ message.replyPreview || "查看原消息" }}</span>
      </button>

      <template v-if="message.kind === 'text'">
        <a v-if="url" :href="url" @click.prevent="$emit('link', url)">{{ message.text }}</a>
        <template v-else>{{ message.text }}</template>
      </template>

      <template v-else>
        <button
          v-if="thumbnail"
          class="nearby-thumbnail"
          type="button"
          :style="dimensions"
          :aria-label="'预览 ' + (message.name || '附件')"
          :title="'点击预览 ' + (message.name || '附件')"
          @click="$emit('preview', thumbnail)"
        >
          <img :src="'data:image/png;base64,' + thumbnail.data" alt="" decoding="async" draggable="false" @error="thumbnail = null" />
          <span v-if="thumbnail.kind === 'video'" class="nearby-play" aria-hidden="true"><Play :size="20" /></span>
        </button>

        <div v-if="!media" class="nearby-file-info">
          <component
            :is="iconComp"
            :size="20"
            class="nb-file-glyph"
            :class="toneClass"
            aria-hidden="true"
          />
          <div class="nearby-file-copy">
            <strong :title="message.name || '附件'">{{ message.name || "附件" }}</strong>
            <span class="nearby-file-status">
              {{ formatBytes(message.size) }} ·
              <span :class="{ 'is-running': running }">
                <template v-if="running && progressing && rate > 0">{{ formatBytes(rate) }}/s · {{ percent }}%</template>
                <template v-else>{{ progressing ? `${fileLabel} ${percent}%` : fileLabel }}</template>
              </span>
            </span>
          </div>
          <VuiButton
            v-if="actionLabel"
            :type="actionPrimary ? 'primary' : undefined"
            :variant="actionPrimary ? undefined : 'soft'"
            :tone="actionPrimary ? undefined : 'neutral'"
            size="small"
            :disabled="actionDisabled"
            @click="$emit('action')"
          >
            {{ actionLabel }}
          </VuiButton>
        </div>

        <p v-if="transfer?.error" class="nearby-file-error" :title="transfer.error">{{ transfer.error }}</p>
        <VuiProgress
          v-if="running || paused"
          type="line"
          size="small"
          width="100%"
          :show-label="false"
          :value="percent"
          :progress-color="paused ? 'var(--app-muted)' : 'var(--app-accent)'"
          aria-label="附件传输进度"
        />
      </template>
    </div>
  </article>
</template>

<script lang="ts" src="./NearbyMessageRow.ts"></script>
