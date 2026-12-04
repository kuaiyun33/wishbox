/** 屏幕录制权限读回 */
export interface ScreenPermission {
  /** CGPreflightScreenCaptureAccess 的结果 */
  granted: boolean;
}

/** 一块显示器（pt，全局坐标） */
export interface SnapDisplay {
  displayId: number;
  x: number;
  y: number;
  width: number;
  height: number;
  scaleFactor: number;
  isPrimary: boolean;
}

/** 一块屏的冻结帧 */
export interface FrozenFrame {
  display: SnapDisplay;
  widthPx: number;
  heightPx: number;
  /** PNG 的 Base64，不含 data URL 前缀 */
  pngBase64: string;
}

/** 选区（pt，相对所在显示器左上角） */
export interface SelectionRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** 冻结时屏上的一个窗口（pt，相对所在显示器左上角，坐标系和 SelectionRect 一致） */
export interface SnapWindow {
  windowId: number;
  ownerName: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

/** 从冻结帧裁出的选区图 */
export interface RegionImage {
  displayId: number;
  rect: SelectionRect;
  widthPx: number;
  heightPx: number;
  scaleFactor: number;
  /** PNG 的 Base64，不含 data URL 前缀 */
  pngBase64: string;
}

/** 编码后的图片 */
export interface EncodedImage {
  /** 例：image/png、image/jpeg */
  mime: string;
  /** 不含 data URL 前缀 */
  base64: string;
}

/** 翻译请求 */
export interface TranslateRequest {
  /** 选区截图 PNG 的 Base64，不含 data URL 前缀 */
  imagePngBase64: string;
  /** 源语言代码，自动检测为 "auto" */
  sourceLang: string;
  /** 目标语言代码，自动为 "auto" */
  targetLang: string;
}

/** 块的矩形（原图像素） */
export interface BlockRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** 一个文字块 */
export interface TranslateBlock {
  sourceText: string;
  translatedText: string;
  sourceRect: BlockRect;
  /** 译文排版区域，空时沿用 sourceRect */
  translatedRect: BlockRect | null;
  /** #RRGGBB */
  textColor: string | null;
  /** #RRGGBB */
  backgroundColor: string | null;
  /** 原图像素 */
  lineHeight: number | null;
  lineCount: number | null;
  /** left / center / right */
  textAlign: string | null;
  lang: string | null;
  skipTranslate: boolean;
}

/** 翻译结果 */
export interface TranslateResult {
  /** 实际识别出的源语言 */
  sourceLang: string;
  targetLang: string;
  imageWidth: number;
  imageHeight: number;
  /** 服务端渲染好的译图 */
  translatedImage: EncodedImage | null;
  blocks: TranslateBlock[];
}

/** 剪贴板写入后的读回 */
export interface ClipboardWriteResult {
  /** 是否读回等于写入内容 */
  applied: boolean;
  readBack: string | null;
}

/**
 * 剪贴板写图片后的读回（snaptrans_write_clipboard_image）
 *
 * 注：按 2ccce7a 契约（docs/specs/snap-copy-shot-clipboard-image.md），后端签名落地后核对
 */
export interface ClipboardImageWriteResult {
  /** 读回的 PNG 字节是否等于写入的字节 */
  applied: boolean;
  /** 读回的字节数；没读回时为 null */
  bytesWritten: number | null;
}

/** 保存图片的结果 */
export interface SaveImageResult {
  /** 是否在对话框里点了取消 */
  canceled: boolean;
  path: string | null;
  /** 写完后读回的文件字节数 */
  bytesWritten: number | null;
}

/** 全局快捷键读回 */
export interface HotkeyStatus {
  /** 例："Shift+Command+2"，已取消时为空 */
  accelerator: string | null;
  /** 只认 register() 返回 Ok */
  registered: boolean;
  error: string | null;
}

/** 钉住请求 */
export interface PinRequest {
  displayId: number;
  rect: SelectionRect;
  /** 钉图窗口里显示的图 */
  image: EncodedImage;
  /** 钉图「复制」写入剪贴板的文字 */
  copyText: string;
}

/** 钉图窗口的内容 */
export interface PinPayload {
  pinId: string;
  image: EncodedImage;
  copyText: string;
  /** 窗口宽 pt */
  width: number;
  /** 窗口高 pt */
  height: number;
}

/** 前端专用：提取文字格式（与官方偏好 getTextType 的 'contrast' 同名，其余三个名字是本规格起的） */
export type GetTextType = "origin" | "trans" | "originAndTrans" | "contrast";

/** 前端专用：原位区域当前显示 */
export type ResultView = "translated" | "original";
