//! 设置文件的读取与原子写入（规格 settings.md §3.3、§3.4）
//!
//! settings.json 与 snaptrans.json 共用这一套（SQ5：snaptrans.json 也只走这里写）。
//! 只管文件本身，不碰系统状态；调用方负责持锁，保证同一时刻只有一个写入。

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{SETTINGS_VERSION, SNAPTRANS_VERSION, SettingsFile, SnaptransSettings};

/// 带版本号的设置文件
pub(crate) trait Versioned: Serialize + DeserializeOwned + PartialEq + Default {
    /// 当前版本
    const CURRENT: u32;
    fn version(&self) -> u32;
    fn set_version(&mut self, version: u32);
}

impl Versioned for SettingsFile {
    const CURRENT: u32 = SETTINGS_VERSION;
    fn version(&self) -> u32 {
        self.version
    }
    fn set_version(&mut self, version: u32) {
        self.version = version;
    }
}

impl Versioned for SnaptransSettings {
    const CURRENT: u32 = SNAPTRANS_VERSION;
    fn version(&self) -> u32 {
        self.version
    }
    fn set_version(&mut self, version: u32) {
        self.version = version;
    }
}

/// 读取结果
pub(crate) struct Loaded<T> {
    /// 内存里要用的设置（缺字段已用默认值补齐）
    pub file: T,
    /// 读到更新版本写的文件：只读不写
    pub read_only: bool,
    /// 要带给前端的警告
    pub warnings: Vec<String>,
}

impl<T: Default> Loaded<T> {
    fn defaults(warnings: Vec<String>) -> Self {
        Self {
            file: T::default(),
            read_only: false,
            warnings,
        }
    }
}

/// 读设置文件
///
/// 先清掉上次写到一半残留的 `<文件名>.tmp`（§11 第 3 条）。
/// 文件不存在：默认值、不创建文件；读失败或解析失败：原文件改名为
/// `<文件名>.corrupt-<unix 秒>` 保留现场、用默认值、记一条警告；改名失败也只记警告。
/// 缺 version 读成 0，升到当前版本（字段迁移靠 serde alias，见 SnaptransSettings）
pub(crate) fn load<T: Versioned>(path: &Path) -> Loaded<T> {
    let mut warnings = Vec::new();
    let tmp = sibling(path, "tmp");
    if tmp.exists()
        && let Err(error) = fs::remove_file(&tmp)
    {
        warnings.push(format!("清理残留临时文件 {} 失败：{error}", tmp.display()));
    }
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Loaded::defaults(warnings);
        }
        Err(error) => {
            warnings.push(quarantine(path, &format!("读取失败：{error}")));
            return Loaded::defaults(warnings);
        }
    };
    match serde_json::from_str::<T>(&text) {
        Ok(mut file) => {
            let read_only = file.version() > T::CURRENT;
            if read_only {
                warnings.push(format!(
                    "设置文件 {} 来自更新的版本（version {}），修改将不会保存",
                    file_name(path),
                    file.version()
                ));
            } else {
                file.set_version(T::CURRENT);
            }
            Loaded {
                file,
                read_only,
                warnings,
            }
        }
        Err(error) => {
            warnings.push(quarantine(path, &format!("解析失败：{error}")));
            Loaded::defaults(warnings)
        }
    }
}

/// 把损坏的文件改名留档，返回要记下的警告
fn quarantine(path: &Path, reason: &str) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = sibling(path, &format!("corrupt-{secs}"));
    let name = file_name(path);
    match fs::rename(path, &backup) {
        Ok(()) => format!(
            "设置文件 {name} 损坏（{reason}），已改用默认值，原文件已备份为 {}",
            backup.display()
        ),
        Err(error) => {
            format!("设置文件 {name} 损坏（{reason}），已改用默认值；备份原文件失败：{error}")
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".to_string())
}

/// 同目录下 `<文件名>.<后缀>`
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    path.with_file_name(format!("{}.{suffix}", file_name(path)))
}

