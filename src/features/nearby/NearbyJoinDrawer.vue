<script setup lang="ts">
import {
  Camera,
  CheckCircle2,
  ClipboardPaste,
  ImagePlus,
  Laptop,
  Monitor,
  Radio,
  RefreshCw,
} from "@lucide/vue";
import { computed, ref, watchEffect } from "vue";
import {
  VuiAlert,
  VuiButton,
  VuiDrawer,
  VuiDrawerBody,
  VuiDrawerFooter,
  VuiDrawerHeader,
  VuiInput,
  VuiTag,
  VuiTextarea,
} from "vueui";
import type { NearbyComputer } from "../../types/nearby";

const props = defineProps<{
  open: boolean;
  deviceName: string;
  invitation: string;
  joinBusy: boolean;
  waiting: boolean;
  joinError: string;
  cameraActive: boolean;
  computers: NearbyComputer[];
  scanning: boolean;
  scanError: string;
  pairedServerId?: string;
}>();

const emit = defineEmits<{
  "update:deviceName": [value: string];
  "update:invitation": [value: string];
  close: [];
  submit: [];
  scanComputers: [];
  reconnectComputer: [];
  startCamera: [];
  stopCamera: [];
  pickQr: [event: Event];
  pasteInvitation: [];
  videoReady: [el: HTMLVideoElement | null];
}>();

const qrInput = ref<HTMLInputElement | null>(null);
const videoEl = ref<HTMLVideoElement | null>(null);

watchEffect(() => {
  emit("videoReady", videoEl.value);
});

const hasValidPrefix = computed(() => props.invitation.trim().startsWith("JC1|"));
const formLocked = computed(() => props.joinBusy || props.waiting);
</script>

