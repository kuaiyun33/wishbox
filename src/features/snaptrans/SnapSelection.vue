<script setup lang="ts">
import { computed, ref } from "vue";
import type { SelectionRect, SnapWindow } from "../../types/snaptrans";
import { minSelection } from "./layout";
import "./snap-selection.less";

/** 选区阶段：S1 未选 / S2 拖拽中 / S3 松手后 */
export type SelectionPhase = "idle" | "dragging" | "selected";

type Handle = "nw" | "n" | "ne" | "e" | "se" | "s" | "sw" | "w";
type Grab = Handle | "move";

const props = defineProps<{
  frameSrc: string;
  screenWidth: number;
  screenHeight: number;
  rect: SelectionRect | null;
  phase: SelectionPhase;
  /** 是否允许调整已有选区 */
  adjustable: boolean;
  /** 冻结时屏上的窗口，从前到后（Q5 窗口高亮） */
  windows: SnapWindow[];
  /** S4 加载中：红框内侧 1px 跟着选区一起压暗（§6.3 S4） */
  loading?: boolean;
  /** 选区以外的遮罩透明度。 */
  overlayAlpha: number;
}>();

const emit = defineEmits<{
  "update:rect": [rect: SelectionRect | null];
  "update:phase": [phase: SelectionPhase];
  /** 新框选或调整结束，选区有效 */
  commit: [rect: SelectionRect];
  /** 右键 */
  cancel: [];
}>();

const handles: Handle[] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];

/** 正在进行的拖动 */
const grab = ref<{ kind: Grab | "new"; startX: number; startY: number; origin: SelectionRect } | null>(null);

/** 鼠标下的窗口（S1 不变暗的区域） */
const hovered = ref<SelectionRect | null>(null);

const hoveredStyle = computed(() => {
  const rect = hovered.value;
  if (!rect) {
    return {};
  }
  return { left: `${rect.x}px`, top: `${rect.y}px`, width: `${rect.width}px`, height: `${rect.height}px` };
});

/**
 * 找鼠标下最前面的窗口，裁到本屏范围内
 *
 * @param x 鼠标 x（pt）
 * @param y 鼠标 y（pt）
 * @returns 窗口区域，没有时为空
 */
function windowAt(x: number, y: number): SelectionRect | null {
  const found = props.windows.find((item) => x >= item.x && x < item.x + item.width && y >= item.y && y < item.y + item.height);
  if (!found) {
    return null;
  }
  const left = clamp(found.x, 0, props.screenWidth);
  const top = clamp(found.y, 0, props.screenHeight);
  const right = clamp(found.x + found.width, 0, props.screenWidth);
  const bottom = clamp(found.y + found.height, 0, props.screenHeight);
  if (right - left < minSelection || bottom - top < minSelection) {
    return null;
  }
  return { x: left, y: top, width: right - left, height: bottom - top };
}

const boxStyle = computed(() => {
  const rect = props.rect;
  if (!rect) {
    return {};
  }
  return {
    left: `${rect.x}px`,
    top: `${rect.y}px`,
    width: `${rect.width}px`,
    height: `${rect.height}px`,
  };
});

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function point(event: PointerEvent): { x: number; y: number } {
  return {
    x: clamp(event.clientX, 0, props.screenWidth),
    y: clamp(event.clientY, 0, props.screenHeight),
  };
}

function fromCorners(ax: number, ay: number, bx: number, by: number): SelectionRect {
  return {
    x: Math.min(ax, bx),
    y: Math.min(ay, by),
    width: Math.abs(bx - ax),
    height: Math.abs(by - ay),
  };
}

function onRootDown(event: PointerEvent): void {
  if (event.button !== 0 || props.phase !== "idle") {
    return;
  }
  const start = point(event);
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  grab.value = { kind: "new", startX: start.x, startY: start.y, origin: { x: start.x, y: start.y, width: 0, height: 0 } };
  emit("update:rect", { x: start.x, y: start.y, width: 0, height: 0 });
  emit("update:phase", "dragging");
}

