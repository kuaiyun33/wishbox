use super::{TextTranslateRequest, TextTranslateResult, TranslateRequest, TranslateResult};

/// 可插拔的截图翻译接口
///
/// 注：由用户实现；不得在仓库里写入私有接口地址、签名或密钥
pub trait SnapTranslator: Send + Sync {
    /// 识别并翻译一张选区截图
    ///
    /// # Errors
    /// 失败时返回给界面直接展示的中文消息
    fn translate(&self, request: &TranslateRequest) -> Result<TranslateResult, String>;

    /// 翻译一段文字（翻译剪贴板用，settings 规格 §6.9 P2）
    ///
    /// 注：带默认实现，已有实现不用改
    ///
    /// # Errors
    /// 失败时返回给界面直接展示的中文消息
    fn translate_text(
        &self,
        _request: &TextTranslateRequest,
    ) -> Result<TextTranslateResult, String> {
        Err(UNIMPLEMENTED.to_string())
    }
}

/// 翻译接口未实现时的文案
pub const UNIMPLEMENTED: &str = "翻译接口未实现";

/// 占位实现
pub struct UnimplementedTranslator;

impl SnapTranslator for UnimplementedTranslator {
    fn translate(&self, _request: &TranslateRequest) -> Result<TranslateResult, String> {
        Err(UNIMPLEMENTED.to_string())
    }
}
