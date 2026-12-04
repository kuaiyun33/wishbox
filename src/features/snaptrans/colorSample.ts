/**
 * 文字块取色：从原图像素估计背景色和文字色，并保证文字可读（纯函数，不依赖 DOM）
 *
 * 用于 renderBlocks 兜底渲染：后端没给 textColor / backgroundColor 时，按原图实际颜色画译文，
 * 避免黑底上写黑字。
 *
 * 注：像素数组是 RGBA 排列（同 ImageData.data），坐标单位是像素，原点在左上角；alpha 不参与取色
 */

/** 一个颜色，各分量 0–255 */
export interface Rgb {
  r: number;
  g: number;
  b: number;
}

/** 像素矩形，单位像素，可以是小数，可以越界 */
export interface PixelRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** 文字色和背景的最低对比率（WCAG 2.x 大字号 / 非文本对比的门槛） */
export const MIN_CONTRAST = 3;

/** 对比不够时用的亮色 */
export const LIGHT_TEXT: Rgb = { r: 255, g: 255, b: 255 };

/** 对比不够时用的暗色（近黑） */
export const DARK_TEXT: Rgb = { r: 17, g: 17, b: 17 };

/** 量化位数：每个分量保留高 4 位（16 级），合并压缩噪声和轻微渐变 */
const QUANT_SHIFT = 4;

/** 和背景的距离小于这个值的像素当作背景或噪声，不参与文字色估计（RGB 欧氏距离，最大约 441） */
const MIN_TEXT_DISTANCE = 40;

/** 文字候选：距离不低于「稳健最大距离」的这个比例，用来甩掉抗锯齿过渡像素 */
const TEXT_DISTANCE_RATIO = 0.7;

/** 稳健最大距离取候选距离的这个分位数，防止个别噪点把门槛抬高 */
const ROBUST_MAX_PERCENTILE = 0.9;

