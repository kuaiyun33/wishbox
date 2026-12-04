import type { EncodedImage, TranslateBlock, TranslateResult } from "../../types/snaptrans";
import { ensureContrast, parseHexColor, pixelAt, readableTextOn, sampleBackground, sampleText, toHex, type PixelRect } from "./colorSample";

/**
 * Base64 拼成可显示的 data URL
 *
 * @param mime 例：image/png
 * @param base64 不含 data URL 前缀
 * @returns data URL
 */
export function toDataUrl(mime: string, base64: string): string {
  return `data:${mime};base64,${base64}`;
}

/**
 * 编码图片拼成 data URL
 *
 * @param image 编码后的图片
 * @returns data URL
 */
export function encodedToDataUrl(image: EncodedImage): string {
  return toDataUrl(image.mime, image.base64);
}

/**
 * 加载图片并等它解码完
 *
 * @param src 图片地址
 * @returns 解码完的图片
 */
export async function loadImage(src: string): Promise<HTMLImageElement> {
  const image = new Image();
  image.src = src;
  await image.decode();
  return image;
}

function canvasOf(width: number, height: number): { canvas: HTMLCanvasElement; context: CanvasRenderingContext2D } {
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(width));
  canvas.height = Math.max(1, Math.round(height));
  const context = canvas.getContext("2d");
  if (!context) {
    throw new Error("无法创建画布");
  }
  return { canvas, context };
}

function canvasToPng(canvas: HTMLCanvasElement): EncodedImage {
  const url = canvas.toDataURL("image/png");
  const comma = url.indexOf(",");
  return { mime: "image/png", base64: comma >= 0 ? url.slice(comma + 1) : "" };
}

function wrapLines(context: CanvasRenderingContext2D, text: string, maxWidth: number): string[] {
  const lines: string[] = [];
  for (const paragraph of text.split("\n")) {
    let line = "";
    for (const char of Array.from(paragraph)) {
      const next = line + char;
      if (line && context.measureText(next).width > maxWidth) {
        lines.push(line);
        line = char;
      } else {
        line = next;
      }
    }
    lines.push(line);
  }
  return lines;
}

function drawBlockText(context: CanvasRenderingContext2D, block: TranslateBlock, scaleX: number, scaleY: number, color: string): void {
  const rect = block.translatedRect ?? block.sourceRect;
  const x = rect.x * scaleX;
  const y = rect.y * scaleY;
  const width = rect.width * scaleX;
  const height = rect.height * scaleY;
  const preferred = block.lineHeight ? block.lineHeight * scaleY * 0.8 : height;
  let size = Math.max(8, preferred);
  let lines: string[] = [];
  // 注：字号自适应是规格 §7.2 的【提案】，放不下就逐步缩小
  while (size >= 8) {
    context.font = `${size}px -apple-system, "PingFang SC", sans-serif`;
    lines = wrapLines(context, block.translatedText, width);
    if (lines.length * size * 1.2 <= height || size === 8) {
      break;
    }
    size = Math.max(8, size - 1);
  }
  const align = block.textAlign === "center" || block.textAlign === "right" ? block.textAlign : "left";
  context.fillStyle = color;
  context.textAlign = align;
  context.textBaseline = "top";
  const anchorX = align === "center" ? x + width / 2 : align === "right" ? x + width : x;
  const lineHeight = size * 1.2;
  lines.forEach((line, index) => {
    context.fillText(line, anchorX, y + index * lineHeight);
  });
}

/** 一个文字块画的时候用的颜色 */
interface BlockPaint {
  /** 盖住原文用的背景色 */
  fill: string;
  /** 译文颜色 */
  text: string;
}

/**
 * 决定一个文字块的背景色和文字色
 *
 * 注：后端给了 backgroundColor / textColor 就分别优先用后端的；没给的从原图像素取（colorSample.ts）。
 * 取色用的是盖色之前的原图像素；框裁剪后为空时，背景退回块左上角外一像素的颜色（原来的兜底），
 * 文字按背景亮度取白色或近黑色
 *
 * @param pixels 原图 RGBA 像素
 * @param width 原图宽（像素）
 * @param height 原图高（像素）
 * @param block 文字块
 * @param rect 文字块在原图上的像素框
 * @returns 背景色和文字色
 */
function paintOf(pixels: ArrayLike<number>, width: number, height: number, block: TranslateBlock, rect: PixelRect): BlockPaint {
  const background =
    parseHexColor(block.backgroundColor) ?? sampleBackground(pixels, width, height, rect) ?? pixelAt(pixels, width, height, rect.x - 1, rect.y - 1);
  const fill = block.backgroundColor ?? toHex(background);
  if (block.textColor) {
    return { fill, text: block.textColor };
  }
  const sampled = sampleText(pixels, width, height, rect, background);
  return { fill, text: toHex(sampled ? ensureContrast(sampled, background) : readableTextOn(background)) };
}

/**
 * 没有服务端译图时，按文字块在原图上画译文
 *
 * 注：规格 §7.2 的兜底，官方没有这条路径。背景色、文字色没给时从原图取色（paintOf）
 *
 * @param originalSrc 选区原图
 * @param result 翻译结果
 * @returns 画好的 PNG
 */
export async function renderBlocks(originalSrc: string, result: TranslateResult): Promise<EncodedImage> {
  const original = await loadImage(originalSrc);
  const { canvas, context } = canvasOf(original.naturalWidth, original.naturalHeight);
  context.drawImage(original, 0, 0);
  const scaleX = result.imageWidth > 0 ? canvas.width / result.imageWidth : 1;
  const scaleY = result.imageHeight > 0 ? canvas.height / result.imageHeight : 1;
  const drawable = result.blocks.filter((block) => !block.skipTranslate);
  // 注：先一次读出原图像素再盖色，块之间互不影响
  const pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
  const paints = drawable.map((block) => {
    const rect = block.sourceRect;
    const pixelRect = { x: rect.x * scaleX, y: rect.y * scaleY, width: rect.width * scaleX, height: rect.height * scaleY };
    return paintOf(pixels, canvas.width, canvas.height, block, pixelRect);
  });
  drawable.forEach((block, index) => {
    const rect = block.sourceRect;
    context.fillStyle = paints[index]?.fill ?? "#ffffff";
    context.fillRect(rect.x * scaleX, rect.y * scaleY, rect.width * scaleX, rect.height * scaleY);
  });
  drawable.forEach((block, index) => {
    drawBlockText(context, block, scaleX, scaleY, paints[index]?.text ?? "#000000");
  });
  return canvasToPng(canvas);
}

/**
 * 转成 PNG：已经是 image/png 就原样返回，其他格式（如 image/jpeg）经画布重编码成 PNG
 *
 * 注：EncodedImage.base64 约定不含 data URL 前缀（types/snaptrans.ts EncodedImage）；
 * mime 由后端给出，类型注释写明可能是 image/png 或 image/jpeg，所以剪贴板写图前统一过一遍
 *
 * @param image 编码后的图片
 * @returns PNG，base64 不含 data URL 前缀
 */
export async function toPngImage(image: EncodedImage): Promise<EncodedImage> {
  if (image.mime.trim().toLowerCase() === "image/png") {
    return image;
  }
  const loaded = await loadImage(encodedToDataUrl(image));
  const { canvas, context } = canvasOf(loaded.naturalWidth, loaded.naturalHeight);
  context.drawImage(loaded, 0, 0);
  return canvasToPng(canvas);
}
