<template>
  <section class="tool-page" aria-label="系统设置">
    <VuiTabs
      :active-name="activeTab"
      :options="tabOptions"
      @update:active-name="handleTabChange"
    >
      <template #content="{ value }">
        <div v-if="value === 'general'" class="general-settings-panel">
          <VuiAlert v-if="!desktop" message="系统设置只能在 macOS 桌面应用中修改。" :closable="false" flex />
          <VuiAlert v-if="error" type="danger" :message="error" :closable="false" flex />
          <VuiAlert v-for="warning in snapshot?.warnings ?? []" :key="warning" type="warning" :message="warning" :closable="false" flex />
          <VuiSkeleton v-if="loading && !snapshot" width="100%" height="125px" active />
          <template v-if="snapshot">
            <SettingsGroup>
              <SettingsRow label="开机启动">
                <VuiSwitch :checked="snapshot.loginItem.enabled" :loading="pending === 'login'" :disabled="pending !== null" aria-label="开机启动" @change="save('login', $event)" />
              </SettingsRow>
              <SettingsRow v-for="item in options" :key="item.key" :label="item.label">
                <VuiSwitch :checked="snapshot.general[item.key]" :loading="pending === item.key"
                  :disabled="item.dependsOnDock && snapshot.general.hideDock ? '已始终隐藏 Dock' : pending !== null"
                  :aria-label="item.label" @change="save(item.key, $event)" />
              </SettingsRow>
            </SettingsGroup>
            <div v-if="snapshot.loginItem.status === 'requiresApproval'" class="general-settings-note">
              <VuiAlert type="warning" message="请在系统设置中允许开机启动。" :closable="false" flex />
              <VuiButton type="secondary" :loading="pending === 'open'" @click="save('open')">管理登录项</VuiButton>
            </div>
            <VuiAlert v-if="snapshot.loginItem.error" type="danger" :message="snapshot.loginItem.error" :closable="false" flex />
          </template>
        </div>

        <div v-else-if="value === 'pricing'" class="general-settings-panel">
          <VuiAlert v-if="!desktop" message="模型定价同步与存储需要在桌面应用中运行。" :closable="false" flex />
          <ModelPricingManager v-else show-reprice-codex />
        </div>

        <template v-else-if="value === 'backup'">
          <BackupSettingsView v-if="desktop" />
          <div v-else class="general-settings-panel">
            <VuiAlert message="数据备份需要在 macOS 桌面应用中运行。" :closable="false" flex />
          </div>
        </template>
      </template>
    </VuiTabs>
  </section>
</template>

<script lang="ts" src="./GeneralSettingsView.ts"></script>
<style src="./general-settings-view.css"></style>
