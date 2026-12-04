<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import type { AnimationItem } from "lottie-web";
import "./snap-loading.less";

// S4 加载中：官方 lottie/loading.json（96×96，25fps，0–25 帧），规格 §6.3 S4、§2 素材表 L236。
// 显示尺寸 32×32pt、中心在选区中心上方约 17pt：规格 §13 U14（commit f4e0a9d）。
// 选区压暗 rgba(19,19,23,0.31)，转圈下方白字「正在翻译中...」：§6.3 S4（f5d7dd1）。
// 红框画在选区外侧，这层蒙层只盖选区内；红框内侧 1px 的压暗由 SnapSelection 的 loading 态画。
const host = ref<HTMLDivElement | null>(null);
let anim: AnimationItem | null = null;
let disposed = false;

// 动态加载 lottie，单独分包，不撑大主包
onMounted(async () => {
  const { default: lottie } = await import("lottie-web/build/player/lottie_light");
  if (disposed || !host.value) return;
  anim = lottie.loadAnimation({
    container: host.value,
    renderer: "svg",
    loop: true,
    autoplay: true,
    path: "/snaptrans/lottie/loading.json",
  });
});

onBeforeUnmount(() => {
  disposed = true;
  anim?.destroy();
  anim = null;
});
</script>

<template>
  <div class="snap-loading">
    <div ref="host" class="snap-loading__spinner" />
    <div class="snap-loading__text">正在翻译中...</div>
  </div>
</template>
