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

enum SegmentError {
    Rejected(String),
    Unavailable(String),
}

impl SegmentError {
    fn from_status(status: u16, message: String) -> Self {
        match status {
            200 | 400 | 413 | 414 | 422 => Self::Rejected(message),
            _ => Self::Unavailable(message),
        }
    }

    fn into_message(self) -> String {
        match self {
            Self::Rejected(message) | Self::Unavailable(message) => message,
        }
    }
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

    /// 合并连续短行以减少请求，按输入顺序返回各行译文。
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
        let groups: Vec<_> = line_groups(lines).collect();
        for batch in groups.chunks(MAX_CONCURRENT) {
            let results =
                translate_concurrently(batch, |group| self.translate_group(group, &pair))?;
            for (group, result) in batch.iter().zip(results) {
                if let Some(translated) = result {
                    output.extend(translated);
                } else {
                    for lines in group.chunks(MAX_CONCURRENT) {
                        output.extend(translate_concurrently(lines, |line| {
                            self.translate_line(line, &pair)
                        })?);
                    }
                }
            }
        }
        Ok(output)
    }

    fn translate_group(&self, lines: &[&str], pair: &str) -> Result<Option<Vec<String>>, String> {
        if let [line] = lines {
            return self.translate_line(line, pair).map(|text| Some(vec![text]));
        }
        let text = lines.join("\n");
        match self.translate_segment(&text, pair) {
            Ok(translated) => Ok(split_translation(&translated, lines.len())),
            Err(SegmentError::Rejected(_)) => Ok(None),
            Err(error) => Err(error.into_message()),
        }
    }

    fn translate_line(&self, text: &str, pair: &str) -> Result<String, String> {
        let translations = segments(text)
            .map(|segment| {
                self.translate_segment(segment, pair)
                    .map_err(SegmentError::into_message)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(translations.join(" "))
    }

    fn translate_segment(&self, text: &str, pair: &str) -> Result<String, SegmentError> {
        let response = self
            .0
            .get(ENDPOINT)
            .query(&[("q", text), ("langpair", pair)])
            .send()
            .map_err(|_| SegmentError::Unavailable("无法连接翻译服务，请检查网络后重试".into()))?;
        let response = response
            .error_for_status()
            .map_err(|error| {
                let status = error.status().map_or(0, |value| value.as_u16());
                if status == 429 {
                    return SegmentError::Unavailable("在线翻译额度已用完，请稍后再试".into());
                }
                SegmentError::from_status(status, format!("翻译服务暂时不可用（{status}）"))
            })?
            .json::<Response>()
            .map_err(|_| SegmentError::Unavailable("翻译服务返回了无法读取的结果".into()))?;
        if response.response_status == 429 || response.quota_finished == Some(true) {
            return Err(SegmentError::Unavailable(
                "在线翻译额度已用完，请稍后再试".into(),
            ));
        }
        response
            .response_data
            .filter(|data| {
                response.response_status == 200 && !data.translated_text.trim().is_empty()
            })
            .map(|data| data.translated_text)
            .ok_or_else(|| {
                let status = response.response_status;
                SegmentError::from_status(status, format!("翻译服务未返回译文（{status}）"))
            })
    }
}

fn translate_concurrently<T: Sync, R: Send>(
    batch: &[T],
    translate: impl Fn(&T) -> Result<R, String> + Sync,
) -> Result<Vec<R>, String> {
    std::thread::scope(|scope| {
        let tasks: Vec<_> = batch
            .iter()
            .map(|item| scope.spawn(|| translate(item)))
            .collect();
        tasks
            .into_iter()
            .map(|task| task.join().map_err(|_| "翻译后台任务异常".to_string())?)
            .collect()
    })
}

/// 空行、已有换行的分段和超长行各自成组。
fn line_groups<'a, 'b>(mut lines: &'a [&'b str]) -> impl Iterator<Item = &'a [&'b str]> {
    std::iter::from_fn(move || {
        let (first, rest) = lines.split_first()?;
        let mut len = first.len();
        let mut count = 1;
        if batchable(first) && len < MAX_BYTES {
            for line in rest {
                if !batchable(line) || line.len() >= MAX_BYTES - len {
                    break;
                }
                len += 1 + line.len();
                count += 1;
            }
        }
        let (group, remaining) = lines.split_at(count);
        lines = remaining;
        Some(group)
    })
}

fn batchable(line: &str) -> bool {
    !line.trim().is_empty() && !line.contains(['\r', '\n'])
}

/// 译文换行与原文一致时才用于定位 OCR 结果。
fn split_translation(text: &str, expected_lines: usize) -> Option<Vec<String>> {
    let lines: Vec<_> = text.lines().map(str::trim).collect();
    (lines.len() == expected_lines && lines.iter().all(|line| !line.is_empty()))
        .then(|| lines.into_iter().map(str::to_owned).collect())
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

    #[test]
    fn groups_lines_without_exceeding_request_limit() {
        let cjk = "字".repeat(166);
        let long = "a".repeat(MAX_BYTES + 1);
        let lines = [cjk.as_str(), "a", "b", " ", "c\nd", long.as_str(), "e", "f"];
        let groups: Vec<_> = line_groups(&lines).collect();
        assert_eq!(
            groups,
            [
                &lines[..2],
                &lines[2..3],
                &lines[3..4],
                &lines[4..5],
                &lines[5..6],
                &lines[6..]
            ]
        );
        assert_eq!(groups[0].join("\n").len(), MAX_BYTES);
    }

    #[test]
    fn rejects_batched_translations_that_cannot_be_mapped_to_lines() {
        assert_eq!(
            split_translation(" 甲\r\n乙\n", 2),
            Some(vec!["甲".into(), "乙".into()])
        );
        assert_eq!(split_translation("合并译文", 2), None);
        assert_eq!(split_translation("甲\n\n乙", 3), None);
    }
}
