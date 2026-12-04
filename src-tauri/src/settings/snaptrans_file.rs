//! snaptrans.json 的内容规则：默认值、槽位、范围修正（规格 §2.2、§3.2、§3.4、§4.1）

use tauri_plugin_global_shortcut::Shortcut;

use super::{CopyMode, GetTextType, HotkeySlot, SNAPTRANS_VERSION, SnaptransSettings, ViewMode};

/// 截图翻译默认快捷键 ⇧⌘2（官方：774.js 默认对象 screencapture_hotkey，规格 §2.2 第 1 项）
pub(crate) const DEFAULT_CAPTURE: &str = "Shift+Command+2";
/// 重新截图 ⇧⌘R（来源：用户在私聊中指定的设置项清单，总架构转述，用户本人确认待回复（SQ1）；官方 11.3.20 没有对应项；规格 §2.2 第 2 项）
pub(crate) const DEFAULT_RECAPTURE: &str = "Shift+Command+R";
/// 显示/隐藏结果 ⇧⌘1（来源：用户在私聊中指定的设置项清单，总架构转述，用户本人确认待回复（SQ1）；官方 11.3.20 没有对应项；规格 §2.2 第 4 项）
pub(crate) const DEFAULT_TOGGLE_RESULT: &str = "Shift+Command+1";
/// 自动关闭秒数最小值（规格 §2.2 第 18 项，来自〔清单〕）
pub(crate) const AUTO_CLOSE_SEC_MIN: u32 = 2;
/// 遮罩浓度范围（SQ16，总架构 2026-10-17 19:17 群裁定；§3.4 的 [0, 1] 已被它取代，19:34 再次确认）
pub(crate) const OVERLAY_ALPHA_MIN: f64 = 0.2;
pub(crate) const OVERLAY_ALPHA_MAX: f64 = 0.9;
/// 遮罩浓度默认值（总架构 2026-10-17 19:11 定的例外；转引 snaptrans §6 S1 实测 0.60，规格 S15 未复测）
pub(crate) const OVERLAY_ALPHA_DEFAULT: f64 = 0.60;

impl Default for SnaptransSettings {
    /// 规格 §2.2「默认值」列、§4.1 末段
    fn default() -> Self {
        Self {
            version: SNAPTRANS_VERSION,
            // 官方
            capture_accelerator: Some(DEFAULT_CAPTURE.to_string()),
            // 用户私聊指定的清单，总架构转述，待用户确认（SQ1）
            recapture_accelerator: Some(DEFAULT_RECAPTURE.to_string()),
            // 总架构裁定 null（与系统截屏快捷键冲突），原清单值待用户确认
            clipboard_accelerator: None,
            // 用户私聊指定的清单，总架构转述，待用户确认（SQ1）
            toggle_result_accelerator: Some(DEFAULT_TOGGLE_RESULT.to_string()),
            // 官方 sourceLanguage 'auto'
            from_lang: "auto".to_string(),
            // 官方 targetLanguage 'auto'（SQ3）
            to_lang: "auto".to_string(),
            // 官方：对照默认关，结果默认铺译图
            view_mode: ViewMode::Translated,
            // 参考值，待官方实测
            copy_mode: CopyMode::Translation,
            // SQ12 总架构群裁定补字段；默认 contrast 取自前端 stores/snaptrans.ts L39 原默认值
            get_text_type: GetTextType::Contrast,
            // 参考值，待官方实测；声音用系统 Glass（§6.5）
            play_sound: true,
            // 参考值，待官方实测
            auto_speak: false,
            // 参考值，待官方实测
            pin_by_default: true,
            // 参考值，待官方实测
            auto_close: false,
            // 参考值，待官方实测
            auto_close_sec: 8,
            // 参考值，待官方实测
            ocr_accurate: true,
            // 参考值，待官方实测
            show_boxes: true,
            // 参考值，待官方实测
            merge_lines: false,
            // 参考值，待官方实测
            keep_line_breaks: true,
            // 例外：0.60（总架构 2026-10-17 19:11）
            overlay_alpha: OVERLAY_ALPHA_DEFAULT,
        }
    }
}

