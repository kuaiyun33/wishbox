<template>
  <div class="wishbox-shell" :class="{ 'wishbox-shell--folded': folded }">
    <div v-if="desktop" class="wishbox-windowbar" data-tauri-drag-region aria-hidden="true" />

    <aside id="wishbox-sidebar" class="wishbox-sidebar" aria-label="应用导航">
      <div class="wishbox-sidebar__header">
        <div class="wishbox-brand" :title="folded ? '随心百宝' : undefined">
          <span class="wishbox-brand__icon" aria-hidden="true"></span>
          <span class="wishbox-brand__name" :class="{ 'wishbox-sr-only': folded }">随心百宝</span>
        </div>
      </div>

      <VuiButton
        class="wishbox-sidebar__toggle"
        type="secondary"
        tone="neutral"
        size="small"
        shape="circle"
        aria-controls="wishbox-sidebar"
        :aria-expanded="!folded"
        :aria-label="folded ? '展开侧栏' : '收起侧栏'"
        :title="folded ? '展开侧栏' : '收起侧栏'"
        @click="toggleSidebar"
      >
        <template #icon-before>
          <ChevronRight v-if="folded" :size="14" aria-hidden="true" />
          <ChevronLeft v-else :size="14" aria-hidden="true" />
        </template>
      </VuiButton>

      <nav class="wishbox-nav" aria-label="工具">
        <RouterLink v-for="tool in tools" :key="tool.path" :to="tool.path" class="wishbox-nav__item" :aria-label="tool.title" :title="tool.title">
          <span
            v-if="typeof tool.icon === 'string'"
            class="wishbox-nav__glyph"
            :style="{ '--wishbox-nav-glyph': `url(${JSON.stringify(tool.icon)})` }"
            aria-hidden="true"
          />
          <component v-else :is="tool.icon" :size="17" aria-hidden="true" />
          <span v-if="!folded">{{ tool.title }}</span>
          <span
            v-if="tool.path === autoLoginPath && (autoLoginPendingCount > 0 || autoLoginRunning)"
            class="wishbox-nav__dot"
            :class="{ 'is-warning': autoLoginPendingCount > 0 }"
            :title="autoLoginPendingCount > 0 ? `${autoLoginPendingCount} 个账号等待邮箱验证码` : '自动登录运行中'"
          />
        </RouterLink>
      </nav>

      <div class="wishbox-sidebar__footer">
        <RouterLink to="/settings" class="wishbox-nav__item" aria-label="通用设置" title="通用设置">
          <Settings2 :size="17" aria-hidden="true" /><span v-if="!folded">设置</span>
        </RouterLink>
        <div class="wishbox-theme">
          <template v-if="!folded">
            <Moon v-if="theme.dark" :size="16" aria-hidden="true" />
            <Sun v-else :size="16" aria-hidden="true" />
            <span>深色模式</span>
          </template>
          <VuiSwitch :checked="theme.dark" aria-label="深色模式" title="深色模式" @change="theme.setDark" />
        </div>
      </div>
    </aside>

    <main class="wishbox-content"><RouterView /></main>
  </div>
</template>

<script lang="ts" src="./AppShell.ts"></script>
<style src="./app-shell.css"></style>