/** 裁剪后的整数像素范围，左闭右开 */
interface PixelBounds {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

/**
 * 把矩形裁剪到图片范围内
 *
 * @param width 图片宽
 * @param height 图片高
 * @param rect 矩形
 * @returns 裁剪后的整数范围；为空或参数非法时为 null
 */
export function clipRect(width: number, height: number, rect: PixelRect): PixelBounds | null {
  const values = [width, height, rect.x, rect.y, rect.width, rect.height];
  if (values.some((value) => !Number.isFinite(value)) || width <= 0 || height <= 0) {
    return null;
  }
  const x0 = Math.max(0, Math.floor(rect.x));
  const y0 = Math.max(0, Math.floor(rect.y));
  const x1 = Math.min(Math.floor(width), Math.ceil(rect.x + rect.width));
  const y1 = Math.min(Math.floor(height), Math.ceil(rect.y + rect.height));
  return x1 > x0 && y1 > y0 ? { x0, y0, x1, y1 } : null;
}

function pixel(data: ArrayLike<number>, width: number, x: number, y: number): Rgb {
  const index = (y * width + x) * 4;
  return { r: data[index] ?? 0, g: data[index + 1] ?? 0, b: data[index + 2] ?? 0 };
}

function quantKey(color: Rgb): number {
  return ((color.r >> QUANT_SHIFT) << 8) | ((color.g >> QUANT_SHIFT) << 4) | (color.b >> QUANT_SHIFT);
}

function distance(a: Rgb, b: Rgb): number {
  const dr = a.r - b.r;
  const dg = a.g - b.g;
  const db = a.b - b.b;
  return Math.sqrt(dr * dr + dg * dg + db * db);
}

/**
 * 量化后取众数那一格，返回格内真实像素的均值（比格子中心更准）
 *
 * @param colors 像素
 * @returns 众数格均值；没有像素时为 null
 */
function modeMean(colors: Rgb[]): Rgb | null {
  const bins = new Map<number, { count: number; r: number; g: number; b: number }>();
  let best: { count: number; r: number; g: number; b: number } | null = null;
  for (const color of colors) {
    const key = quantKey(color);
    const bin = bins.get(key) ?? { count: 0, r: 0, g: 0, b: 0 };
    bin.count += 1;
    bin.r += color.r;
    bin.g += color.g;
    bin.b += color.b;
    bins.set(key, bin);
    if (!best || bin.count > best.count) {
      best = bin;
    }
  }
  if (!best) {
    return null;
  }
  return {
    r: Math.round(best.r / best.count),
    g: Math.round(best.g / best.count),
    b: Math.round(best.b / best.count),
  };
}

/**
 * 读一个像素，坐标越界时夹到边上
 *
 * @param data RGBA 像素
 * @param width 图片宽
 * @param height 图片高
 * @param x 横坐标
 * @param y 纵坐标
 * @returns 颜色；图片为空时为白色
 */
export function pixelAt(data: ArrayLike<number>, width: number, height: number, x: number, y: number): Rgb {
  if (width <= 0 || height <= 0 || !Number.isFinite(x) || !Number.isFinite(y)) {
    return { ...LIGHT_TEXT };
  }
  const px = Math.min(Math.max(0, Math.round(x)), Math.floor(width) - 1);
  const py = Math.min(Math.max(0, Math.round(y)), Math.floor(height) - 1);
  return pixel(data, Math.floor(width), px, py);
}

/**
 * 背景色：取框内边缘一圈像素，量化后取众数
 *
 * 注：OCR 框贴着文字，框中间文字像素多，边缘一圈基本是背景；不取框外，避免碰到相邻行或别的内容。
 * 圈宽 = 短边的 15%，限制在 1–3 像素
 *
 * @param data RGBA 像素
 * @param width 图片宽
 * @param height 图片高
 * @param rect 文字框
 * @returns 背景色；框裁剪后为空时为 null
 */
export function sampleBackground(data: ArrayLike<number>, width: number, height: number, rect: PixelRect): Rgb | null {
  const bounds = clipRect(width, height, rect);
  if (!bounds) {
    return null;
  }
  const w = Math.floor(width);
  const { x0, y0, x1, y1 } = bounds;
  const ring = Math.min(3, Math.max(1, Math.round(Math.min(x1 - x0, y1 - y0) * 0.15)));
  const colors: Rgb[] = [];
  for (let y = y0; y < y1; y += 1) {
    for (let x = x0; x < x1; x += 1) {
      if (x < x0 + ring || x >= x1 - ring || y < y0 + ring || y >= y1 - ring) {
        colors.push(pixel(data, w, x, y));
      }
    }
  }
  return modeMean(colors);
}

/**
 * 文字色：框内离背景最远的那一簇像素的均值
 *
 * 步骤：① 和背景距离 < 40 的像素丢掉（背景、噪声）；② 剩下的取距离的 90 分位当「稳健最大距离」，
 * 只留距离 ≥ 它 70% 的像素（甩掉抗锯齿过渡色，个别噪点也抬不高门槛）；③ 这些像素量化后取众数格均值
 *
 * @param data RGBA 像素
 * @param width 图片宽
 * @param height 图片高
 * @param rect 文字框
 * @param background 背景色
 * @returns 文字色；框为空或找不到文字像素时为 null
 */
export function sampleText(data: ArrayLike<number>, width: number, height: number, rect: PixelRect, background: Rgb): Rgb | null {
  const bounds = clipRect(width, height, rect);
  if (!bounds) {
    return null;
  }
  const w = Math.floor(width);
  const candidates: { color: Rgb; dist: number }[] = [];
  for (let y = bounds.y0; y < bounds.y1; y += 1) {
    for (let x = bounds.x0; x < bounds.x1; x += 1) {
      const color = pixel(data, w, x, y);
      const dist = distance(color, background);
      if (dist >= MIN_TEXT_DISTANCE) {
        candidates.push({ color, dist });
      }
    }
  }
  if (candidates.length === 0) {
    return null;
  }
  const sorted = candidates.map((item) => item.dist).sort((a, b) => a - b);
  const robustMax = sorted[Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * ROBUST_MAX_PERCENTILE))] ?? 0;
  const threshold = Math.max(MIN_TEXT_DISTANCE, robustMax * TEXT_DISTANCE_RATIO);
  return modeMean(candidates.filter((item) => item.dist >= threshold).map((item) => item.color));
}

