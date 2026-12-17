<template>
  <span ref="target" class="nb-file-thumb" aria-hidden="true">
    <template v-if="thumbnail">
      <img
        :src="`data:image/png;base64,${thumbnail.data}`"
        alt=""
        decoding="async"
        draggable="false"
        @error="thumbnail = null"
      />
      <Play v-if="thumbnail.kind === 'video'" :size="14" class="nb-file-thumb__play" />
    </template>
    <component
      :is="fileTypeIcon(file.name)"
      v-else
      :size="20"
      class="nb-file-glyph"
      :class="fileToneClass(file.name)"
    />
  </span>
</template>

<script setup lang="ts">
import { Play } from "@lucide/vue";
import { useTemplateRef } from "vue";
import type { NearbyMessage } from "../../types/nearby";
import { fileToneClass, fileTypeIcon } from "./format";
import { useNearbyPreview } from "./useNearbyPreview";

const props = defineProps<{
  file: Pick<NearbyMessage, "id" | "name">;
  available: boolean;
}>();

/** 列表中的固定尺寸预览区域 */
const target = useTemplateRef<HTMLElement>("target");
/** 本机附件预览，未就绪时显示文件类型图标 */
const { thumbnail } = useNearbyPreview(target, { file: () => props.available ? props.file : null });
</script>
