<template>
  <section class="tool-page" aria-labelledby="browser-title">
    <h1 id="browser-title" class="wishbox-sr-only">默认浏览器</h1>
    <VuiAlert v-if="!desktop" type="info" message="默认浏览器管理需在 macOS 桌面端使用。" flex :closable="false" />
    <template v-else>
      <VuiAlert v-if="error" type="danger" :message="error" flex :closable="false" />
      <VuiAlert v-if="warning" type="warning" title="默认浏览器未全部切换" :description="warning" show-icon flex :closable="false" />
      <SettingsGroup title="当前默认">
        <template #actions>
          <VuiButton variant="text" tone="neutral" size="small" icon="v-refresh-cw" :loading="loading"
            :disabled="switching !== null" title="重新读取" aria-label="重新读取默认浏览器" @click="reload" />
        </template>
        <template #default>
          <div v-if="bindings" class="browser-current">
            <img v-if="current?.iconPngBase64" :src="iconOf(current)" class="browser-current__icon" alt="" draggable="false" />
            <Globe2 v-else class="browser-current__icon" aria-hidden="true" />
            <div class="browser-current__status">
              <div class="browser-current__name">{{ currentName }}</div>
              <div class="browser-current__bindings">
                <VuiTag v-for="item in associations" :key="item.name" size="small"
                  :color="item.color" :icon="item.icon" :title="`${item.name}：${item.value}`">
                  {{ bindings.agreedBundleId ? item.name : `${item.name}：${item.value}` }}
                </VuiTag>
              </div>
            </div>
          </div>
          <div v-else-if="loading" class="browser-placeholder" role="status" aria-label="正在读取默认浏览器">
            <VuiSkeleton width="36px" height="36px" active />
            <VuiSkeleton width="140px" height="16px" active />
          </div>
        </template>
      </SettingsGroup>
      <VuiAlert v-if="pendingName" type="info" :message="`正在等待系统确认：${pendingName}`" flex :closable="false" />
      <SettingsGroup v-if="bindings" title="已安装浏览器">
        <VuiEmpty v-if="browsers.length === 0" :image="false" description="未找到可作为默认项的浏览器" />
        <div v-for="browser in browsers" v-else :key="browser.bundleId" class="settings-row browser-item">
          <div class="settings-row__main">
            <VuiButton class="browser-item__open" variant="text" tone="neutral" :loading="opening === browser.bundleId"
              :disabled="opening !== null && opening !== browser.bundleId" :title="`打开 ${browser.name}`" @click="launch(browser)">
              <template #icon-before>
                <img v-if="browser.iconPngBase64" :src="iconOf(browser)" class="browser-item__icon" alt="" loading="lazy" draggable="false" />
                <Globe2 v-else class="browser-item__icon" aria-hidden="true" />
              </template>
              <span class="browser-item__name">{{ browser.name }}</span>
              <span class="browser-item__id">{{ browser.bundleId }}</span>
            </VuiButton>
            <VuiStatus v-if="browser.bundleId === bindings.agreedBundleId" type="success" size="small" icon text="当前默认" />
            <VuiButton v-else type="normal" size="small" :loading="switching === browser.bundleId"
              :disabled="loading || (switching !== null && switching !== browser.bundleId)"
              :aria-label="`将 ${browser.name} 设为默认`" @click="select(browser)">设为默认</VuiButton>
          </div>
        </div>
      </SettingsGroup>
    </template>
  </section>
</template>

<script lang="ts" src="./BrowserView.ts"></script>
<style src="./browser-view.css"></style>
