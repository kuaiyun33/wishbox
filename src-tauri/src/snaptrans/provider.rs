//! MyMemory 公开翻译接口。只接收已识别的文本，不上传截图。

use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;

const ENDPOINT: &str = "https://api.mymemory.translated.net/get";
const MAX_BYTES: usize = 500;
const MAX_CONCURRENT: usize = 4;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct Provider(Client);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    response_status: u16,
    response_data: Option<Translation>,
    quota_finished: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Translation {
    translated_text: String,
}

impl Provider {
    pub(super) fn new() -> Result<Self, String> {
        Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(Duration::from_secs(5))
            .user_agent("Wishbox/0.1")
            .build()
            .map(Self)
            .map_err(|_| "无法初始化翻译服务".to_string())
    }

    /// 分块满足接口的 UTF-8 字节上限；每批最多并发四行，并按 OCR 顺序合并。
    pub(super) fn translate_lines(
        &self,
        lines: &[&str],
        source: &str,
        target: &str,
    ) -> Result<Vec<String>, String> {
        if source == target {
            return Ok(lines.iter().map(|line| (*line).to_string()).collect());
        }
        let pair = format!("{}|{}", provider_code(source), provider_code(target));
        let mut output = Vec::with_capacity(lines.len());
        for batch in lines.chunks(MAX_CONCURRENT) {
            std::thread::scope(|scope| {
                let tasks: Vec<_> = batch
                    .iter()
                    .map(|line| {
                        let pair = &pair;
                        scope.spawn(move || self.translate_line(line, pair))
                    })
                    .collect();
                tasks
                    .into_iter()
                    .map(|task| task.join().map_err(|_| "翻译后台任务异常".to_string())?)
                    .collect::<Result<Vec<_>, _>>()
            })
            .map(|translated| output.extend(translated))?;
        }
        Ok(output)
    }

    fn translate_line(&self, text: &str, pair: &str) -> Result<String, String> {
        let translations = segments(text)
            .map(|segment| {
                let response = self
                    .0
                    .get(ENDPOINT)
                    .query(&[("q", segment), ("langpair", pair)])
                    .send()
                    .map_err(|_| "无法连接翻译服务，请检查网络后重试".to_string())?;
                if response.status().as_u16() == 429 {
                    return Err("在线翻译额度已用完，请稍后再试".to_string());
                }
                let response = response
                    .error_for_status()
                    .map_err(|error| {
                        format!(
                            "翻译服务暂时不可用（{}）",
                            error.status().map_or(0, |value| value.as_u16())
                        )
                    })?
                    .json::<Response>()
                    .map_err(|_| "翻译服务返回了无法读取的结果".to_string())?;
                if response.response_status == 429 || response.quota_finished == Some(true) {
                    return Err("在线翻译额度已用完，请稍后再试".to_string());
                }
                response
                    .response_data
                    .filter(|data| {
                        response.response_status == 200 && !data.translated_text.trim().is_empty()
                    })
                    .map(|data| data.translated_text)
                    .ok_or_else(|| format!("翻译服务未返回译文（{}）", response.response_status))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(translations.join(" "))
    }
}

fn provider_code(code: &str) -> &str {
    match code {
        "zh-CHS" | "zh-Hans" => "zh-CN",
        "zh-CHT" | "zh-Hant" => "zh-TW",
        _ => code,
    }
}

/// 优先从空白处断开，且不截断多字节字符。
fn segments(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        text = text.trim_start();
        if text.is_empty() {
            return None;
        }
        let mut boundary = text.floor_char_boundary(MAX_BYTES);
        if boundary < text.len() {
            let fit = &text[..boundary];
            if let Some(space) = fit.rfind(char::is_whitespace)
                && space > boundary / 2
            {
                boundary = space;
            }
        }
        let (segment, rest) = text.split_at(boundary);
        text = rest;
        Some(segment.trim_end())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_long_utf8_without_losing_characters() {
        let input = "测试😀".repeat(220);
        let chunks: Vec<_> = segments(&input).collect();
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|chunk| chunk.len() <= MAX_BYTES));
        assert_eq!(chunks.concat(), input);
    }

    #[test]
    fn keeps_words_whole_near_byte_limit() {
        let input = "word ".repeat(101);
        let chunks: Vec<_> = segments(&input).collect();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks.join(" "), input.trim());
    }
}
