<template>
  <section class="tool-page capture-page" aria-labelledby="capture-title">
    <h1 id="capture-title" class="wishbox-sr-only">截图翻译</h1>
    <VuiAlert v-if="error" type="danger" :message="error" flex :closable="false" />
    <VuiAlert
      v-if="desktop && needsPermission"
      type="warning"
      title="需要屏幕录制权限"
      role="alert"
      flex
      show-icon
      :closable="false"
    >
      <template #description>
        <div class="capture-permission__details">
          <span>在「屏幕与系统音频录制」中允许随心百宝。授权后若仍不可用，请重新打开应用。</span>
          <VuiButton tone="warning" variant="soft" size="small" @click="openSystemSettings">打开系统设置</VuiButton>
        </div>
      </template>
    </VuiAlert>

    <SettingsPanel v-if="desktop" :id="snaptransSettingsAnchor">
      <template #hotkeyActions>
        <VuiButton size="small" type="primary" :loading="starting" @click="beginCapture">
          开始截图
        </VuiButton>
        <VuiButton
          icon-before="v-refresh-cw"
          size="small"
          :loading="checking"
          title="重新读取权限和设置"
          @click="refresh"
        >
          刷新
        </VuiButton>
      </template>
    </SettingsPanel>
    <VuiAlert v-else type="info" message="截图翻译需在 macOS 桌面端使用。" flex :closable="false" />
  </section>
</template>

<script lang="ts" src="./SnaptransView.ts"></script>
<style src="./snaptrans-view.css"></style>
