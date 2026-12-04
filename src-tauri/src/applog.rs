//! 文件日志（总架构 2026-10-17 21:33 批准）
//!
//! 写到 tauri `PathResolver::app_log_dir()`：tauri 2.12.4 src/path/desktop.rs L296–310，
//! macOS 上是 `~/Library/Logs/<identifier>`，本项目即 `~/Library/Logs/app.wishbox.desktop/app.log`。
//! 单个文件写到 1MB 就轮转，连当前文件一共保留 3 份：app.log、app.log.1、app.log.2（最旧）。
//! 每行前面是 UTC 时间（结尾带 Z），不依赖时区库。
//! 同时照旧写 stderr（`tauri dev` 时还能在终端看到）。init 之前、或写文件失败时只写 stderr，不 panic。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

/// 当前日志文件名
const FILE_NAME: &str = "app.log";
/// 单个文件上限：1MB
const MAX_BYTES: u64 = 1024 * 1024;
/// 连当前文件一共保留几份
const KEEP: usize = 3;

/// 前端日志 message 上限（转义后按字节，总架构 2026-10-17 21:42 定 4KB）
const FRONTEND_MESSAGE_MAX: usize = 4096;
/// 前端日志 level 上限（字节）
const FRONTEND_LEVEL_MAX: usize = 32;
/// 前端日志 scope 上限（字节）
const FRONTEND_SCOPE_MAX: usize = 128;

/// 日志目录，init 成功后才有
static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
/// 串行化写文件和轮转
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 写一行日志，用法同 `eprintln!`
macro_rules! log_line {
    ($($arg:tt)*) => {
        $crate::applog::write(&format!($($arg)*))
    };
}
pub(crate) use log_line;

/// 建日志目录并记住它，返回当前日志文件路径
///
/// 注：在 setup 里最先调用；失败时日志只写 stderr
pub(crate) fn init(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|error| format!("拿不到日志目录：{error}"))?;
    fs::create_dir_all(&dir).map_err(|error| format!("建日志目录失败：{error}"))?;
    let dir = LOG_DIR.get_or_init(|| dir);
    Ok(dir.join(FILE_NAME))
}

/// 当前日志文件路径；init 没成功时为 None
pub(crate) fn log_path() -> Option<PathBuf> {
    LOG_DIR.get().map(|dir| dir.join(FILE_NAME))
}

/// 写一行：stderr 一份，日志文件一份（带 UTC 时间）
pub(crate) fn write(line: &str) {
    eprintln!("{line}");
    let Some(dir) = LOG_DIR.get() else {
        return;
    };
    let Ok(_guard) = WRITE_LOCK.lock() else {
        eprintln!("[applog] 日志锁异常，这一行没有写进文件");
        return;
    };
    let text = format!("{} {line}\n", format_utc(now_millis()));
    if let Err(error) = append_to(dir, &text, MAX_BYTES) {
        eprintln!("[applog] 写日志文件失败：{error}");
    }
}

/// 拼前端日志的一行：`[frontend] [level] [scope] message`
///
/// 注：三段都先转义（见 escape_line），再按字节截断到各自上限；截断时注明原长
pub(crate) fn frontend_line(level: &str, scope: &str, message: &str) -> String {
    format!(
        "[frontend] [{}] [{}] {}",
        limit(level, FRONTEND_LEVEL_MAX),
        limit(scope, FRONTEND_SCOPE_MAX),
        limit(message, FRONTEND_MESSAGE_MAX)
    )
}

/// 转义后截断到 max 字节（落在字符边界上），截断时追加原长说明
fn limit(text: &str, max: usize) -> String {
    let escaped = escape_line(text);
    if escaped.len() <= max {
        return escaped;
    }
    let mut end = max;
    while end > 0 && !escaped.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…（已截断，原文 {} 字节）", &escaped[..end], text.len())
}

/// 把一段文本压成一行：反斜杠写成 `\\`，换行写成 `\n`，回车写成 `\r`，
/// 制表符写成 `\t`，其余控制字符写成 `\u{xx}`
fn escape_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{{{:x}}}", u32::from(ch))),
            ch => out.push(ch),
        }
    }
    out
}

