<template>
  <VuiModalDialog
    :open="open"
    :aria-label="current?.title"
    :aria-describedby="descriptionId"
    :overlay-style="overlayStyle"
    aria-modal="true"
    width="420px"
    @update:open="onOpenChange"
  >
    <template v-if="current">
      <VuiModalHeader :title="current.title" />
      <VuiModalBody>
        <p :id="descriptionId" class="app-dialog-message">{{ current.content }}</p>
        <div v-if="current.acknowledgment" class="app-dialog-acknowledgment">
          <VuiCheckbox v-model:checked="acknowledged" value="acknowledged" :label="current.acknowledgment" />
        </div>
      </VuiModalBody>
      <VuiModalFooter :btns="buttons" />
    </template>
  </VuiModalDialog>
</template>

<script lang="ts" src="./AppDialog.ts"></script>
<style src="./app-dialog.css"></style>
