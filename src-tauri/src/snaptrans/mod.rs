//! 截图翻译（snaptrans）后端
//!
//! 注：对外结构与命令契约见 docs/specs/snaptrans.md §7.3、§7.5；
//! 截屏、窗口层级、剪贴板等平台代码只支持 macOS（14.0+），其他平台返回错误

mod capture;
mod clipboard;
mod export;
mod hotkey;
mod overlay;
mod permission;
mod pin;
mod provider;
mod state;
mod thread;
mod translate;
pub mod translator;
mod vision;
mod windows;

use serde::{Deserialize, Serialize};

pub use capture::{crop, frozen_frame};
pub use clipboard::{write_clipboard, write_clipboard_image};
pub use export::save_image;
pub use hotkey::{hotkey_status, plugin as hotkey_plugin, set_hotkey};
pub(crate) use overlay::{OVERLAY_PREFIX, overlay_destroyed, start_from_hotkey, start_interactive};
pub use overlay::{close_overlays, overlay_ready, show_main, start};
pub use permission::{open_screen_settings, permission, request_permission};
pub use pin::{close_pin, pin, pin_payload};
pub use state::SnapState;
pub use translate::translate;
pub(crate) use translate::{toggle_result_from_ui, translate_clipboard_from_ui};
pub use vision::VisionTranslator;
pub use windows::windows;

/// 屏幕录制权限读回
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenPermission {
    /// CGPreflightScreenCaptureAccess 的结果
    pub granted: bool,
}

/// 一块显示器
///
/// 注：坐标、尺寸单位为 pt，全局坐标
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapDisplay {
    /// CGDirectDisplayID
    pub display_id: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// NSScreen.backingScaleFactor
    pub scale_factor: f64,
    pub is_primary: bool,
}

/// 一块屏的冻结帧
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenFrame {
    pub display: SnapDisplay,
    pub width_px: u32,
    pub height_px: u32,
    /// PNG 的 Base64，不含 data URL 前缀
    pub png_base64: String,
}

/// 选区
///
/// 注：单位 pt，相对所在显示器左上角
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 从冻结帧裁出的选区图
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionImage {
    pub display_id: u32,
    pub rect: SelectionRect,
    pub width_px: u32,
    pub height_px: u32,
    pub scale_factor: f64,
    /// PNG 的 Base64，不含 data URL 前缀
    pub png_base64: String,
}

/// 编码后的图片
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncodedImage {
    /// 例：image/png、image/jpeg
    pub mime: String,
    /// 不含 data URL 前缀
    pub base64: String,
}

/// 翻译请求
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateRequest {
    /// 选区截图 PNG 的 Base64，不含 data URL 前缀
    pub image_png_base64: String,
    /// 源语言代码，自动检测为 "auto"
    pub source_lang: String,
    /// 目标语言代码，自动为 "auto"
    pub target_lang: String,
    /// OCR 精确模式（更准稍慢），由翻译实现自行解释（settings 规格 §6.9 P1）
    ///
    /// 注：后端组请求时从设置 ocrAccurate 填，前端传的值被覆盖
    #[serde(default)]
    pub ocr_accurate: bool,
    /// 多行合并成一句再翻译（P1；从设置 mergeLines 填）
    #[serde(default)]
    pub merge_lines: bool,
    /// 保留原文换行；merge_lines 为 true 时后端强制 false（P1、§2.3；从设置 keepLineBreaks 填）
    #[serde(default)]
    pub keep_line_breaks: bool,
}

/// 文本翻译请求（settings 规格 §6.9 P2，翻译剪贴板用）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextTranslateRequest {
    pub text: String,
    pub source_lang: String,
    pub target_lang: String,
    #[serde(default)]
    pub merge_lines: bool,
    #[serde(default)]
    pub keep_line_breaks: bool,
}

/// 文本翻译结果（P2）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextTranslateResult {
    pub source_lang: String,
    pub target_lang: String,
    pub source_text: String,
    pub translated_text: String,
}

/// 块的矩形
///
/// 注：单位为原图像素，原点在图片左上角
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 一个文字块
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateBlock {
    pub source_text: String,
    pub translated_text: String,
    pub source_rect: BlockRect,
    /// 译文排版区域，空时沿用 source_rect
    pub translated_rect: Option<BlockRect>,
    /// #RRGGBB
    pub text_color: Option<String>,
    /// #RRGGBB
    pub background_color: Option<String>,
    /// 原图像素
    pub line_height: Option<f64>,
    pub line_count: Option<u32>,
    /// left / center / right
    pub text_align: Option<String>,
    pub lang: Option<String>,
    pub skip_translate: bool,
}

/// 翻译结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateResult {
    /// 实际识别出的源语言
    pub source_lang: String,
    pub target_lang: String,
    pub image_width: u32,
    pub image_height: u32,
    /// 服务端渲染好的译图
    pub translated_image: Option<EncodedImage>,
    pub blocks: Vec<TranslateBlock>,
}

/// 剪贴板写入后的读回
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardWriteResult {
    /// 是否读回等于写入内容
    pub applied: bool,
    pub read_back: Option<String>,
}

/// 写图片到剪贴板的结果（docs/specs/snap-copy-shot-clipboard-image.md §2）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardImageWriteResult {
    /// setData 返回 true 且读回字节等于写入
    pub applied: bool,
    /// 写入的字节数，只在 applied 时有值
    pub bytes_written: Option<u64>,
}

/// 保存图片的结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveImageResult {
    /// 是否在对话框里点了取消
    pub canceled: bool,
    pub path: Option<String>,
    /// 写完后读回的文件字节数
    pub bytes_written: Option<u64>,
}

/// 全局快捷键读回
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatus {
    /// 例："Shift+Command+2"，已取消时为空
    pub accelerator: Option<String>,
    /// 只认 register() 返回 Ok
    pub registered: bool,
    pub error: Option<String>,
}

/// 钉住请求
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinRequest {
    pub display_id: u32,
    pub rect: SelectionRect,
    /// 钉图窗口里显示的图
    pub image: EncodedImage,
    /// 钉图「复制」写入剪贴板的文字
    pub copy_text: String,
}

/// 钉图窗口的内容
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PinPayload {
    pub pin_id: String,
    pub image: EncodedImage,
    pub copy_text: String,
    /// 窗口宽 pt
    pub width: f64,
    /// 窗口高 pt
    pub height: f64,
}

/// 冻结时屏上的一个窗口
///
/// 注：单位 pt，相对所在显示器左上角，坐标系和 SelectionRect 一致
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapWindow {
    pub window_id: u32,
    pub owner_name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