/// 追加一段文本；当前文件非空且加上这段会超过 max 时先轮转
fn append_to(dir: &Path, text: &str, max: u64) -> io::Result<()> {
    let path = dir.join(FILE_NAME);
    if let Ok(meta) = fs::metadata(&path) {
        let incoming = u64::try_from(text.len()).unwrap_or(u64::MAX);
        if meta.len() > 0 && meta.len().saturating_add(incoming) > max {
            rotate(dir)?;
        }
    }
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    file.write_all(text.as_bytes())
}

/// 轮转：删掉最旧的 app.log.{KEEP-1}，其余序号各加一，app.log 改名为 app.log.1
fn rotate(dir: &Path) -> io::Result<()> {
    let oldest = rotated(dir, KEEP - 1);
    if oldest.exists() {
        fs::remove_file(&oldest)?;
    }
    for index in (1..KEEP - 1).rev() {
        let from = rotated(dir, index);
        if from.exists() {
            fs::rename(&from, rotated(dir, index + 1))?;
        }
    }
    fs::rename(dir.join(FILE_NAME), rotated(dir, 1))
}

/// 第 index 份旧日志的路径
fn rotated(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("{FILE_NAME}.{index}"))
}

/// 现在距 1970-01-01 UTC 的毫秒数；系统时间早于 1970 时记 0
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// 毫秒时间戳格式化成 `YYYY-MM-DDTHH:MM:SS.mmmZ`
fn format_utc(millis: u64) -> String {
    let secs = millis / 1000;
    let ms = millis % 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// 1970-01-01 起的天数换成公历年月日（Howard Hinnant 的 civil_from_days 算法）
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期望值由 Python datetime 换算（UTC）
    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_utc(951_868_799_999), "2000-02-29T23:59:59.999Z");
        assert_eq!(format_utc(1_792_243_980_123), "2026-10-17T13:33:00.123Z");
    }

    fn read(path: &Path) -> Result<String, String> {
        fs::read_to_string(path).map_err(|error| format!("{}：{error}", path.display()))
    }

    #[test]
    fn rotates_and_keeps_three_files() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("wishbox-applog-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        for text in ["aaaaaaaa\n", "bbbbbbbb\n", "cccccccc\n", "dddddddd\n"] {
            append_to(&dir, text, 10).map_err(|error| error.to_string())?;
        }
        assert_eq!(read(&dir.join(FILE_NAME))?, "dddddddd\n");
        assert_eq!(read(&rotated(&dir, 1))?, "cccccccc\n");
        assert_eq!(read(&rotated(&dir, 2))?, "bbbbbbbb\n");
        assert!(!rotated(&dir, 3).exists());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn frontend_line_escapes_newlines_and_controls() {
        assert_eq!(
            frontend_line("error", "snaptrans.overlay", "第一行\n第二行\r\t\\x\u{7}"),
            "[frontend] [error] [snaptrans.overlay] 第一行\\n第二行\\r\\t\\\\x\\u{7}"
        );
        assert!(!frontend_line("a\nb", "c\nd", "e\nf").contains('\n'));
    }

    #[test]
    fn frontend_line_truncates_message_on_char_boundary() {
        // 「中」是 3 字节；4096 不是 3 的倍数，截断点要退回字符边界
        let message = "中".repeat(2000);
        let line = frontend_line("info", "s", &message);
        let kept = "中".repeat(FRONTEND_MESSAGE_MAX / 3);
        assert_eq!(
            line,
            format!("[frontend] [info] [s] {kept}…（已截断，原文 6000 字节）")
        );
    }

    #[test]
    fn frontend_line_keeps_message_at_limit() {
        let message = "a".repeat(FRONTEND_MESSAGE_MAX);
        assert_eq!(
            frontend_line("info", "s", &message),
            format!("[frontend] [info] [s] {message}")
        );
    }

    #[test]
    fn appends_without_rotating_under_limit() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("wishbox-applog-small-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        append_to(&dir, "a\n", 10).map_err(|error| error.to_string())?;
        append_to(&dir, "b\n", 10).map_err(|error| error.to_string())?;
        assert_eq!(read(&dir.join(FILE_NAME))?, "a\nb\n");
        assert!(!rotated(&dir, 1).exists());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
