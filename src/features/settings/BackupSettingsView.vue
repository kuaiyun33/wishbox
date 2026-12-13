<template>
  <div class="general-settings-panel">
    <VuiAlert v-if="loadError" type="danger" :message="loadError" :closable="false" flex />
    <VuiSkeleton v-if="loading && !snapshot" width="100%" height="144px" active />
    <template v-if="snapshot">
      <SettingsGroup>
        <SettingsRow label="自动备份">
          <VuiSwitch
            :checked="snapshot.enabled"
            :disabled="busy"
            aria-label="自动备份"
            @change="save({ key: 'enabled', value: $event === true })"
          />
        </SettingsRow>
        <SettingsRow label="每日备份时间">
          <VuiTimePicker
            :value="snapshot.time"
            :disabled="busy"
            :allow-clear="false"
            :show-now="false"
            format="HH:mm"
            aria-label="每日备份时间"
            @change="saveTime"
          />
        </SettingsRow>
        <SettingsRow label="备份位置">
          <VuiButton v-if="!snapshot.usesDefaultDirectory" :disabled="busy" @click="save({ key: 'directory', value: null })">
            恢复默认
          </VuiButton>
          <VuiButton type="secondary" :disabled="busy" @click="chooseDirectory">选择文件夹</VuiButton>
          <template #extra>
            <p class="backup-settings__detail backup-settings__path">{{ snapshot.directory }}</p>
          </template>
        </SettingsRow>
        <SettingsRow label="最近备份">
          <VuiButton type="primary" :loading="snapshot.running || pending === 'backup'" :disabled="busy" @click="backupNow">
            立即备份
          </VuiButton>
          <template #extra>
            <p class="backup-settings__detail" role="status">
              {{ snapshot.running ? '正在生成备份…' : lastBackupTime || '尚无备份记录' }}
            </p>
            <p v-if="snapshot.lastSuccess" class="backup-settings__detail backup-settings__path">
              {{ snapshot.lastSuccess.path }}
            </p>
          </template>
        </SettingsRow>
      </SettingsGroup>
      <VuiAlert
        v-if="snapshot.lastError && !snapshot.running"
        type="warning"
        :message="snapshot.lastError"
        :closable="false"
        flex
      />
      <p class="backup-settings__detail">备份应用内的个人数据、账号和设置，跳过日志、缓存、接收的文件和工具生成的文件。</p>
      <p class="backup-settings__detail">自动备份在随心百宝运行时执行。当天错过设定时间，打开应用后会补做。</p>
    </template>
  </div>
</template>

<script lang="ts" src="./BackupSettingsView.ts"></script>
<style src="./backup-settings-view.css"></style>