impl HotkeySlot {
    /// 固定顺序：截图翻译、重新截图、翻译剪贴板、显示/隐藏结果
    pub(crate) const ALL: [HotkeySlot; 4] = [
        HotkeySlot::Capture,
        HotkeySlot::Recapture,
        HotkeySlot::Clipboard,
        HotkeySlot::ToggleResult,
    ];

    /// 界面文案（规格 §2.2）
    pub(crate) fn label(self) -> &'static str {
        match self {
            HotkeySlot::Capture => "截图翻译",
            HotkeySlot::Recapture => "重新截图",
            HotkeySlot::Clipboard => "翻译剪贴板",
            HotkeySlot::ToggleResult => "显示/隐藏结果",
        }
    }

    /// 数组下标，和 ALL 的顺序一致
    pub(crate) fn index(self) -> usize {
        match self {
            HotkeySlot::Capture => 0,
            HotkeySlot::Recapture => 1,
            HotkeySlot::Clipboard => 2,
            HotkeySlot::ToggleResult => 3,
        }
    }

    /// 恢复默认用的值（和 SnaptransSettings::default 一致）
    pub(crate) fn default_accelerator(self) -> Option<String> {
        SnaptransSettings::default().accelerator(self).clone()
    }
}

impl SnaptransSettings {
    pub(crate) fn accelerator(&self, slot: HotkeySlot) -> &Option<String> {
        match slot {
            HotkeySlot::Capture => &self.capture_accelerator,
            HotkeySlot::Recapture => &self.recapture_accelerator,
            HotkeySlot::Clipboard => &self.clipboard_accelerator,
            HotkeySlot::ToggleResult => &self.toggle_result_accelerator,
        }
    }

    pub(crate) fn accelerator_mut(&mut self, slot: HotkeySlot) -> &mut Option<String> {
        match slot {
            HotkeySlot::Capture => &mut self.capture_accelerator,
            HotkeySlot::Recapture => &mut self.recapture_accelerator,
            HotkeySlot::Clipboard => &mut self.clipboard_accelerator,
            HotkeySlot::ToggleResult => &mut self.toggle_result_accelerator,
        }
    }

    /// 组翻译请求时实际生效的 keepLineBreaks：mergeLines 为 true 时强制 false（§2.3）
    pub(crate) fn effective_keep_line_breaks(&self) -> bool {
        self.keep_line_breaks && !self.merge_lines
    }
}

