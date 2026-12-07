<script setup lang="ts">
/**
 * 全局模型定价管理抽屉：供 Codex 服务、Codex 账号详情与 Antigravity 会话用量一键唤起。
 */
import { VuiButton as Button } from "vueui";
import { Drawer } from "../shared/account-controls";
import ModelPricingManager from "./ModelPricingManager.vue";

const visible = defineModel<boolean>("visible", { required: true });

withDefaults(
  defineProps<{
    showRepriceCodex?: boolean;
  }>(),
  {
    showRepriceCodex: false,
  },
);
</script>

<template>
  <Drawer
    v-model:visible="visible"
    title="模型单价表（USD / 1M Tokens）"
    :width="'min(740px, 96vw)'"
    :mask-closable="true"
    unmount-on-close
  >
    <ModelPricingManager compact :show-reprice-codex="showRepriceCodex" />
    <template #footer>
      <Button @click="visible = false">关闭</Button>
    </template>
  </Drawer>
</template>
