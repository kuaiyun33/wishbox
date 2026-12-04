//! 自动朗读：AVSpeechSynthesizer（规格 §6.4，SQ6）
//!
//! objc2-avf-audio 0.3.2 `src/generated/AVSpeechSynthesis.rs`：`AVSpeechSynthesizer::new`（L511）、
//! `speakUtterance`（L559）、`stopSpeakingAtBoundary`（L592）、`isSpeaking`（L551）、
//! `AVSpeechUtterance::speechUtteranceWithString`（L379）、`setVoice`（L433）、
//! `AVSpeechSynthesisVoice::voiceWithLanguage`（L249），都是 `unsafe fn`。
//! Apple：系统不会替你持有 synthesizer，要自己持有到说完——实例放在主线程的 thread_local 里，
//! 主线程活多久它就活多久。是否必须在主线程创建 / 调用是规格 S6【未核实】，这里统一放主线程。

/// 翻译结果的语言代码 → AVSpeechSynthesisVoice 的 BCP-47 代码【提案】
///
/// 语种表本身还是 snaptrans Q11 未定项；认不出（含 "auto"）时返回 None，用系统默认语音
pub(crate) fn voice_language(lang: &str) -> Option<&'static str> {
    let code = match lang.trim().to_ascii_lowercase().as_str() {
        "zh-chs" | "zh-cn" | "zh-hans" | "zh" => "zh-CN",
        "zh-cht" | "zh-tw" | "zh-hant" => "zh-TW",
        "en" | "en-us" => "en-US",
        "en-gb" => "en-GB",
        "ja" | "ja-jp" => "ja-JP",
        "ko" | "ko-kr" => "ko-KR",
        "fr" | "fr-fr" => "fr-FR",
        "de" | "de-de" => "de-DE",
        "es" | "es-es" => "es-ES",
        "it" | "it-it" => "it-IT",
        "ru" | "ru-ru" => "ru-RU",
        "pt" | "pt-br" => "pt-BR",
        _ => return None,
    };
    Some(code)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2_avf_audio::{
        AVSpeechBoundary, AVSpeechSynthesisVoice, AVSpeechSynthesizer, AVSpeechUtterance,
    };
    use objc2_foundation::NSString;

    use super::voice_language;

    thread_local! {
        /// 只在主线程访问；第一次朗读时创建，之后一直持有
        static SYNTHESIZER: RefCell<Option<Retained<AVSpeechSynthesizer>>> = const { RefCell::new(None) };
    }

    /// 朗读 text；正在读上一段时先立即停掉
    pub(crate) fn speak(text: &str, lang: &str) -> Result<(), String> {
        if objc2::MainThreadMarker::new().is_none() {
            return Err("朗读必须在主线程调用".to_string());
        }
        SYNTHESIZER.with(|slot| {
            let mut slot = slot
                .try_borrow_mut()
                .map_err(|_| "朗读状态异常".to_string())?;
            // SAFETY: new 没有前置条件；实例只在主线程创建和使用
            let synthesizer = slot.get_or_insert_with(|| unsafe { AVSpeechSynthesizer::new() });
            // SAFETY: 以下调用的参数都是有效的 Objective-C 对象引用，在主线程调用
            unsafe {
                if synthesizer.isSpeaking() {
                    let _ = synthesizer.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
                }
                let utterance =
                    AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(text));
                if let Some(code) = voice_language(lang) {
                    let voice =
                        AVSpeechSynthesisVoice::voiceWithLanguage(Some(&NSString::from_str(code)));
                    utterance.setVoice(voice.as_deref());
                }
                synthesizer.speakUtterance(&utterance);
            }
            Ok(())
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(crate) fn speak(_text: &str, _lang: &str) -> Result<(), String> {
        Err("朗读只支持 macOS".to_string())
    }
}

pub(crate) use platform::speak;

#[cfg(test)]
mod tests {
    use super::voice_language;

    #[test]
    fn maps_known_codes_and_falls_back() {
        assert_eq!(voice_language("zh-CHS"), Some("zh-CN"));
        assert_eq!(voice_language("en"), Some("en-US"));
        assert_eq!(voice_language("auto"), None);
        assert_eq!(voice_language(""), None);
    }
}