function onGrabDown(event: PointerEvent, kind: Grab): void {
  if (event.button !== 0 || !props.adjustable || !props.rect || props.phase !== "selected") {
    return;
  }
  event.stopPropagation();
  const start = point(event);
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  grab.value = { kind, startX: start.x, startY: start.y, origin: { ...props.rect } };
}

function adjusted(kind: Grab, origin: SelectionRect, dx: number, dy: number): SelectionRect {
  if (kind === "move") {
    return {
      x: clamp(origin.x + dx, 0, props.screenWidth - origin.width),
      y: clamp(origin.y + dy, 0, props.screenHeight - origin.height),
      width: origin.width,
      height: origin.height,
    };
  }
  let left = origin.x;
  let top = origin.y;
  let right = origin.x + origin.width;
  let bottom = origin.y + origin.height;
  if (kind.includes("w")) left = clamp(left + dx, 0, props.screenWidth);
  if (kind.includes("e")) right = clamp(right + dx, 0, props.screenWidth);
  if (kind.includes("n")) top = clamp(top + dy, 0, props.screenHeight);
  if (kind.includes("s")) bottom = clamp(bottom + dy, 0, props.screenHeight);
  return fromCorners(left, top, right, bottom);
}

function onMove(event: PointerEvent): void {
  const current = grab.value;
  if (!current) {
    if (props.phase === "idle") {
      const now = point(event);
      hovered.value = windowAt(now.x, now.y);
    }
    return;
  }
  const now = point(event);
  if (current.kind === "new") {
    emit("update:rect", fromCorners(current.startX, current.startY, now.x, now.y));
    return;
  }
  emit("update:rect", adjusted(current.kind, current.origin, now.x - current.startX, now.y - current.startY));
}

function onUp(): void {
  const current = grab.value;
  grab.value = null;
  if (!current) {
    return;
  }
  const rect = props.rect;
  if (!rect || rect.width < minSelection || rect.height < minSelection) {
    // 注：单击不拖时选中鼠标下的窗口——S1【推断】（规格 §8.3「单击可能是选中自动识别的窗口」），样式和行为待 U16
    const picked = current.kind === "new" ? windowAt(current.startX, current.startY) : null;
    if (picked) {
      hovered.value = null;
      emit("update:rect", picked);
      emit("update:phase", "selected");
      emit("commit", picked);
      return;
    }
    if (current.kind === "new") {
      emit("update:rect", null);
      emit("update:phase", "idle");
    } else {
      emit("update:rect", current.origin);
    }
    return;
  }
  if (current.kind === "new") {
    hovered.value = null;
    emit("update:phase", "selected");
    emit("commit", rect);
    return;
  }
  const origin = current.origin;
  if (rect.x !== origin.x || rect.y !== origin.y || rect.width !== origin.width || rect.height !== origin.height) {
    emit("commit", rect);
  }
}

function onContext(event: MouseEvent): void {
  event.preventDefault();
  emit("cancel");
}
</script>

<template>
  <div
    class="snap-selection"
    :style="{ '--snap-mask-alpha': overlayAlpha }"
    :class="{ 'snap-selection--idle': phase === 'idle' }"
    @pointerdown="onRootDown"
    @pointermove="onMove"
    @pointerup="onUp"
    @pointercancel="onUp"
    @contextmenu="onContext"
  >
    <img class="snap-selection__frame" :src="frameSrc" alt="" draggable="false" />
    <div v-if="!rect && hovered" class="snap-selection__window" :style="hoveredStyle"></div>
    <div v-else-if="!rect" class="snap-selection__mask"></div>
    <div
      v-else
      class="snap-selection__box"
      :class="{ 'snap-selection__box--movable': adjustable && phase === 'selected', 'snap-selection__box--loading': loading }"
      :style="boxStyle"
      @pointerdown="onGrabDown($event, 'move')"
    >
      <slot />
      <template v-if="phase === 'selected'">
        <span
          v-for="handle in handles"
          :key="handle"
          class="snap-selection__handle"
          :class="`snap-selection__handle--${handle}`"
          @pointerdown="onGrabDown($event, handle)"
        ></span>
      </template>
    </div>
  </div>
</template>
