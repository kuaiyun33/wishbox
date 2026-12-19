<template>
  <section class="tool-page pojia-page" aria-labelledby="doubao-pojia-title" :aria-busy="busy">
    <header class="pojia-summary">
      <div class="pojia-summary__top">
        <div class="pojia-summary__title">
          <span class="pojia-summary__logo" aria-hidden="true" />
          <h1 id="doubao-pojia-title">豆包破甲</h1>
          <VuiSkeleton v-if="initializing" width="58px" height="16px" active />
          <VuiStatus
            v-else
            size="small"
            :icon="false"
            colored-text
            :type="installState.type"
            :text="installState.text"
            :title="status?.injectedPromptName || undefined"
          />
          <span v-if="otherFile" class="pojia-summary__file" :title="otherFile">{{ otherFile }}</span>
        </div>

        <div class="pojia-actions">
          <VuiButton
            variant="text" tone="neutral" icon="v-refresh-cw" title="刷新状态" aria-label="刷新状态"
            :loading="pending === 'refresh'" :disabled="busy" @click="refreshAll"
          />
          <VuiButton
            v-if="status?.installed || hasBackupContent"
            type="normal" :loading="pending === 'restore'" :disabled="busy" @click="restore"
          >
            {{ restoreLabel }}
          </VuiButton>
          <VuiButton
            type="primary" icon-before="v-cloud-upload" :loading="pending === 'install'"
            :disabled="busy || !status || !promptText.trim()" @click="install"
          >
            {{ status?.installed ? "重新安装" : "一键安装" }}
          </VuiButton>
        </div>
      </div>

      <VuiSkeleton v-if="initializing" width="75%" height="20px" active />
      <div v-else-if="status" class="pojia-facts">
        <div class="pojia-fact">
          <Cloud :size="15" aria-hidden="true" />
          <span>云端记忆</span>
          <strong :title="status.cloud.error || undefined">{{ cloudLabel }}</strong>
          <VuiButton
            variant="text" size="small" :disabled="busy" :loading="pending === 'read'"
            :aria-label="canPreview ? '预览云端记忆' : '读取云端记忆'"
            @click="canPreview ? previewOpen = true : readMemory()"
          >
            {{ canPreview ? "预览" : "读取" }}
          </VuiButton>
        </div>
        <div class="pojia-fact">
          <Archive :size="14" aria-hidden="true" />
          <span>本地备份</span>
          <strong>{{ status.backupExists ? `${status.backupChars} 字` : "无" }}</strong>
        </div>
        <div v-if="writtenLabel" class="pojia-fact">
          <Clock3 :size="14" aria-hidden="true" />
          <span>上次写入</span>
          <time :datetime="status.writtenAt || undefined">{{ writtenLabel }}</time>
        </div>
      </div>
      <VuiAlert v-if="loadError" type="danger" :message="loadError" show-icon flex :closable="false" />
    </header>

    <section class="pojia-editor" aria-label="记忆文件">
      <header class="pojia-editor__bar">
        <div class="pojia-editor__file">
          <FileText :size="16" aria-hidden="true" />
          <VuiSkeleton v-if="initializing" width="150px" height="16px" active />
          <template v-else>
            <h2 :title="promptName">{{ promptName || "记忆文件" }}</h2>
            <span class="pojia-editor__count">{{ promptChars }} 字</span>
            <span v-if="dirty" class="pojia-editor__dirty" role="status">未保存</span>
          </template>
        </div>
        <div class="pojia-actions">
          <VuiButton
            variant="text" tone="neutral" size="small" icon-before="v-folder-open"
            :loading="pending === 'import'" :disabled="busy || !promptReady" @click="importPrompt"
          >
            导入文件
          </VuiButton>
          <VuiButton
            variant="text" tone="neutral" size="small" icon-before="v-rotate-ccw"
            :loading="pending === 'reset'" :disabled="busy || !promptReady" @click="resetPrompt"
          >
            恢复默认
          </VuiButton>
          <VuiButton
            type="secondary" size="small" icon-before="v-save" title="保存到本地 (⌘S)"
            :loading="pending === 'save'" :disabled="busy || !dirty || !promptText.trim()" @click="savePrompt"
          >
            保存
          </VuiButton>
        </div>
      </header>
      <div v-if="initializing" class="pojia-editor__loading" role="status" aria-label="正在加载记忆文件">
        <VuiSkeletonParagraph :rows="6" active />
      </div>
      <VuiTextarea
        v-else-if="promptReady"
        v-model:value="promptText"
        class="pojia-editor__input"
        aria-label="记忆文件正文"
        placeholder="输入提示词或导入文件"
        :read-only="busy"
        :spellcheck="false"
        resize="none"
        autocorrect="off"
        autocapitalize="off"
        @keydown.meta.s.prevent="savePrompt"
      />
      <div v-else class="pojia-editor__retry">
        <VuiButton icon-before="v-refresh-cw" :disabled="busy" @click="refreshAll">重新加载</VuiButton>
      </div>
    </section>

    <VuiModalDialog v-model:open="previewOpen" width="560px" aria-label="云端记忆预览" auto-focus>
      <VuiModalHeader title="云端记忆预览" />
      <VuiModalBody>
        <div class="pojia-preview__bar">
          <span>{{ cloudLabel }}<template v-if="status?.cloud.chars"> · 仅显示前 6 行</template></span>
          <VuiButton
            size="small" variant="text" icon-before="v-refresh-cw" :loading="pending === 'read'"
            :disabled="busy" @click="readMemory"
          >
            重新读取
          </VuiButton>
        </div>
        <pre class="pojia-preview__text">{{ status?.cloud.head || "暂无云端记忆" }}</pre>
      </VuiModalBody>
    </VuiModalDialog>
  </section>
</template>

<script lang="ts" src="./DoubaoPojiaView.ts"></script>
<style src="./doubao-pojia.less"></style>
