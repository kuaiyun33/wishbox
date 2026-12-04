<script setup lang="ts">
import { computed } from "vue";
import { VuiButton as Button, VuiTooltip as Tooltip } from "vueui";

import type { AccountProfileView } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";
import { profileNeedsReauthorization } from "./profile-format";

const props = defineProps<{ profile: AccountProfileView; controller: AccountsController }>();
const resetBlockedReason = computed(() => {
  const safety = props.profile.usageResetSafety;
  return safety ? safety.blockedReason : "无法确认当前剩余额度，请先探测额度";
});
</script>

<template>
  <div class="accounts-actions" @click.stop>
    <Button
      v-if="!profile.apiConfig && (profile.usage.availableResetCount ?? 0) > 0"
      size="small"
      icon-before="v-rotate-ccw"
      :disabled="controller.busy || resetBlockedReason || false"
      @click="controller.resetUsage(profile)"
    >重置卡</Button>
    <Tooltip v-if="profileNeedsReauthorization(profile)" content="重新授权">
      <Button size="small" icon="v-key-round" aria-label="重新授权" :disabled="controller.busy" @click="controller.reauthorize(profile)" />
    </Tooltip>
    <Tooltip content="编辑账号">
      <Button size="small" icon="v-edit-pencil-outline" aria-label="编辑账号" :disabled="controller.busy" @click="controller.editProfile = profile" />
    </Tooltip>
    <Tooltip content="探测额度">
      <Button size="small" icon="v-refresh-cw" aria-label="探测额度" :disabled="controller.busy" @click="controller.probe(profile)" />
    </Tooltip>
    <Tooltip :content="profile.apiConfig && profile.apiConfig.wireApi !== 'responses' ? '固定到协议转换服务' : '切换到此账号'">
      <Button size="small" variant="soft" tone="neutral"
        :icon="profile.apiConfig && profile.apiConfig.wireApi !== 'responses' ? 'v-network' : 'v-zap'"
        :aria-label="profile.apiConfig && profile.apiConfig.wireApi !== 'responses' ? '固定到协议转换服务' : '切换到此账号'"
        :disabled="controller.busy" @click="controller.switchProfile(profile)" />
    </Tooltip>
    <Tooltip v-if="controller.store?.settings.routing.appliedToCodex" content="固定到协议转换服务">
      <Button size="small" icon="v-network" aria-label="固定到协议转换服务" :disabled="controller.busy" @click="controller.fixToRouting(profile)" />
    </Tooltip>
    <Tooltip content="删除账号">
      <Button size="small" variant="soft" tone="neutral" icon="v-trash" aria-label="删除账号" :disabled="controller.busy" @click="controller.remove(profile)" />
    </Tooltip>
  </div>
</template>