<template>
  <VuiDrawer
    class="nb-below-titlebar"
    :open="open"
    placement="right"
    width="min(436px, 92vw)"
    footer-align="right"
    aria-label="加入共享群组"
    :mask-closable="!joinBusy"
    @close="emit('close')"
    @update:open="(val) => { if (!val) emit('close'); }"
  >
    <VuiDrawerHeader title="加入共享群组" @close="emit('close')" />
    <VuiDrawerBody>
      <form class="nb-join" @submit.prevent="emit('submit')">
        <p class="nb-join__lead">
          确保 Mac 与电脑处于同一局域网，在电脑端打开「扫码添加」后，通过扫码、导入截图或粘贴邀请串即可配对。
        </p>

        <div class="nb-field">
          <div class="nb-field__head">
            <label for="nearby-device-name">本机显示名称</label>
            <span>群内可见</span>
          </div>
          <VuiInput
            id="nearby-device-name"
            :value="deviceName"
            width="100%"
            :max-length="64"
            :disabled="formLocked"
            auto-complete="off"
            placeholder="例如：Wishbox Mac"
            @update:value="emit('update:deviceName', $event)"
          >
            <template #prefix><Laptop :size="14" aria-hidden="true" /></template>
          </VuiInput>
        </div>

        <div class="nb-field">
          <div class="nb-field__head">
            <label for="nearby-invitation">入群邀请串</label>
            <div class="nb-field__tools">
              <button
                type="button"
                class="nb-inline-action"
                :disabled="cameraActive || formLocked"
                @click="emit('startCamera')"
              >
                <Camera :size="13" aria-hidden="true" />
                <span>扫码</span>
              </button>
              <button
                type="button"
                class="nb-inline-action"
                :disabled="formLocked"
                @click="qrInput?.click()"
              >
                <ImagePlus :size="13" aria-hidden="true" />
                <span>导入图片</span>
              </button>
              <button
                type="button"
                class="nb-inline-action"
                :disabled="formLocked"
                @click="emit('pasteInvitation')"
              >
                <ClipboardPaste :size="13" aria-hidden="true" />
                <span>粘贴</span>
              </button>
            </div>
          </div>

          <input ref="qrInput" type="file" accept="image/*" hidden @change="emit('pickQr', $event)" />

          <div v-if="cameraActive" class="nb-scanner">
            <video ref="videoEl" muted playsinline aria-label="二维码扫描画面" />
            <div class="nb-scanner__bar">
              <span>将电脑端二维码对准取景框…</span>
              <VuiButton size="small" variant="text" tone="neutral" @click="emit('stopCamera')">关闭</VuiButton>
            </div>
          </div>

          <VuiTextarea
            id="nearby-invitation"
            class="nb-join-textarea"
            :value="invitation"
            rows="4"
            resize="none"
            clearable
            placeholder="粘贴以 JC1| 开头的入群邀请串…"
            :spellcheck="false"
            :disabled="formLocked"
            @update:value="emit('update:invitation', $event)"
          />

          <span v-if="hasValidPrefix" class="nb-field__valid">
            <CheckCircle2 :size="13" aria-hidden="true" />
            已识别邀请串前缀，点击右下角即可发起连接
          </span>
        </div>

        <div v-if="waiting" class="nb-join-waiting" role="status">
          <span class="nb-join-waiting__pulse" aria-hidden="true" />
          <div class="nb-copy-col">
            <strong>等待电脑端允许加入…</strong>
            <p>请在电脑端弹窗中点击同意，通过后将自动同步消息。</p>
          </div>
        </div>

        <VuiAlert v-if="joinError" type="danger" show-icon :message="joinError" :closable="false" flex />

        <section class="nb-join-discovery" aria-label="附近电脑">
          <header class="nb-drawer-section__head">
            <span class="nb-drawer-section__title">
              <Radio :size="14" class="nb-radar-icon" :class="{ 'is-scanning': scanning }" aria-hidden="true" />
              <strong>附近电脑</strong>
              <em v-if="computers.length">{{ computers.length }}</em>
            </span>
            <button type="button" class="nb-inline-action" :disabled="scanning" @click="emit('scanComputers')">
              <RefreshCw :size="12" :class="{ 'nb-spin': scanning }" aria-hidden="true" />
              <span>{{ scanning ? "扫描中…" : "重新扫描" }}</span>
            </button>
          </header>

          <p v-if="scanning && !computers.length" class="nb-join-hint" role="status">
            正在搜索同一局域网内开启近传服务的电脑…
          </p>
          <p v-else-if="scanError" class="nb-join-hint is-danger" role="status">
            扫描失败：{{ scanError }}
          </p>
          <p v-else-if="!computers.length" class="nb-join-hint">
            暂未发现附近电脑，可直接通过电脑端邀请串或二维码加入。
          </p>

          <div v-if="computers.length" class="nb-host-list">
            <div
              v-for="computer in computers"
              :key="`${computer.id}:${computer.host}:${computer.port}`"
              class="nb-host-row"
            >
              <Monitor :size="16" class="nb-host-row__glyph" aria-hidden="true" />
              <div class="nb-copy-col">
                <strong :title="computer.name">{{ computer.name }}</strong>
                <small class="nb-mono">{{ computer.host }}:{{ computer.port }}</small>
              </div>
              <VuiButton
                v-if="pairedServerId === computer.id"
                size="small"
                variant="soft"
                tone="brand"
                :disabled="formLocked"
                @click="emit('reconnectComputer')"
              >
                快捷重连
              </VuiButton>
              <VuiTag v-else size="small" color="neutral">需邀请串</VuiTag>
            </div>
          </div>
        </section>
      </form>
    </VuiDrawerBody>

    <VuiDrawerFooter class="nb-drawer-footer">
      <VuiButton variant="text" tone="neutral" :disabled="joinBusy" @click="emit('close')">
        取消
      </VuiButton>
      <VuiButton
        type="primary"
        :loading="joinBusy || waiting"
        :disabled="!invitation.trim() || formLocked"
        @click="emit('submit')"
      >
        {{ waiting ? "等待批准…" : joinBusy ? "连接中…" : "加入群组" }}
      </VuiButton>
    </VuiDrawerFooter>
  </VuiDrawer>
</template>
