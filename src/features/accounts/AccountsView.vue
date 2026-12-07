<script setup lang="ts">
import { VuiButton as Button, VuiEmpty as Empty, VuiInput as Input, VuiSelect as Select, VuiTooltip as Tooltip } from "vueui";
import { Alert, Dropdown, Doption, Pagination, Skeleton, SkeletonLine } from "../shared/account-controls";
import { Search } from "@lucide/vue";
import { reactive } from "vue";
import { statusOptions, useAccounts } from "./useAccounts";
import AccountApiServiceCard from "./AccountApiServiceCard.vue";
import AccountCard from "./AccountCard.vue";
import AccountAddDrawer from "./AccountAddDrawer.vue";
import AccountApiDetailDrawer from "./AccountApiDetailDrawer.vue";
import AccountDetailDrawer from "./AccountDetailDrawer.vue";
import AccountEditDrawer from "./AccountEditDrawer.vue";
import AccountConfig from "./AccountConfig.vue";
import AccountSettings from "./AccountSettings.vue";
import AccountTransfer from "./AccountTransfer.vue";
import "../shared/account-layout.css";
import "./accounts.less";

const controller = reactive(useAccounts());
</script>

<template>
  <section class="accounts-view">
    <div class="account-view-actions">
      <Tooltip content="Codex 配置"><Button variant="soft" tone="neutral" icon="v-file-code" aria-label="Codex 配置" @click="controller.configVisible = true" /></Tooltip>
      <Tooltip content="账号设置"><Button variant="soft" tone="neutral" icon="v-settings-2" aria-label="账号设置" @click="controller.settingsVisible = true" /></Tooltip>
      <Button icon-before="v-refresh-cw" :loading="controller.busy" @click="controller.refresh">刷新</Button>
      <Button type="primary" icon-before="v-plus" :disabled="controller.busy" @click="controller.reauthProfile = null; controller.addVisible = true">添加账号</Button>
    </div>
    <div class="accounts-toolbar">
        <Select v-model:value="controller.expiry" aria-label="有效期筛选" :options="[{value: 'all', label: '全部有效期'}, {value: 'valid', label: '未过期'}, {value: 'expired', label: '已过期'}]" />
        <Select v-model:value="controller.status" aria-label="登录状态筛选" :options="statusOptions" />
        <Input v-model:value="controller.search" placeholder="搜索账号" clearable aria-label="搜索账号、额度或状态"><template #prefix><Search :size="14" /></template></Input>
        <Dropdown @select="value => value === 'probe' ? controller.probeAll() : value === 'select' ? controller.autoSelect() : value === 'transfer' ? controller.transferVisible = true : controller.eventsVisible = true">
          <Button icon="v-ellipsis" aria-label="更多账号操作" />
          <template #content>
            <Doption value="probe" label="探测全部额度" icon="v-refresh-cw" />
            <Doption value="select" label="自动选择可用账号" icon="v-sparkles" />
            <Doption value="transfer" label="导入与导出" icon="v-arrow-left-right" />
            <Doption value="events" label="操作记录" icon="v-clipboard-list" />
          </template>
        </Dropdown>
    </div>
    <Alert v-if="controller.error" type="error" closable>{{ controller.error }}</Alert>
    <Skeleton v-if="!controller.loaded && !controller.error" animation><SkeletonLine :rows="8" /></Skeleton>
    <template v-else>
      <div class="accounts-grid">
        <AccountApiServiceCard :controller="controller" />
        <AccountCard v-for="profile in controller.paged" :key="profile.id" :profile="profile" :controller="controller" />
      </div>
      <Empty v-if="!controller.filtered.length" :description="controller.store?.profiles.length ? '没有匹配的账号' : '添加一个账号开始使用'" class="accounts-empty" />
    </template>
    <footer v-if="controller.loaded" class="accounts-footer account-list-footer">
      <span class="account-list-footer__summary">
        {{ controller.search || controller.expiry !== 'all' || controller.status !== 'all' ? `匹配 ${controller.filtered.length} / ` : '' }}共
        {{ controller.store?.profiles.length || 0 }} 个账号
      </span>
      <div v-if="controller.filtered.length > controller.pageSize" class="account-list-footer__end">
        <div class="account-list-footer__pagination">
          <Pagination v-model:current="controller.page" :total="controller.filtered.length" :page-size="controller.pageSize" />
        </div>
      </div>
    </footer>
    <AccountConfig :controller="controller" />
    <AccountAddDrawer v-if="controller.addVisible" v-model:visible="controller.addVisible" :controller="controller" />
    <AccountEditDrawer v-if="controller.editProfile" :profile="controller.editProfile" :controller="controller" />
    <AccountDetailDrawer v-if="controller.detailProfile" :profile="controller.detailProfile" :controller="controller" @close="controller.detailProfile = null" />
    <AccountApiDetailDrawer v-if="controller.apiDetailProfile" :profile="controller.apiDetailProfile" @close="controller.apiDetailProfile = null" @changed="controller.reload()" />
    <AccountSettings v-if="controller.settingsVisible" v-model:visible="controller.settingsVisible" :controller="controller" />
    <AccountTransfer v-if="controller.transferVisible" v-model:visible="controller.transferVisible" :controller="controller" />
    <AccountTransfer v-if="controller.eventsVisible" v-model:visible="controller.eventsVisible" :controller="controller" events-only />
  </section>
</template>
