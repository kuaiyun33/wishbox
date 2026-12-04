<template>
  <section class="tool-page" aria-labelledby="twofa-title">
    <h1 id="twofa-title" class="wishbox-sr-only">2FA 验证</h1>
    <SettingsGroup title="双重验证密钥">
      <form class="twofa-entry" autocomplete="off" @submit.prevent="generate">
        <label :for="secretInputId" class="wishbox-sr-only">双重验证密钥</label>
        <div class="twofa-entry__field">
          <VuiInput
            :id="secretInputId"
            v-model:value="input"
            type="password"
            width="100%"
            auto-complete="off"
            placeholder="输入或粘贴 Base32 密钥"
            :max-length="maxTotpInputLength"
            :error="Boolean(error)"
            :aria-invalid="Boolean(error)"
            :aria-describedby="error ? errorId : undefined"
            autocapitalize="none"
            :spellcheck="false"
            clearable
            visibility-toggle
          />
        </div>
        <VuiButton type="primary" html-type="submit" :disabled="!input.trim()">获取验证码</VuiButton>
      </form>
    </SettingsGroup>

    <VuiAlert v-if="error" :id="errorId" role="alert" type="danger" :message="error" flex :closable="false" />

    <SettingsGroup v-if="code" title="当前验证码">
      <template #actions>
        <VuiButton type="secondary" size="small" :loading="copying" @click="copy">
          <template #icon-before><Copy :size="14" aria-hidden="true" /></template>
          复制验证码
        </VuiButton>
        <VuiButton type="secondary" size="small" :loading="qrLoading" @click="showQr">
          <template #icon-before><QrCode :size="14" aria-hidden="true" /></template>
          生成二维码
        </VuiButton>
      </template>
      <div class="twofa-result">
        <output class="twofa-result__code" aria-live="polite" aria-atomic="true" aria-label="当前验证码">{{ formattedCode }}</output>
        <div role="timer" :aria-label="`验证码剩余 ${remaining} 秒`">
          <VuiProgress type="circle" :width="48" :value="remainingPercent" :progress-color="countdownColor" show-label aria-hidden="true">
            <template #label-render>{{ remaining }} 秒</template>
          </VuiProgress>
        </div>
      </div>
    </SettingsGroup>

    <VuiModalDialog :open="qrOpen" aria-label="身份验证器导入二维码" width="320px" auto-focus @update:open="setQrOpen">
      <VuiModalHeader title="添加到身份验证器" />
      <VuiModalBody>
        <div class="twofa-qr">
          <img v-if="qrSource" :src="qrSource" width="256" height="256" alt="用于导入当前密钥的二维码" draggable="false" />
          <p>二维码包含密钥，请勿分享。</p>
        </div>
      </VuiModalBody>
    </VuiModalDialog>
  </section>
</template>

<script lang="ts" src="./TwofaView.ts"></script>
<style src="./twofa-view.css"></style>
