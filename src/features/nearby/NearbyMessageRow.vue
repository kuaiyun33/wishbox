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
        <span v-if="!links.standalone" class="nearby-message-text">
          <template v-for="(part, index) in links.parts" :key="index">
            <a v-if="part.url" :href="part.url.href" :title="part.url.href" @click.prevent="$emit('link', part.url.href)">{{ part.text }}</a>
            <template v-else>{{ part.text }}</template>
          </template>
        </span>
        <a
          v-if="card"
          class="nearby-link-card"
          :href="card.href"
          :title="card.href"
          @click.prevent="$emit('link', card.href)"
        >
          <span class="nearby-link-copy">
            <strong>{{ card.title }}</strong>
            <span v-if="card.description" class="nearby-link-description">{{ card.description }}</span>
            <span class="nearby-link-source">
              <Link2 :size="13" aria-hidden="true" />
              <span>{{ card.source }}</span>
              <ArrowUpRight :size="12" aria-hidden="true" />
            </span>
          </span>
          <img v-if="card.image" :key="card.href" :src="card.image" alt="" decoding="async" draggable="false" @error="hideCover" />
        </a>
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