function channelLuminance(value: number): number {
  const c = Math.min(255, Math.max(0, value)) / 255;
  return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}

/**
 * WCAG 2.x 相对亮度
 *
 * 注：sRGB 线性化门槛用 0.04045（IEC 61966-2-1）；WCAG 2.x 原文写 0.03928，两者在 8 位色上结果相同
 *
 * @param color 颜色
 * @returns 0（黑）到 1（白）
 */
export function relativeLuminance(color: Rgb): number {
  return 0.2126 * channelLuminance(color.r) + 0.7152 * channelLuminance(color.g) + 0.0722 * channelLuminance(color.b);
}

/**
 * WCAG 2.x 对比率 (L1 + 0.05) / (L2 + 0.05)，L1 为较亮的一方
 *
 * @param a 颜色
 * @param b 颜色
 * @returns 1–21
 */
export function contrastRatio(a: Rgb, b: Rgb): number {
  const la = relativeLuminance(a);
  const lb = relativeLuminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

/**
 * 按背景亮度选白色或近黑色：取和背景对比率更高的一个
 *
 * @param background 背景色
 * @returns 文字色
 */
export function readableTextOn(background: Rgb): Rgb {
  return contrastRatio(LIGHT_TEXT, background) >= contrastRatio(DARK_TEXT, background) ? { ...LIGHT_TEXT } : { ...DARK_TEXT };
}

/**
 * 对比率不到 MIN_CONTRAST 时改用白色或近黑色
 *
 * @param text 文字色
 * @param background 背景色
 * @returns 可读的文字色
 */
export function ensureContrast(text: Rgb, background: Rgb): Rgb {
  return contrastRatio(text, background) >= MIN_CONTRAST ? text : readableTextOn(background);
}

/**
 * 解析 #RRGGBB（也接受 #RGB）
 *
 * @param value 颜色字符串
 * @returns 颜色；格式不对时为 null
 */
export function parseHexColor(value: string | null | undefined): Rgb | null {
  const match = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec((value ?? "").trim());
  if (!match) {
    return null;
  }
  const hex = match[1].length === 3 ? Array.from(match[1], (char) => char + char).join("") : match[1];
  return {
    r: parseInt(hex.slice(0, 2), 16),
    g: parseInt(hex.slice(2, 4), 16),
    b: parseInt(hex.slice(4, 6), 16),
  };
}

/**
 * 转成 #rrggbb
 *
 * @param color 颜色
 * @returns 例：#1a2b3c
 */
export function toHex(color: Rgb): string {
  const part = (value: number) => Math.min(255, Math.max(0, Math.round(value))).toString(16).padStart(2, "0");
  return `#${part(color.r)}${part(color.g)}${part(color.b)}`;
}

/** 一个文字块的取色结果 */
export interface BlockColors {
  background: Rgb;
  /** 已保证和 background 对比率 ≥ MIN_CONTRAST */
  text: Rgb;
}

/**
 * 一次取背景和文字色，文字色保证可读
 *
 * @param data RGBA 像素
 * @param width 图片宽
 * @param height 图片高
 * @param rect 文字框
 * @returns 取色结果；框裁剪后为空时为 null（调用方自己兜底）
 */
export function sampleBlockColors(data: ArrayLike<number>, width: number, height: number, rect: PixelRect): BlockColors | null {
  const background = sampleBackground(data, width, height, rect);
  if (!background) {
    return null;
  }
  const text = sampleText(data, width, height, rect, background);
  return { background, text: text ? ensureContrast(text, background) : readableTextOn(background) };
}