/// 原子写入后读回比对
///
/// 步骤：序列化 → 建目录 → 写同目录 `.tmp` 并 sync_all → rename → 重新读取反序列化逐字段比较
pub(crate) fn save<T: Versioned>(path: &Path, file: &T) -> Result<(), String> {
    let bytes =
        serde_json::to_vec_pretty(file).map_err(|error| format!("设置序列化失败：{error}"))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| format!("创建设置目录失败：{error}"))?;
    }
    let tmp = sibling(path, "tmp");
    {
        let mut out =
            File::create(&tmp).map_err(|error| format!("创建临时设置文件失败：{error}"))?;
        out.write_all(&bytes)
            .map_err(|error| format!("写入临时设置文件失败：{error}"))?;
        out.sync_all()
            .map_err(|error| format!("同步临时设置文件失败：{error}"))?;
    }
    fs::rename(&tmp, path).map_err(|error| format!("替换设置文件失败：{error}"))?;

    let text = fs::read_to_string(path).map_err(|error| format!("读回设置文件失败：{error}"))?;
    let back: T =
        serde_json::from_str(&text).map_err(|error| format!("读回设置文件解析失败：{error}"))?;
    if &back != file {
        return Err("读回的设置和写入的不一致".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{CopyMode, GeneralSettings, GetTextType, ViewMode};
    use super::*;

    /// 每个测试一个独立目录
    fn temp_dir(tag: &str) -> Result<PathBuf, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "wishbox-settings-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }

    #[test]
    fn missing_file_gives_defaults_and_creates_nothing() -> Result<(), String> {
        let dir = temp_dir("missing")?;
        let path = dir.join("settings.json");
        let loaded = load::<SettingsFile>(&path);
        assert_eq!(loaded.file, SettingsFile::default());
        assert!(!loaded.read_only);
        assert!(loaded.warnings.is_empty());
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn defaults_match_spec() {
        let g = GeneralSettings::default();
        assert!(!g.hide_dock);
        assert!(!g.hide_dock_on_close);
        assert!(!g.hide_dock_on_login);
        assert!(g.show_home_on_launch);
        assert!(g.show_menu_bar_icon);
        assert_eq!(SettingsFile::default().version, 1);
    }

    #[test]
    fn save_then_load_round_trips() -> Result<(), String> {
        let dir = temp_dir("roundtrip")?;
        let path = dir.join("nested").join("settings.json");
        let file = SettingsFile {
            version: SETTINGS_VERSION,
            general: GeneralSettings {
                hide_dock: true,
                hide_dock_on_close: true,
                hide_dock_on_login: false,
                show_home_on_launch: false,
                show_menu_bar_icon: false,
            },
        };
        save(&path, &file)?;
        assert!(!sibling(&path, "tmp").exists());
        let loaded = load::<SettingsFile>(&path);
        assert_eq!(loaded.file, file);
        assert!(loaded.warnings.is_empty());
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        assert!(text.contains("\"hideDockOnClose\": true"));
        assert!(text.contains("\"version\": 1"));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn partial_file_fills_defaults_and_upgrades_version() -> Result<(), String> {
        let dir = temp_dir("partial")?;
        let path = dir.join("settings.json");
        fs::write(&path, r#"{"general":{"hideDock":true},"unknown":1}"#)
            .map_err(|e| e.to_string())?;
        let loaded = load::<SettingsFile>(&path);
        assert!(loaded.file.general.hide_dock);
        assert!(loaded.file.general.show_home_on_launch);
        assert_eq!(loaded.file.version, SETTINGS_VERSION);
        assert!(!loaded.read_only);
        assert!(loaded.warnings.is_empty());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn newer_version_is_read_only() -> Result<(), String> {
        let dir = temp_dir("newer")?;
        let path = dir.join("settings.json");
        fs::write(&path, r#"{"version":2,"general":{"hideDock":true}}"#)
            .map_err(|e| e.to_string())?;
        let loaded = load::<SettingsFile>(&path);
        assert!(loaded.read_only);
        assert_eq!(loaded.file.version, 2);
        assert_eq!(loaded.warnings.len(), 1);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn corrupt_file_is_renamed_and_defaults_used() -> Result<(), String> {
        let dir = temp_dir("corrupt")?;
        let path = dir.join("settings.json");
        fs::write(&path, "{ not json").map_err(|e| e.to_string())?;
        let loaded = load::<SettingsFile>(&path);
        assert_eq!(loaded.file, SettingsFile::default());
        assert_eq!(loaded.warnings.len(), 1);
        assert!(!path.exists());
        let backups = fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.corrupt-")
            })
            .count();
        assert_eq!(backups, 1);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    /// §11 第 4 条：旧格式 {"accelerator": ...} 读进来是 captureAccelerator、其余默认；
    /// 保存一次后文件里有 version 1 和 captureAccelerator，没有 accelerator
    #[test]
    fn snaptrans_legacy_file_migrates_and_saves_new_keys() -> Result<(), String> {
        let dir = temp_dir("snap-legacy")?;
        let path = dir.join("snaptrans.json");
        fs::write(&path, "{\n  \"accelerator\": \"Shift+Command+2\"\n}")
            .map_err(|e| e.to_string())?;
        let loaded = load::<SnaptransSettings>(&path);
        assert!(!loaded.read_only);
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.file, SnaptransSettings::default());
        save(&path, &loaded.file)?;
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        assert!(text.contains("\"version\": 1"));
        assert!(text.contains("\"captureAccelerator\": \"Shift+Command+2\""));
        assert!(!text.contains("\"accelerator\""));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn snaptrans_round_trips_every_field() -> Result<(), String> {
        let dir = temp_dir("snap-roundtrip")?;
        let path = dir.join("snaptrans.json");
        let file = SnaptransSettings {
            version: SNAPTRANS_VERSION,
            capture_accelerator: None,
            recapture_accelerator: Some("Alt+Command+R".to_string()),
            clipboard_accelerator: Some("Control+Shift+C".to_string()),
            toggle_result_accelerator: None,
            from_lang: "en".to_string(),
            to_lang: "zh-CHS".to_string(),
            view_mode: ViewMode::Contrast,
            copy_mode: CopyMode::None,
            get_text_type: GetTextType::OriginAndTrans,
            play_sound: false,
            auto_speak: true,
            pin_by_default: true,
            auto_close: true,
            auto_close_sec: 15,
            ocr_accurate: false,
            show_boxes: false,
            merge_lines: true,
            keep_line_breaks: false,
            overlay_alpha: 0.37,
        };
        save(&path, &file)?;
        assert!(!sibling(&path, "tmp").exists());
        let loaded = load::<SnaptransSettings>(&path);
        assert_eq!(loaded.file, file);
        assert!(loaded.warnings.is_empty());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn snaptrans_corrupt_and_newer_files() -> Result<(), String> {
        let dir = temp_dir("snap-bad")?;
        let path = dir.join("snaptrans.json");
        fs::write(&path, "not json").map_err(|e| e.to_string())?;
        let loaded = load::<SnaptransSettings>(&path);
        assert_eq!(loaded.file, SnaptransSettings::default());
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains("snaptrans.json.corrupt-"));
        assert!(!path.exists());

        fs::write(&path, r#"{"version":7,"playSound":false}"#).map_err(|e| e.to_string())?;
        let loaded = load::<SnaptransSettings>(&path);
        assert!(loaded.read_only);
        assert_eq!(loaded.file.version, 7);
        assert!(!loaded.file.play_sound);
        assert_eq!(loaded.warnings.len(), 1);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    /// §11 第 3 条：启动时清掉写到一半残留的 .tmp
    #[test]
    fn stale_tmp_is_removed_on_load() -> Result<(), String> {
        let dir = temp_dir("stale-tmp")?;
        let path = dir.join("snaptrans.json");
        let tmp = sibling(&path, "tmp");
        fs::write(&tmp, "{ half").map_err(|e| e.to_string())?;
        let loaded = load::<SnaptransSettings>(&path);
        assert!(!tmp.exists());
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.file, SnaptransSettings::default());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