/// 去空白；空串当作未设置
pub(crate) fn clean_accelerator(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// 解析快捷键并要求带修饰键（规格 §2.1【提案】）
pub(crate) fn parse_accelerator(value: &str) -> Result<Shortcut, String> {
    let shortcut: Shortcut = value
        .parse()
        .map_err(|error| format!("快捷键格式无法识别：{error}"))?;
    if shortcut.mods.is_empty() {
        return Err("快捷键必须包含修饰键".to_string());
    }
    Ok(shortcut)
}

/// 两个快捷键是否是同一组合：都能解析时比较解析结果（写法不同也算同一个），否则比较原字符串
pub(crate) fn same_combo(left: &str, right: &str) -> bool {
    match (parse_accelerator(left), parse_accelerator(right)) {
        (Ok(a), Ok(b)) => a.id() == b.id(),
        _ => left.trim().eq_ignore_ascii_case(right.trim()),
    }
}

/// 把 `accelerator` 放到 `slot` 时，和其他 3 个槽位里的哪一个重复
pub(crate) fn conflict_with(
    settings: &SnaptransSettings,
    slot: HotkeySlot,
    accelerator: &str,
) -> Option<HotkeySlot> {
    HotkeySlot::ALL.into_iter().find(|other| {
        *other != slot
            && settings
                .accelerator(*other)
                .as_deref()
                .is_some_and(|value| same_combo(value, accelerator))
    })
}

/// 和其他槽位重复时的错误文案（规格 §5 settings_set_hotkey ②）
pub(crate) fn conflict_message(other: HotkeySlot) -> String {
    format!("与「{}」冲突", other.label())
}

/// 读到文件后的范围修正，只改内存（§3.4【提案】：下次用户保存时才写回），返回要记的警告
///
/// - autoCloseSec < 2 改成 2
/// - overlayAlpha 夹到 0.2–0.9（SQ16）；不是有限数时用默认 0.60
/// - 快捷键去空白；解析失败或没有修饰键按未设置处理并记警告
pub(crate) fn normalize(settings: &mut SnaptransSettings) -> Vec<String> {
    let mut warnings = Vec::new();
    clamp_values(settings);
    for slot in HotkeySlot::ALL {
        let value = clean_accelerator(settings.accelerator(slot).clone());
        let value = match value {
            Some(text) => match parse_accelerator(&text) {
                Ok(_) => Some(text),
                Err(error) => {
                    warnings.push(format!(
                        "「{}」快捷键 {text} 无效（{error}），本次按未设置处理",
                        slot.label()
                    ));
                    None
                }
            },
            None => None,
        };
        *settings.accelerator_mut(slot) = value;
    }
    warnings
}

/// 只修正数值范围（settings_set_snaptrans 保存前用，快捷键字段由调用方另行处理）
pub(crate) fn clamp_values(settings: &mut SnaptransSettings) {
    if settings.auto_close_sec < AUTO_CLOSE_SEC_MIN {
        settings.auto_close_sec = AUTO_CLOSE_SEC_MIN;
    }
    settings.overlay_alpha = if settings.overlay_alpha.is_finite() {
        settings
            .overlay_alpha
            .clamp(OVERLAY_ALPHA_MIN, OVERLAY_ALPHA_MAX)
    } else {
        OVERLAY_ALPHA_DEFAULT
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 逐项对照规格 §2.2「默认值」列 / §4.1 末段
    #[test]
    fn defaults_match_spec_table() {
        let s = SnaptransSettings::default();
        assert_eq!(s.version, 1);
        assert_eq!(s.capture_accelerator.as_deref(), Some("Shift+Command+2"));
        assert_eq!(s.recapture_accelerator.as_deref(), Some("Shift+Command+R"));
        assert_eq!(s.clipboard_accelerator, None);
        assert_eq!(
            s.toggle_result_accelerator.as_deref(),
            Some("Shift+Command+1")
        );
        assert_eq!(s.from_lang, "auto");
        assert_eq!(s.to_lang, "auto");
        assert_eq!(s.view_mode, ViewMode::Translated);
        assert_eq!(s.copy_mode, CopyMode::Translation);
        assert_eq!(s.get_text_type, GetTextType::Contrast);
        assert!(s.play_sound);
        assert!(!s.auto_speak);
        assert!(s.pin_by_default);
        assert!(!s.auto_close);
        assert_eq!(s.auto_close_sec, 8);
        assert!(s.ocr_accurate);
        assert!(s.show_boxes);
        assert!(!s.merge_lines);
        assert!(s.keep_line_breaks);
        assert!((s.overlay_alpha - 0.60).abs() < f64::EPSILON);
    }

    /// 默认值本身能解析、带修饰键、互不重复
    #[test]
    fn default_accelerators_are_valid_and_distinct() {
        let s = SnaptransSettings::default();
        for slot in HotkeySlot::ALL {
            if let Some(value) = s.accelerator(slot) {
                assert!(parse_accelerator(value).is_ok(), "{value}");
                assert_eq!(conflict_with(&s, slot, value), None, "{value}");
            }
        }
    }

    /// 序列化字段名与 §4.2 TS interface 一致（camelCase）
    #[test]
    fn serializes_camel_case_fields() -> Result<(), String> {
        let value =
            serde_json::to_value(SnaptransSettings::default()).map_err(|e| e.to_string())?;
        let object = value.as_object().ok_or("不是对象")?;
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut expected = vec![
            "version",
            "captureAccelerator",
            "recaptureAccelerator",
            "clipboardAccelerator",
            "toggleResultAccelerator",
            "fromLang",
            "toLang",
            "viewMode",
            "copyMode",
            "getTextType",
            "playSound",
            "autoSpeak",
            "pinByDefault",
            "autoClose",
            "autoCloseSec",
            "ocrAccurate",
            "showBoxes",
            "mergeLines",
            "keepLineBreaks",
            "overlayAlpha",
        ];
        expected.sort_unstable();
        assert_eq!(keys, expected);
        assert_eq!(
            object.get("viewMode"),
            Some(&serde_json::json!("translated"))
        );
        assert_eq!(
            object.get("copyMode"),
            Some(&serde_json::json!("translation"))
        );
        assert_eq!(
            object.get("getTextType"),
            Some(&serde_json::json!("contrast"))
        );
        assert_eq!(
            object.get("clipboardAccelerator"),
            Some(&serde_json::Value::Null)
        );
        Ok(())
    }

    /// 旧文件 {"accelerator": ...}：迁到 captureAccelerator，其余默认；version 缺省读成 0
    #[test]
    fn migrates_legacy_accelerator() -> Result<(), String> {
        let old: SnaptransSettings = serde_json::from_str(r#"{"accelerator":"Shift+Command+3"}"#)
            .map_err(|e| e.to_string())?;
        assert_eq!(old.version, 0);
        assert_eq!(old.capture_accelerator.as_deref(), Some("Shift+Command+3"));
        let expected = SnaptransSettings {
            version: 0,
            capture_accelerator: Some("Shift+Command+3".to_string()),
            ..SnaptransSettings::default()
        };
        assert_eq!(old, expected);
        let cleared: SnaptransSettings =
            serde_json::from_str(r#"{"accelerator":null}"#).map_err(|e| e.to_string())?;
        assert_eq!(cleared.capture_accelerator, None);
        let text = serde_json::to_string(&expected).map_err(|e| e.to_string())?;
        assert!(text.contains("\"captureAccelerator\":\"Shift+Command+3\""));
        assert!(!text.contains("\"accelerator\""));
        Ok(())
    }

    #[test]
    fn duplicate_detection_between_slots() {
        let s = SnaptransSettings::default();
        assert_eq!(
            conflict_with(&s, HotkeySlot::Clipboard, "Shift+Command+2"),
            Some(HotkeySlot::Capture)
        );
        // 写法不同、组合相同也算重复
        assert_eq!(
            conflict_with(&s, HotkeySlot::Clipboard, "cmd+shift+r"),
            Some(HotkeySlot::Recapture)
        );
        // 和自己原来的值相同不算冲突
        assert_eq!(
            conflict_with(&s, HotkeySlot::Capture, "Shift+Command+2"),
            None
        );
        assert_eq!(
            conflict_with(&s, HotkeySlot::Clipboard, "Alt+Command+T"),
            None
        );
        assert_eq!(
            conflict_message(HotkeySlot::Recapture),
            "与「重新截图」冲突"
        );
    }

    #[test]
    fn parse_requires_modifier() {
        assert_eq!(
            parse_accelerator("2").err(),
            Some("快捷键必须包含修饰键".to_string())
        );
        assert!(parse_accelerator("Shift+Command+").is_err());
        assert!(parse_accelerator("Control+Option+K").is_ok());
    }

    #[test]
    fn normalize_clamps_and_drops_bad_accelerators() {
        let mut s = SnaptransSettings {
            auto_close_sec: 0,
            overlay_alpha: 1.5,
            recapture_accelerator: Some("  ".to_string()),
            clipboard_accelerator: Some("乱写".to_string()),
            toggle_result_accelerator: Some(" Shift+Command+1 ".to_string()),
            ..SnaptransSettings::default()
        };
        let warnings = normalize(&mut s);
        assert_eq!(s.auto_close_sec, 2);
        assert!((s.overlay_alpha - 0.9).abs() < f64::EPSILON);
        assert_eq!(s.recapture_accelerator, None);
        assert_eq!(s.clipboard_accelerator, None);
        assert_eq!(
            s.toggle_result_accelerator.as_deref(),
            Some("Shift+Command+1")
        );
        assert_eq!(warnings.len(), 1);
        let mut low = SnaptransSettings {
            overlay_alpha: 0.05,
            ..SnaptransSettings::default()
        };
        clamp_values(&mut low);
        assert!((low.overlay_alpha - 0.2).abs() < f64::EPSILON);
        let mut nan = SnaptransSettings {
            overlay_alpha: f64::NAN,
            ..SnaptransSettings::default()
        };
        clamp_values(&mut nan);
        assert!((nan.overlay_alpha - 0.60).abs() < f64::EPSILON);
    }

    #[test]
    fn merge_lines_forces_no_line_breaks() {
        let s = SnaptransSettings {
            merge_lines: true,
            keep_line_breaks: true,
            ..SnaptransSettings::default()
        };
        assert!(!s.effective_keep_line_breaks());
        assert!(SnaptransSettings::default().effective_keep_line_breaks());
    }
}
