//! 群聊网页的公开元数据与封面。网页正文和远程图片地址不进入 WebView。

use std::{net::IpAddr, path::PathBuf, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use dom_query::Document;
use reqwest::{Client, Response, header, redirect::Policy};
use serde::Serialize;
use tokio::{net::lookup_host, sync::Semaphore, time::timeout};
use url::Url;

use super::preview_store::PreviewStore;

/// 限制滚动聊天记录时同时解析的网页数量。
static SLOTS: Semaphore = Semaphore::const_new(4);
/// 解压后最多读取 256 KiB 网页头。
const HTML_LIMIT: usize = 256 * 1024;
/// 解压后封面不超过 768 KiB。
const IMAGE_LIMIT: usize = 768 * 1024;
/// 网络响应与磁盘快照共用的封面格式，禁止加载外部地址或 SVG。
pub(super) const COVER_TYPES: [&str; 5] = [
    "image/jpeg",
    "image/png",
    "image/webp",
    "image/gif",
    "image/avif",
];

/// 只向消息气泡返回文本和经过格式检查的内嵌图片。
#[derive(Default, Serialize)]
pub struct LinkPreview {
    pub(super) title: String,
    pub(super) description: String,
    pub(super) image: Option<String>,
}

/// 自动预览只访问默认端口的 HTTP(S) 域名，本地地址仍可由用户手动打开。
fn preview_host(url: &Url) -> Option<&str> {
    if !matches!(url.scheme(), "http" | "https")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > 8192
    {
        return None;
    }
    let host = url.domain()?;
    let (_, suffix) = host.rsplit_once('.')?;
    if matches!(
        suffix,
        "" | "localhost" | "local" | "internal" | "home" | "lan" | "arpa" | "onion"
    ) {
        return None;
    }
    Some(host)
}

/// 排除内网、回环、链路本地、测试网、隧道和保留地址。
fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_documentation()
                && !matches!(
                    v4.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [198, 18 | 19, ..]
                )
        }
        IpAddr::V6(v6) => {
            let [first, second, ..] = v6.segments();
            (0x2000..=0x3fff).contains(&first)
                && !matches!(
                    (first, second),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

/// 每跳固定到本次解析并校验过的公网地址，封面沿用相同限制。
async fn fetch(mut url: Url) -> Option<Response> {
    for _ in 0..=3 {
        let host = preview_host(&url)?;
        let addresses: Vec<_> = lookup_host((host, url.port_or_known_default()?))
            .await
            .ok()?
            .filter(|addr| public_address(addr.ip()))
            .collect();
        if addresses.is_empty() {
            return None;
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .resolve_to_addrs(host, &addresses)
            .user_agent("Wishbox/0.1 (Link Preview)")
            .build()
            .ok()?;
        let response = client
            .get(url.clone())
            .header(header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.6")
            .send()
            .await
            .ok()?;
        if response.status().is_success() {
            return Some(response);
        }
        if !response.status().is_redirection() {
            return None;
        }
        url = url
            .join(response.headers().get(header::LOCATION)?.to_str().ok()?)
            .ok()?;
    }
    None
}

/// 仅截取网页头，超限或不完整的封面直接舍弃。
async fn read_body(mut response: Response, image: bool) -> Option<Vec<u8>> {
    let limit = if image { IMAGE_LIMIT } else { HTML_LIMIT };
    if image
        && response
            .content_length()
            .is_some_and(|size| size > limit as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        let start = body.len().saturating_sub(6);
        let left = limit - body.len();
        if image && chunk.len() > left {
            return None;
        }
        body.extend_from_slice(&chunk[..chunk.len().min(left)]);
        if !image
            && (body.len() == limit
                || body[start..]
                    .windows(7)
                    .any(|s| s.eq_ignore_ascii_case(b"</head>")))
        {
            break;
        }
    }
    Some(body)
}

/// 优先读取分享卡片字段，缺失时回退到标准 HTML 标题和描述。
fn metadata(base: &Url, html: &str) -> (LinkPreview, Option<Url>) {
    let document = Document::from(html);
    let meta = |keys: &[&str]| {
        keys.iter().find_map(|key| {
            let selector = format!("meta[property='{key}'], meta[name='{key}']");
            let value = document.select_single(&selector).attr("content")?;
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        })
    };
    let clean = |text: &str, limit| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(limit)
            .collect::<String>()
    };
    let mut title = meta(&["og:title", "twitter:title"])
        .unwrap_or_else(|| document.select_single("title").text().to_string());
    // 分享站点有时以成功状态码返回验证页，此时保留消息自身的来源标识。
    if matches!(
        title.trim(),
        "环境异常" | "安全验证" | "微信安全验证" | "验证码" | "访问过于频繁" | "Just a moment..."
    ) || title.contains("验证码中间页")
    {
        return (LinkPreview::default(), None);
    }
    if base.domain() == Some("mp.weixin.qq.com") && title.trim() == "微信公众平台" {
        title.clear();
    }
    let description =
        meta(&["og:description", "twitter:description", "description"]).unwrap_or_default();
    let image = meta(&[
        "og:image:secure_url",
        "og:image",
        "twitter:image",
        "twitter:image:src",
    ])
    .and_then(|path| base.join(&path).ok())
    .filter(|url| preview_host(url).is_some());
    (
        LinkPreview {
            title: clean(&title, 120),
            description: clean(&description, 200),
            image: None,
        },
        image,
    )
}

/// 校验实际图片格式，不把 HTML 或 SVG 当作远程封面渲染。
async fn cover(response: Response) -> Option<String> {
    let bytes = read_body(response, true).await?;
    let mime = infer::get(&bytes)?.mime_type();
    if !COVER_TYPES.contains(&mime) {
        return None;
    }
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

/// 先校验地址，再读本机快照。命中时不占网络并发名额，也不做 DNS 查询。
pub(super) async fn load(
    url: Url,
    store: &PreviewStore,
    root: Option<PathBuf>,
) -> Option<LinkPreview> {
    preview_host(&url)?;
    store.get_or_fetch(root, url, fetch_preview).await
}

/// 网页与封面分开限时，封面超时仍保留已经读到的文字。
async fn fetch_preview(url: Url) -> Option<LinkPreview> {
    let _permit = timeout(Duration::from_secs(2), SLOTS.acquire())
        .await
        .ok()?
        .ok()?;
    let (mut preview, image) = timeout(Duration::from_secs(5), async {
        let response = fetch(url).await?;
        let base = response.url().clone();
        let mime = response
            .headers()
            .get(header::CONTENT_TYPE)?
            .to_str()
            .ok()?
            .split(';')
            .next()?
            .trim()
            .to_ascii_lowercase();
        if mime.starts_with("image/") {
            return Some((
                LinkPreview {
                    image: Some(cover(response).await?),
                    ..LinkPreview::default()
                },
                None,
            ));
        }
        if !matches!(mime.as_str(), "text/html" | "application/xhtml+xml") {
            return None;
        }
        let bytes = read_body(response, false).await?;
        tokio::task::spawn_blocking(move || metadata(&base, &String::from_utf8_lossy(&bytes)))
            .await
            .ok()
    })
    .await
    .ok()??;
    if let Some(url) = image {
        preview.image = timeout(Duration::from_secs(3), async {
            cover(fetch(url).await?).await
        })
        .await
        .ok()
        .flatten();
    }
    Some(preview)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_fields_override_page_title_and_resolve_relative_cover() {
        let base = Url::parse("https://example.org/articles/read").unwrap();
        let (card, cover) = metadata(
            &base,
            r#"<title>首页</title>
            <meta name="description" content="页面说明">
            <meta content=" 徒步 &amp; 旅行 " property="og:title">
            <meta property="og:description" content="第一段
              第二段">
            <meta property="og:image" content="../cover.jpg?a=1&amp;b=2">"#,
        );
        assert_eq!(card.title, "徒步 & 旅行");
        assert_eq!(card.description, "第一段 第二段");
        assert_eq!(
            cover.unwrap().as_str(),
            "https://example.org/cover.jpg?a=1&b=2"
        );
    }

    #[test]
    fn ordinary_pages_and_verification_pages_fall_back_safely() {
        let base = Url::parse("https://mp.weixin.qq.com/s/example").unwrap();
        let (card, cover) = metadata(
            &base,
            r#"<title>文章</title>
            <meta name="description" content="文章摘要">
            <meta name="twitter:image" content="http://127.0.0.1/test">"#,
        );
        assert_eq!(card.title, "文章");
        assert_eq!(card.description, "文章摘要");
        assert!(cover.is_none());
        let (card, cover) = metadata(
            &base,
            r#"<title>环境异常</title><meta property="og:image" content="/captcha.png">"#,
        );
        assert!(card.title.is_empty() && cover.is_none());
        let (card, _) = metadata(&base, &format!("<title>{}</title>", "旅".repeat(150)));
        assert_eq!(card.title.chars().count(), 120);
    }

    #[test]
    fn preview_rejects_local_urls_and_reserved_dns_answers() {
        for value in [
            "file:///tmp/example",
            "ftp://example.org/",
            "https://user:pass@example.org/",
            "http://localhost",
            "http://server.local/",
            "http://example.org:3000/",
            "http://2130706433/",
            "http://[::1]/",
            "http://10.1.1.1/",
        ] {
            assert!(
                preview_host(&Url::parse(value).unwrap()).is_none(),
                "{value}"
            );
        }
        for value in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "198.18.1.1",
            "100.64.1.1",
            "224.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
            "2002:7f00:1::",
        ] {
            assert!(!public_address(value.parse().unwrap()), "{value}");
        }
        for value in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_address(value.parse().unwrap()), "{value}");
        }
    }
}
