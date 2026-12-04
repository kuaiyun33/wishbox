import type { SelectionRect } from "../../types/snaptrans";

/** 工具栏高 pt（规格 §6.3 S5，中段行量，§13.3 C9） */
export const toolbarHeight = 54;

/**
 * 工具栏宽 pt
 *
 * 注：【推算】去掉提取公式 / 总结 / 润色 / AI 翻译后为 641 + 20 − 41 = 620pt（规格 §6.3 S5「第一期去掉的按钮」、§13.3 C9，用户已定 Q6）
 */
export const toolbarWidth = 620;

/** 选区边框宽 pt */
export const borderWidth = 1;

/** 选区边框下沿到工具栏顶的间距 pt */
export const toolbarGap = 11.5;

/**
 * 工具栏右缘相对选区内侧右边界的内缩 pt
 *
 * 负值表示往外：右缘落在 1pt 红框中线，比选区内侧右边界多 0.5pt（§6.3 S5「工具栏」行、§13.1 U24（对照工具栏））
 */
export const toolbarInset = -0.5;

/** 小于这个宽或高的选区不翻译（Q12 的【提案】4pt，等 U19） */
export const minSelection = 4;

/**
 * 对照模式工具栏底边到选区内底边的距离 pt
 *
 * 实测 9.5pt（§6.3 S7、§13.1 U24（对照工具栏）：工具栏 px y 616–723，底边界 724 = 362pt；选区内底边 px 743 = 371.5pt）。
 * 只有一个选区尺寸的样本，「贴内底边 9.5pt」这条规则【未核实】（U50）
 */
export const contrastToolbarBottom = 9.5;

/** 对照模式译文块顶到红框下沿的距离 pt（§6.3 S7、§13.1 U24） */
export const contrastGap = 17.5;

/** 一块矩形（pt，相对显示器左上角） */
export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** 遮罩里工具栏和对照块的位置 */
export interface OverlayLayout {
  toolbar: Box;
  /** 对照模式下方译文块，放不下时为空 */
  contrast: Box | null;
  /** 工具栏是否在选区上方 */
  toolbarAbove: boolean;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), Math.max(min, max));
}

/**
 * 对照模式译文块的位置：与选区同大，顶距红框下沿 17.5pt（§6.3 S7）
 *
 * @param rect 选区
 * @returns 位置
 */
function contrastBox(rect: SelectionRect): Box {
  return { x: rect.x, y: rect.y + rect.height + borderWidth + contrastGap, width: rect.width, height: rect.height };
}

/**
 * 算工具栏和对照块的位置
 *
 * 注：普通模式工具栏放在选区下方，右缘对齐（规格 S5 实测）。放不下时改到上方、再放不下就压在选区内底部，
 * 这两条退路是【提案】（U39）。
 * 对照模式（§6.3 S7、§13.1 U24）：工具栏盖在选区红框内的下部；选区下方另起与选区同大的白底译文块。
 * 对照模式下工具栏水平位置和普通模式完全相同（§6.3 S7、§13.1 U24（对照工具栏））
 *
 * @param rect 选区
 * @param screenWidth 显示器宽 pt
 * @param screenHeight 显示器高 pt
 * @param comparison 是否对照模式
 * @returns 位置
 */
export function computeLayout(rect: SelectionRect, screenWidth: number, screenHeight: number, comparison: boolean): OverlayLayout {
  const x = clamp(rect.x + rect.width - toolbarInset - toolbarWidth, 0, screenWidth - toolbarWidth);
  if (comparison && !contrastTooLarge(rect, screenHeight)) {
    const inside = clamp(rect.y + rect.height - contrastToolbarBottom - toolbarHeight, 0, screenHeight - toolbarHeight);
    return {
      toolbar: { x, y: inside, width: toolbarWidth, height: toolbarHeight },
      contrast: contrastBox(rect),
      toolbarAbove: false,
    };
  }
  const below = rect.y + rect.height + borderWidth + toolbarGap;
  if (below + toolbarHeight <= screenHeight) {
    return { toolbar: { x, y: below, width: toolbarWidth, height: toolbarHeight }, contrast: null, toolbarAbove: false };
  }
  const above = rect.y - borderWidth - toolbarGap - toolbarHeight;
  if (above >= 0) {
    return { toolbar: { x, y: above, width: toolbarWidth, height: toolbarHeight }, contrast: null, toolbarAbove: true };
  }
  const inside = clamp(rect.y + rect.height - toolbarHeight - toolbarGap, 0, screenHeight - toolbarHeight);
  return { toolbar: { x, y: inside, width: toolbarWidth, height: toolbarHeight }, contrast: null, toolbarAbove: false };
}

/**
 * 对照块放不下（触发「图片区域过大」）
 *
 * 注：官方阈值【未核实】（§6.3 S7），这里按「选区下方放不下同大的译文块」判断，属【提案】
 *
 * @param rect 选区
 * @param screenHeight 显示器高 pt
 * @returns 是否放不下
 */
export function contrastTooLarge(rect: SelectionRect, screenHeight: number): boolean {
  const box = contrastBox(rect);
  return box.y + box.height > screenHeight;
}
