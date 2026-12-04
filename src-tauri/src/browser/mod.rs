pub(crate) mod commands;
mod plist;
mod system;

use serde::Serialize;

pub use system::{open, read_bindings, set_default, snapshot};

/// open_browser 收到空 bundle id 时的文案
const EMPTY_BUNDLE_ID: &str = "没有指定浏览器";
/// open_browser 收到不在浏览器列表里的 bundle id 时的文案
const UNKNOWN_BROWSER: &str = "不是已知的浏览器";

/// 系统读回的协议与 HTML 绑定
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserBindings {
    pub https_bundle_id: Option<String>,
    pub http_bundle_id: Option<String>,
    /// HTML 角色读回一致时的 bundle id
    ///
    /// 注：不一致时为空
    pub html_bundle_id: Option<String>,
    /// 是否 HTML 角色读回不一致
    pub html_mismatch: bool,
    /// 三项一致时的 bundle id
    ///
    /// 注：不一致时为空
    pub agreed_bundle_id: Option<String>,
}

/// 本机一个浏览器
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserApp {
    pub bundle_id: String,
    /// 应用本地化显示名
    pub name: String,
    /// PNG 的 Base64，不含 data URL 前缀
    pub icon_png_base64: String,
}

/// 一次系统快照
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserSnapshot {
    pub browsers: Vec<BrowserApp>,
    pub bindings: BrowserBindings,
}

/// 切换后的系统读回
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDefaultResult {
    pub requested_bundle_id: String,
    /// 是否三项读回都等于所选应用
    pub applied: bool,
    pub bindings: BrowserBindings,
    /// 未全部生效时，原生操作可返回一条可展示的原因。
    pub warning: Option<String>,
}
