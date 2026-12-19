//! 自动登录模块单元与集成测试：覆盖解析、TOTP、接码轮询、加密存储、并发回调与队列引擎。

use super::broker::{ExchangedTokens, OAuthBroker, OAuthEndpoints, build_auth_url, exchange_code};
use super::browser::{
    BrowserRunError, BrowserRunRequest, EmailCodeAnswer, EmailCodePrompt, LoginBrowserDriver,
};
use super::core::{
    classify_auth_error, classify_auth_error_with_hint, compose_credential, extract_email_code,
    fetch_email_code, parse_batch, parse_credential, totp_code, totp_remaining_ms,
    with_pickup_url,
};
use super::diagnostics::{
    build_screenshot_filename, is_valid_png, prune_screenshots_dir, resolve_safe_screenshot_path,
    save_png_with_retention,
};
use super::manager::{
    AutoLoginAccountSummary, AutoLoginHost, AutoLoginManager, AutoLoginState, PendingEmailRequest,
    build_auth_json_from_tokens,
};
use super::secrets::{AutoLoginSettings, AutoLoginSettingsPatch, LoginSecretsStore, validate_settings};
use crate::accounts::{
    AccountProfileView, AppStore, AuthSummary, ProxySettings, QuotaRule, RouteHealth, UsageStats,
    now_string, usage_reset_safety,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

const FIRST: &str = "demo.user@example.com----DemoPass-123----JBSWY3DPEHPK3PXP---------------https://mail.example.com/show/demo-token/demo.pickup+tag@example.com";
const SECOND: &str = "demo.two@example.com----Str0ng&Pass%9----KRSXG5CTMVRXEZLU";

fn cred(email: &str, url: Option<&str>) -> String {
    match url {
        Some(u) if !u.is_empty() => format!("{email}----pass-{}----JBSWY3DPEHPK3PXP----{u}", email.len()),
        _ => format!("{email}----pass-{}----JBSWY3DPEHPK3PXP", email.len()),
    }
}

fn make_jwt(payload: serde_json::Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let body = URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
    format!("{header}.{body}.signature")
}

fn sample_profile_view(email: &str) -> AccountProfileView {
    AccountProfileView {
        id: format!("profile-{email}"),
        alias: email.to_string(),
        note: String::new(),
        enabled: true,
        priority: 100,
        cooldown_until: None,
        quota_rule: QuotaRule::default(),
        summary: AuthSummary {
            email: Some(email.to_string()),
            plan: Some("plus".to_string()),
            account_id: Some(format!("acct-{email}")),
            access_token_exp: Some(chrono::Utc::now().timestamp() + 3600),
            auth_mode: Some("chatgpt".to_string()),
            ..AuthSummary::default()
        },
        api_config: None,
        usage: UsageStats::default(),
        usage_reset_safety: usage_reset_safety(&UsageStats::default()),
        route_health: RouteHealth::default(),
        created_at: now_string(),
        updated_at: now_string(),
    }
}

#[test]
fn parses_both_seller_credential_shapes_and_fullwidth_dashes() {
    let first = parse_credential(FIRST).unwrap();
    assert_eq!(first.email, "demo.user@example.com");
    assert_eq!(first.password, "DemoPass-123");
    assert_eq!(first.totp_secret, "JBSWY3DPEHPK3PXP");
    assert_eq!(
        first.pickup_url,
        "https://mail.example.com/show/demo-token/demo.pickup+tag@example.com"
    );
    let second = parse_credential(SECOND).unwrap();
    assert_eq!(second.email, "demo.two@example.com");
    assert_eq!(second.password, "Str0ng&Pass%9");
    assert_eq!(second.pickup_url, "");
    assert_eq!(second.masked_email, "de***@example.com");

    // 兼容全角短横线和破折号
    let fullwidth = parse_credential("cn@example.com－－－－Pass#1————JBSWY3DPEHPK3PXP").unwrap();
    assert_eq!(fullwidth.email, "cn@example.com");
    assert_eq!(fullwidth.password, "Pass#1");
    assert_eq!(fullwidth.totp_secret, "JBSWY3DPEHPK3PXP");
}

#[test]
fn composes_rotated_credential_and_keeps_pickup_url() {
    assert_eq!(
        compose_credential("a@b.c", "Pass#1", "JBSWY3DPEHPK3PXP", ""),
        "a@b.c----Pass#1----JBSWY3DPEHPK3PXP"
    );
    assert_eq!(
        compose_credential(
            "a@b.c",
            "Pass#1",
            "JBSWY3DPEHPK3PXP",
            " https://pickup.example/code "
        ),
        "a@b.c----Pass#1----JBSWY3DPEHPK3PXP----https://pickup.example/code"
    );
}

#[test]
fn rejects_malformed_credentials_with_readable_errors() {
    assert!(parse_credential("").unwrap_err().contains("请填写密钥账号串"));
    assert!(parse_credential("a@b.c----p").unwrap_err().contains("格式"));
    assert!(
        parse_credential("not-an-email----pass----ABCDEFGHIJKLMNOP")
            .unwrap_err()
            .contains("邮箱无效")
    );
    assert!(
        parse_credential("a@b.c----pass----1234")
            .unwrap_err()
            .contains("2FA 密钥无效")
    );
    assert!(
        parse_credential("a@b.c----pass----ABCDEFGHIJKLMNOP----ftp://x")
            .unwrap_err()
            .contains("http")
    );
}

#[test]
fn totp_matches_rfc6238_sha1_vectors() {
    // RFC 6238 测试种子："12345678901234567890"
    let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    assert_eq!(totp_code(secret, 59_000, 8, 30).unwrap(), "94287082");
    assert_eq!(totp_code(secret, 59_000, 6, 30).unwrap(), "287082");
    assert_eq!(totp_remaining_ms(25_000, 30), 5_000);
}

#[test]
fn extracts_email_code_from_pickup_markup_variants() {
    assert_eq!(
        extract_email_code(r#"<meta name="verification-code" content="382910">"#).as_deref(),
        Some("382910")
    );
    assert_eq!(
        extract_email_code(r#"<meta content="771199" name="verification-code">"#).as_deref(),
        Some("771199")
    );
    assert_eq!(
        extract_email_code(r#"<div id="verification-code" data-code="491827">-</div>"#).as_deref(),
        Some("491827")
    );
    assert_eq!(
        extract_email_code(r#"<div id="verification-code">552211</div>"#).as_deref(),
        Some("552211")
    );
    assert_eq!(
        extract_email_code(r#"<div id="verification-code" data-code="">-</div>"#),
        None
    );
}

#[tokio::test]
async fn polls_pickup_http_endpoint_until_code_appears() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_server = Arc::clone(&hits);

    let server_task = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let count = hits_server.fetch_add(1, Ordering::SeqCst) + 1;
            let body = if count < 3 {
                r#"<meta name="verification-code" content="">"#
            } else {
                r#"<meta name="verification-code" content="204815">"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let client = reqwest::Client::new();
    let (_tx, mut cancel_rx) = watch::channel(false);
    let url = format!("http://{addr}/pickup");
    let code = fetch_email_code(
        &client,
        &url,
        Duration::from_secs(5),
        Duration::from_millis(30),
        &mut cancel_rx,
        || {},
    )
    .await
    .unwrap();
    server_task.await.unwrap();
    assert_eq!(code, "204815");
    assert_eq!(hits.load(Ordering::SeqCst), 3);

    let missing = fetch_email_code(
        &client,
        "",
        Duration::from_secs(1),
        Duration::from_millis(10),
        &mut cancel_rx,
        || {},
    )
    .await;
    assert!(missing.unwrap_err().contains("没有提供接码网址"));
}

#[test]
fn parses_batch_with_comments_duplicates_and_errors() {
    let text = [
        "# 注释行应跳过",
        "a@example.com----pass1----JBSWY3DPEHPK3PXP",
        "",
        "b@example.com----pass2----KRSXG5CTMVRXEZLU----https://mail.example/show/token/b@example.com",
        "A@example.com----pass1----JBSWY3DPEHPK3PXP",
        "bad line without separators",
    ]
    .join("\n");
    let batch = parse_batch(&text).unwrap();
    assert_eq!(batch.items.len(), 2);
    assert_eq!(batch.items[0].parsed.email, "a@example.com");
    assert_eq!(
        batch.items[1].parsed.pickup_url,
        "https://mail.example/show/token/b@example.com"
    );
    assert_eq!(batch.duplicates.len(), 1);
    assert_eq!(batch.duplicates[0].email, "A@example.com");
    assert_eq!(batch.errors.len(), 1);
    assert!(batch.errors[0].error.contains("格式"));
}

#[test]
fn classifies_auth_errors_and_updates_pickup_url() {
    assert_eq!(
        classify_auth_error("Your account has been deactivated").code,
        "banned"
    );
    assert_eq!(
        classify_auth_error("账号已被删除、封禁或停用（account_deactivated）：你没有账户，因为该账户已被删除或停用").code,
        "banned"
    );
    assert_eq!(classify_auth_error("账号已被封禁").code, "banned");
    assert_eq!(
        classify_auth_error("Incorrect email address or password").code,
        "auth_failed"
    );
    assert_eq!(classify_auth_error("2FA 验证码无效").code, "two_factor");
    // 通用「身份验证错误」不再误判为 2FA 失败
    assert_eq!(
        classify_auth_error("登录页面报错：身份验证错误").code,
        "page_error"
    );
    assert_eq!(
        classify_auth_error("OpenAI 触发频率限制：too_many_requests").code,
        "rate_limit"
    );
    assert_eq!(
        classify_auth_error("访问受限：unsupported_country").code,
        "access_denied"
    );
    assert_eq!(
        classify_auth_error("登录流程在未知页面停滞超时").code,
        "page_stalled"
    );
    assert_eq!(
        classify_auth_error_with_hint(Some("banned"), "任意文本").code,
        "banned"
    );
    assert_eq!(classify_auth_error("等待邮箱验证码超时").code, "email_code");
    assert_eq!(classify_auth_error("fetch failed").code, "network");
    assert_eq!(classify_auth_error("已取消").code, "cancelled");

    let base = "a@example.com----pass----JBSWY3DPEHPK3PXP";
    assert_eq!(
        with_pickup_url(base, "https://mail.example/show/token/a@example.com").unwrap(),
        format!("{base}----https://mail.example/show/token/a@example.com")
    );
    assert_eq!(
        with_pickup_url(
            &format!("{base}----https://old.example/x"),
            "https://new.example/y"
        )
        .unwrap(),
        format!("{base}----https://new.example/y")
    );
    assert!(with_pickup_url(base, "ftp://bad").is_err());
}

#[test]
fn encrypted_secrets_store_persists_credentials_backoff_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("auto-login.sqlite3");
    let key = [0x42u8; 32];
    let store = LoginSecretsStore::open(&db_path, key).unwrap();

    let first_cred = cred("a@example.com", None);
    let second_cred = cred("b@example.com", Some("https://mail.example/show/b"));
    store.upsert(&first_cred, 1_000).unwrap();
    store.upsert(&second_cred, 1_100).unwrap();

    // 验证磁盘数据库不含明文密码或 2FA 密钥
    let raw_bytes = std::fs::read(&db_path).unwrap();
    let raw_lossy = String::from_utf8_lossy(&raw_bytes);
    assert!(!raw_lossy.contains("JBSWY3DPEHPK3PXP"));
    assert!(!raw_lossy.contains("pass-13"));

    let rows = store.list().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().find(|r| r.email == "b@example.com").unwrap().has_pickup_url);
    assert_eq!(store.get("a@example.com").unwrap(), first_cred);

    let shot_a = dir.path().join("fail-a.png");
    std::fs::write(&shot_a, b"\x89PNG\r\n\x1a\nplaceholder-png-bytes").unwrap();
    store
        .record_failure(
            "a@example.com",
            "auth_failed",
            "bad password",
            Some(shot_a.to_str().unwrap()),
            2_000,
            60_000,
        )
        .unwrap();
    let failed = store
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.email == "a@example.com")
        .unwrap();
    assert_eq!(failed.fail_count, 1);
    assert_eq!(failed.error_code.as_deref(), Some("auth_failed"));
    assert_eq!(
        failed.last_screenshot_path.as_deref(),
        Some(shot_a.to_str().unwrap())
    );
    assert!(failed.next_attempt_at.unwrap() >= 62_000);

    assert!(store.record_success("a@example.com", Some("profile-1"), 3_000).unwrap());
    // 更新密钥、重启和邮箱大小写变化均不重置首次登录记录。
    store.upsert(&first_cred, 3_100).unwrap();
    let reopened = LoginSecretsStore::open(&db_path, key).unwrap();
    assert!(!reopened.record_success("A@example.com", Some("profile-1"), 3_200).unwrap());
    let ok = store
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.email == "a@example.com")
        .unwrap();
    assert_eq!(ok.fail_count, 0);
    assert_eq!(ok.profile_id.as_deref(), Some("profile-1"));
    assert!(ok.last_screenshot_path.is_none());

    store
        .record_failure(
            "b@example.com",
            "banned",
            "deactivated",
            None,
            4_000,
            60_000,
        )
        .unwrap();
    let banned = store
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.email == "b@example.com")
        .unwrap();
    assert!(!banned.enabled);

    store.set_enabled("b@example.com", true).unwrap();
    let reenabled = store
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.email == "b@example.com")
        .unwrap();
    assert!(reenabled.enabled);
    assert_eq!(reenabled.fail_count, 0);
    assert!(reenabled.error_code.is_none());

    // 校验设置范围和持久化
    assert!(validate_settings(AutoLoginSettings {
        concurrency: 0,
        ..AutoLoginSettings::default()
    })
    .is_err());
    assert!(validate_settings(AutoLoginSettings {
        cooldown_minutes: 1,
        ..AutoLoginSettings::default()
    })
    .is_err());
    let saved_settings = store
        .save_settings(&AutoLoginSettings {
            auto_reauth: false,
            concurrency: 3,
            cooldown_minutes: 15,
            retry_limit: 4,
            join_api_pool: false,
            remind_twofa_on_first_login: false,
        })
        .unwrap();
    assert_eq!(store.load_settings(), saved_settings);
    assert_eq!(reopened.load_settings(), saved_settings);
    let legacy: AutoLoginSettings = serde_json::from_str(r#"{"joinApiPool":false}"#).unwrap();
    assert!(legacy.remind_twofa_on_first_login && !legacy.join_api_pool);

    store.remove("a@example.com").unwrap();
    assert_eq!(store.list().unwrap().len(), 1);
}

#[tokio::test]
async fn oauth_broker_routes_concurrent_callbacks_by_state_and_exchanges_tokens() {
    let broker = OAuthBroker::start(
        &[0],
        None,
        OAuthEndpoints::default(),
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    let port = broker.port();

    let mut first = broker.create_session().unwrap();
    let mut second = broker.create_session().unwrap();
    assert!(first.auth_url.contains("chatgpt.com/codex/desktop-auth"));
    assert!(first.auth_url.contains("codex_streamlined_login%3Dtrue"));

    let (_tx, cancel_rx) = watch::channel(false);
    let mut rx1 = cancel_rx.clone();
    let mut rx2 = cancel_rx.clone();
    let state1 = first.state.clone();
    let state2 = second.state.clone();
    let t1 = tokio::spawn(async move { first.wait_for_code(&mut rx1).await });
    let t2 = tokio::spawn(async move { second.wait_for_code(&mut rx2).await });

    let client = reqwest::Client::new();
    let r2 = client
        .get(format!(
            "http://127.0.0.1:{port}/auth/callback?state={state2}&code=second-code"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status().as_u16(), 200);
    let r1 = client
        .get(format!(
            "http://127.0.0.1:{port}/auth/callback?state={state1}&code=first-code"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status().as_u16(), 200);
    let bad = client
        .get(format!(
            "http://127.0.0.1:{port}/auth/callback?state=unknown&code=x"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status().as_u16(), 400);

    assert_eq!(t1.await.unwrap().unwrap(), "first-code");
    assert_eq!(t2.await.unwrap().unwrap(), "second-code");
    broker.stop();

    // 校验本地 mock token endpoint 交换令牌并生成 Wishbox auth.json
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_addr = token_listener.local_addr().unwrap();
    let id_token = make_jwt(serde_json::json!({
        "email": "live@example.com",
        "chatgpt_plan_type": "plus",
        "exp": chrono::Utc::now().timestamp() + 3600
    }));
    let access_token = make_jwt(serde_json::json!({
        "https://api.openai.com/auth": {
            "chatgpt_account_id": "acct_live_1",
            "chatgpt_plan_type": "plus"
        },
        "exp": chrono::Utc::now().timestamp() + 3600
    }));
    let token_body = serde_json::json!({
        "id_token": id_token,
        "access_token": access_token,
        "refresh_token": "rt_live_1",
        "expires_in": 3600
    })
    .to_string();
    let token_server = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf).await;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{token_body}",
            token_body.len()
        );
        stream.write_all(resp.as_bytes()).await.unwrap();
    });

    let exchanged = exchange_code(
        &client,
        &format!("http://{token_addr}/oauth/token"),
        "auth-code",
        "verifier",
        "http://localhost:1455/auth/callback",
    )
    .await
    .unwrap();
    token_server.await.unwrap();
    assert_eq!(exchanged.email, "live@example.com");
    assert_eq!(exchanged.refresh_token.as_deref(), Some("rt_live_1"));

    // 验证直接写入 Wishbox 原生 AppStore，零 Cockpit Tools 依赖
    let auth_json = build_auth_json_from_tokens(&exchanged).unwrap();
    let mut store = AppStore::default();
    let key = [0x11u8; 32];
    let updated = crate::accounts::profiles::upsert_auth_profile_in_store(
        &mut store, auth_json, None, &key,
    )
    .unwrap();
    assert!(!updated);
    assert_eq!(store.profiles.len(), 1);
    assert_eq!(
        store.profiles[0].summary.email.as_deref(),
        Some("live@example.com")
    );
    assert_eq!(
        store.profiles[0].summary.account_id.as_deref(),
        Some("acct_live_1")
    );
    assert_eq!(store.profiles[0].summary.plan.as_deref(), Some("plus"));

    // 校验自定义无托管链接构建
    let custom_url = build_auth_url(
        "http://localhost:1455/auth/callback",
        "challenge",
        "state-xyz",
        &OAuthEndpoints {
            auth_endpoint: "http://127.0.0.1:9999/oauth/authorize".to_string(),
            token_endpoint: "http://127.0.0.1:9999/oauth/token".to_string(),
            hosted_auth: None,
            app_version: "26.820.60940".to_string(),
            stable_id: "stable-1".to_string(),
        },
    )
    .unwrap();
    assert!(custom_url.starts_with("http://127.0.0.1:9999/oauth/authorize?"));
    assert!(custom_url.contains("source_surface_stable_id=stable-1"));
}

struct MockHost {
    notices: Arc<Mutex<Vec<(String, String, String)>>>,
    saved_emails: Arc<Mutex<Vec<(String, bool)>>>,
    pending_events: Arc<Mutex<Vec<PendingEmailRequest>>>,
}

impl MockHost {
    fn new() -> Self {
        Self {
            notices: Arc::new(Mutex::new(Vec::new())),
            saved_emails: Arc::new(Mutex::new(Vec::new())),
            pending_events: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl AutoLoginHost for MockHost {
    fn proxy_settings(&self) -> ProxySettings {
        ProxySettings::default()
    }
    fn gateway_port(&self) -> Option<u16> {
        None
    }
    fn candidate_ports(&self) -> Vec<u16> {
        vec![0]
    }
    fn session_timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
    fn exchange_tokens(
        &self,
        _client: reqwest::Client,
        _token_endpoint: String,
        code: String,
        _verifier: String,
        _redirect_uri: String,
    ) -> Pin<Box<dyn Future<Output = Result<ExchangedTokens, String>> + Send>> {
        Box::pin(async move {
            let email = code
                .strip_prefix("code:")
                .unwrap_or("batch@example.com")
                .to_string();
            Ok(ExchangedTokens {
                id_token: make_jwt(serde_json::json!({ "email": email })),
                access_token: make_jwt(serde_json::json!({ "exp": 4_102_444_800i64 })),
                refresh_token: Some("rt_mock".to_string()),
                email,
            })
        })
    }
    fn save_exchanged_account(
        &self,
        tokens: ExchangedTokens,
        join_api_pool: bool,
        _reason: String,
    ) -> Pin<Box<dyn Future<Output = Result<AutoLoginAccountSummary, String>> + Send>> {
        let saved = Arc::clone(&self.saved_emails);
        Box::pin(async move {
            let mut saved = saved.lock().unwrap();
            let is_new_account = !saved
                .iter()
                .any(|(email, _)| email.eq_ignore_ascii_case(&tokens.email));
            saved.push((tokens.email.clone(), join_api_pool));
            Ok(AutoLoginAccountSummary {
                profile_id: format!("pid-{}", tokens.email),
                is_new_account,
                email: tokens.email,
                plan: "plus".to_string(),
                hourly_remaining: Some(100),
                weekly_remaining: Some(80),
                joined_api_pool: join_api_pool,
            })
        })
    }
    fn publish_state(&self, _state: AutoLoginState) {}
    fn notify_pending(&self, request: PendingEmailRequest) {
        self.pending_events.lock().unwrap().push(request);
    }
    fn notify_reauth_failure(&self, email: &str, error_code: &str, error: &str) {
        self.notices
            .lock()
            .unwrap()
            .push((email.to_string(), error_code.to_string(), error.to_string()));
    }
    fn close_all_windows(&self) {}
}

struct FnBrowser {
    handler: Arc<
        dyn Fn(
                BrowserRunRequest,
            ) -> Pin<Box<dyn Future<Output = Result<String, BrowserRunError>> + Send>>
            + Send
            + Sync,
    >,
}

impl LoginBrowserDriver for FnBrowser {
    fn run(
        &self,
        request: BrowserRunRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, BrowserRunError>> + Send>> {
        (self.handler)(request)
    }
}

fn extract_state_from_auth_url(auth_url: &str) -> String {
    let parsed = url::Url::parse(auth_url).unwrap();
    if let Some((_, authorize_url)) = parsed.query_pairs().find(|(k, _)| k == "authorize_url") {
        let inner = url::Url::parse(&authorize_url).unwrap();
        return inner
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap();
    }
    parsed
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap()
}

async fn wait_until<F>(mut predicate: F)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if predicate() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("等待条件超时");
}

#[test]
fn save_only_persists_valid_rows_without_starting_login() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto-login.sqlite3");
    let key = [0x28; 32];
    let store = LoginSecretsStore::open(&path, key).unwrap();
    let host = Arc::new(MockHost::new());
    let browser = Arc::new(FnBrowser {
        handler: Arc::new(|_| panic!("只保存信息不应启动登录窗口")),
    });
    let manager = AutoLoginManager::new(Arc::new(Mutex::new(store)), host.clone(), browser);

    assert!(manager.save_batch("# 空批次\n").is_err());
    assert!(manager.save_batch("invalid").is_err());
    assert!(manager.saved_list().unwrap().is_empty());

    let text = format!("# 注释\n{FIRST}\n\ninvalid----private-value\n{SECOND}\n{FIRST}");
    let result = manager.save_batch(&text).unwrap();
    assert_eq!((result.saved, result.queued), (2, 0));
    assert_eq!(result.duplicates.len(), 1);
    assert_eq!(result.errors.len(), 1);
    assert_eq!(result.errors[0].index, 3);
    assert!(!serde_json::to_string(&result).unwrap().contains("private-value"));
    let rows = manager.saved_list().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| !r.enabled && r.last_login_at.is_none()));
    let mut expired = sample_profile_view("demo.user@example.com");
    expired.usage.last_token_refresh_status = Some("relogin_required".to_string());
    assert_eq!(manager.scan_profiles(&[expired]), 0);
    assert!(manager.state().jobs.is_empty());
    assert!(host.saved_emails.lock().unwrap().is_empty());
    drop(manager);

    let bytes = std::fs::read(&path).unwrap();
    let raw = String::from_utf8_lossy(&bytes);
    assert!(!raw.contains("DemoPass-123") && !raw.contains("JBSWY3DPEHPK3PXP"));
    let reopened = LoginSecretsStore::open(&path, key).unwrap();
    assert_eq!(reopened.get("demo.user@example.com").unwrap(), FIRST);
    assert_eq!(reopened.get("demo.two@example.com").unwrap(), SECOND);
}

#[test]
fn save_only_updates_credentials_without_changing_reauth_policy() {
    let store = LoginSecretsStore::open_in_memory([0x29; 32]).unwrap();
    store.upsert(FIRST, 1_000).unwrap();
    store.upsert(SECOND, 1_000).unwrap();
    store.set_enabled("demo.two@example.com", false).unwrap();
    let updated = cred("DEMO.TWO@example.com", Some("https://mail.example/new"));
    let batch = parse_batch(&format!("{FIRST}\n{updated}")).unwrap();
    store.save_batch(&batch.items, 2_000).unwrap();
    let rows = store.list().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.created_at == 1_000 && r.updated_at == 2_000));
    assert!(rows.iter().any(|r| r.email == "demo.user@example.com" && r.enabled));
    assert!(rows.iter().any(|r| r.email == "demo.two@example.com" && !r.enabled && r.has_pickup_url));
    assert_eq!(store.get("demo.two@example.com").unwrap(), updated);
}

#[tokio::test]
async fn manager_runs_batch_with_configured_concurrency() {
    let secrets = Arc::new(Mutex::new(
        LoginSecretsStore::open_in_memory([0x22u8; 32]).unwrap(),
    ));
    let host = Arc::new(MockHost::new());
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let active_clone = Arc::clone(&active);
    let max_clone = Arc::clone(&max_active);

    let browser = Arc::new(FnBrowser {
        handler: Arc::new(move |req| {
            let active_ref = Arc::clone(&active_clone);
            let max_ref = Arc::clone(&max_clone);
            Box::pin(async move {
                let current = active_ref.fetch_add(1, Ordering::SeqCst) + 1;
                max_ref.fetch_max(current, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(50)).await;
                active_ref.fetch_sub(1, Ordering::SeqCst);
                let state = extract_state_from_auth_url(&req.auth_url);
                let port = req.broker.port();
                Ok(format!(
                    "http://localhost:{port}/auth/callback?state={state}&code=code:{}",
                    req.email
                ))
            })
        }),
    });

    let manager = AutoLoginManager::new(secrets, host.clone(), browser);
    let batch = [
        cred("a@example.com", None),
        cred("b@example.com", None),
        cred("c@example.com", None),
        cred("d@example.com", None),
    ]
    .join("\n");
    let res = manager.start_batch(&batch, true, Some(true)).unwrap();
    assert_eq!(res.queued, 4);
    assert_eq!(res.saved, 4);

    wait_until(|| {
        let st = manager.state();
        st.jobs.len() == 4 && st.jobs.iter().all(|j| j.status == "success")
    })
    .await;

    assert_eq!(max_active.load(Ordering::SeqCst), 2);
    assert_eq!(host.saved_emails.lock().unwrap().len(), 4);
    assert!(host.saved_emails.lock().unwrap().iter().all(|(_, joined)| *joined));
    assert_eq!(manager.saved_list().unwrap().len(), 4);
    assert!(manager.state().jobs.iter().all(|job| job.twofa_reminder));
    manager.shutdown();
}

/// 只在开启提醒后的首次成功展示提示，模拟宿主与浏览器，不访问线上账号。
#[tokio::test]
async fn twofa_reminder_only_on_first_success_per_account() {
    let store = LoginSecretsStore::open_in_memory([0x58; 32]).unwrap();
    let host = Arc::new(MockHost::new());
    let browser = Arc::new(FnBrowser {
        handler: Arc::new(|req| {
            Box::pin(async move {
                let state = extract_state_from_auth_url(&req.auth_url);
                Ok(format!(
                    "http://localhost:{}/auth/callback?state={state}&code=code:{}",
                    req.broker.port(),
                    req.email
                ))
            })
        }),
    });
    let manager = AutoLoginManager::new(Arc::new(Mutex::new(store)), host.clone(), browser);
    assert!(manager.state().settings.remind_twofa_on_first_login);
    manager
        .save_settings(AutoLoginSettingsPatch {
            remind_twofa_on_first_login: Some(false),
            ..Default::default()
        })
        .unwrap();
    manager.start_batch(FIRST, true, None).unwrap();
    wait_until(|| !manager.state().running).await;
    manager
        .save_settings(AutoLoginSettingsPatch {
            remind_twofa_on_first_login: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert!(!manager.state().jobs[0].twofa_reminder);
    manager.save_batch(SECOND).unwrap();
    manager.start_saved("demo.two@example.com", None).unwrap();
    wait_until(|| !manager.state().running).await;
    assert!(manager.state().jobs[0].twofa_reminder);

    // 即使 OAuth 账号被删除，历史成功的邮箱也不再提醒。
    host.saved_emails.lock().unwrap().clear();
    manager.start_batch(&format!("{FIRST}\n{SECOND}"), true, None).unwrap();
    wait_until(|| !manager.state().running).await;
    let no_save = cred("unsaved@example.com", None);
    for _ in 0..2 {
        manager.start_batch(&no_save, false, None).unwrap();
        wait_until(|| !manager.state().running).await;
    }
    assert_eq!(manager.saved_list().unwrap().len(), 2);
    let reauth = cred("reauth@example.com", None);
    manager.save_batch(&reauth).unwrap();
    manager.reauth("reauth@example.com").unwrap();
    wait_until(|| !manager.state().running).await;
    let jobs = manager.state().jobs;
    assert_eq!(jobs.len(), 7);
    assert!(jobs.iter().all(|job| job.status == "success"));
    let mut reminded: Vec<_> = jobs
        .iter()
        .filter(|job| job.twofa_reminder)
        .map(|job| job.email.as_str())
        .collect();
    reminded.sort();
    assert_eq!(reminded, ["demo.two@example.com", "unsaved@example.com"]);
    manager.shutdown();
}

#[tokio::test]
async fn manager_prompts_for_email_code_persists_pickup_url_and_resumes() {
    let secrets = Arc::new(Mutex::new(
        LoginSecretsStore::open_in_memory([0x33u8; 32]).unwrap(),
    ));
    secrets
        .lock()
        .unwrap()
        .upsert(&cred("need@example.com", None), 1_000)
        .unwrap();
    let host = Arc::new(MockHost::new());
    let received_answer = Arc::new(Mutex::new(None::<EmailCodeAnswer>));
    let answer_slot = Arc::clone(&received_answer);

    let browser = Arc::new(FnBrowser {
        handler: Arc::new(move |req| {
            let slot = Arc::clone(&answer_slot);
            Box::pin(async move {
                let answer = (req.callbacks.request_email_code)(EmailCodePrompt {
                    email: req.email.clone(),
                    has_pickup_url: false,
                    reason: "需要邮箱验证码".to_string(),
                })
                .await
                .map_err(BrowserRunError::from)?;
                if !answer.url.is_empty() {
                    (req.callbacks.on_pickup_url_update)(answer.url.clone());
                }
                *slot.lock().unwrap() = Some(answer);
                let state = extract_state_from_auth_url(&req.auth_url);
                let port = req.broker.port();
                Ok(format!(
                    "http://localhost:{port}/auth/callback?state={state}&code=code:{}",
                    req.email
                ))
            })
        }),
    });

    let manager = AutoLoginManager::new(Arc::clone(&secrets), host.clone(), browser);
    manager.start_saved("need@example.com", Some(false)).unwrap();

    wait_until(|| manager.state().pending.len() == 1).await;
    assert_eq!(host.pending_events.lock().unwrap().len(), 1);

    manager
        .provide_email_code(
            "need@example.com",
            Some("https://mail.example/pickup/need"),
            Some("123456"),
        )
        .unwrap();

    wait_until(|| {
        manager
            .state()
            .jobs
            .first()
            .is_some_and(|job| job.status == "success")
    })
    .await;

    let answer = received_answer.lock().unwrap().clone().unwrap();
    assert_eq!(answer.code, "123456");
    assert_eq!(answer.url, "https://mail.example/pickup/need");
    assert!(
        manager
            .saved_list()
            .unwrap()
            .iter()
            .find(|row| row.email == "need@example.com")
            .unwrap()
            .has_pickup_url
    );
    manager.shutdown();
}

#[tokio::test]
async fn manager_disables_banned_reauth_and_notifies() {
    let secrets = Arc::new(Mutex::new(
        LoginSecretsStore::open_in_memory([0x44u8; 32]).unwrap(),
    ));
    secrets
        .lock()
        .unwrap()
        .upsert(&cred("ban@example.com", None), 1_000)
        .unwrap();
    let host = Arc::new(MockHost::new());
    let browser = Arc::new(FnBrowser {
        handler: Arc::new(|_req| {
            Box::pin(async { Err(BrowserRunError::from("Your account has been deactivated")) })
        }),
    });

    let manager = AutoLoginManager::new(secrets, host.clone(), browser);
    manager.reauth("ban@example.com").unwrap();

    wait_until(|| {
        manager
            .state()
            .jobs
            .first()
            .is_some_and(|job| job.status == "failed")
    })
    .await;

    let job = manager.state().jobs.remove(0);
    assert_eq!(job.error_code.as_deref(), Some("banned"));
    assert!(!manager.saved_list().unwrap()[0].enabled);
    assert_eq!(host.notices.lock().unwrap().len(), 1);
    assert_eq!(host.notices.lock().unwrap()[0].1, "banned");
    manager.shutdown();
}

#[tokio::test]
async fn manager_scan_only_queues_real_auth_loss_and_honors_cooldown_and_grace() {
    let secrets = Arc::new(Mutex::new(
        LoginSecretsStore::open_in_memory([0x55u8; 32]).unwrap(),
    ));
    let now_ms = 10_000_000_000i64;
    {
        let store = secrets.lock().unwrap();
        for email in [
            "expired@example.com",
            "cool@example.com",
            "recent@example.com",
            "quota401@example.com",
            "disabled@example.com",
        ] {
            store.upsert(&cred(email, None), now_ms - 10_000_000).unwrap();
        }
        store
            .record_failure(
                "cool@example.com",
                "network",
                "timeout",
                None,
                now_ms - 10_000,
                30 * 60_000,
            )
            .unwrap();
        store
            .record_success("recent@example.com", Some("pid-recent"), now_ms - 60_000)
            .unwrap();
        store.set_enabled("disabled@example.com", false).unwrap();
    }

    let host = Arc::new(MockHost::new());
    // 浏览器挂起等待取消，确保已入队任务保持 active 状态便于断言去重
    let browser = Arc::new(FnBrowser {
        handler: Arc::new(|mut req| {
            Box::pin(async move {
                let _ = req.cancel_rx.changed().await;
                Err(BrowserRunError::new("已取消").with_hint("cancelled"))
            })
        }),
    });

    let manager = AutoLoginManager::new(secrets, host, browser);

    let mut expired = sample_profile_view("expired@example.com");
    expired.usage.last_token_refresh_status = Some("relogin_required".to_string());

    let mut cool = sample_profile_view("cool@example.com");
    cool.usage.last_token_refresh_status = Some("relogin_required".to_string());

    let mut recent = sample_profile_view("recent@example.com");
    recent.usage.last_token_refresh_status = Some("relogin_required".to_string());

    let mut disabled = sample_profile_view("disabled@example.com");
    disabled.usage.last_token_refresh_status = Some("relogin_required".to_string());

    // 额度查询 HTTP 401 不是授权丢失，不得触发自动重登循环
    let mut quota401 = sample_profile_view("quota401@example.com");
    quota401.usage.last_probe_status = Some("401".to_string());
    quota401.usage.last_error = Some("HTTP 401 Unauthorized".to_string());

    let healthy = sample_profile_view("healthy@example.com");

    let profiles = vec![expired, cool, recent, disabled, quota401, healthy];
    assert_eq!(manager.scan_profiles_at(&profiles, now_ms), 1);
    assert_eq!(manager.state().jobs[0].email, "expired@example.com");
    assert_eq!(manager.state().jobs[0].reason, "reauth");
    // 同一账号再次扫描不会重复入队
    assert_eq!(manager.scan_profiles_at(&profiles, now_ms), 0);

    // 关闭自动重授权开关后不再入队
    manager
        .save_settings(AutoLoginSettingsPatch {
            auto_reauth: Some(false),
            ..AutoLoginSettingsPatch::default()
        })
        .unwrap();
    assert_eq!(manager.scan_profiles_at(&profiles, now_ms + 7_200_000), 0);

    manager.shutdown();
}

#[test]
fn diagnostics_saves_prunes_and_blocks_path_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let shots_dir = dir.path().join("shots");
    let outside = dir.path().join("secret.png");
    let mut fake_png = b"\x89PNG\r\n\x1a\n".to_vec();
    fake_png.extend_from_slice(&[0x42u8; 128]);
    assert!(is_valid_png(&fake_png));
    std::fs::write(&outside, &fake_png).unwrap();

    let name = build_screenshot_filename("cliff.phalanx-8a@icloud.com", "banned");
    assert!(name.ends_with(".png"));
    assert!(name.contains("banned"));
    assert!(!name.contains("phalanx"));

    let mut saved_paths = Vec::new();
    for idx in 0..5 {
        let filename = format!("20261206-17000{idx}_cl-icloud.com_banned_00000{idx}.png");
        let path = save_png_with_retention(
            &shots_dir,
            &filename,
            &fake_png,
            3,
            Duration::from_secs(3600),
        )
        .unwrap();
        saved_paths.push(path);
        std::thread::sleep(Duration::from_millis(15));
    }

    let remaining_pngs: Vec<_> = std::fs::read_dir(&shots_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
        .collect();
    assert_eq!(remaining_pngs.len(), 3);
    assert_eq!(prune_screenshots_dir(&shots_dir, 3, Duration::from_secs(3600)).unwrap(), 0);

    let newest = saved_paths.last().unwrap();
    assert_eq!(
        resolve_safe_screenshot_path(&shots_dir, newest.to_str().unwrap()).unwrap(),
        std::fs::canonicalize(newest).unwrap()
    );
    assert!(resolve_safe_screenshot_path(&shots_dir, outside.to_str().unwrap()).is_err());
    assert!(resolve_safe_screenshot_path(&shots_dir, "/etc/passwd").is_err());
}

#[test]
fn secrets_store_migrates_legacy_schema_without_screenshot_column() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("legacy.sqlite3");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE auto_login_accounts (
                email TEXT PRIMARY KEY COLLATE NOCASE,
                value BLOB NOT NULL,
                profile_id TEXT,
                enabled INTEGER NOT NULL DEFAULT 1,
                has_pickup_url INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                last_login_at INTEGER,
                last_error TEXT,
                last_error_code TEXT,
                fail_count INTEGER NOT NULL DEFAULT 0,
                next_attempt_at INTEGER
            );
            "#,
        )
        .unwrap();
    }

    let store = LoginSecretsStore::open(&db_path, [0x77u8; 32]).unwrap();
    store.upsert(&cred("legacy@example.com", None), 1_000).unwrap();
    let shot = dir.path().join("legacy-fail.png");
    std::fs::write(&shot, b"\x89PNG\r\n\x1a\n1234567890").unwrap();
    store
        .record_failure(
            "legacy@example.com",
            "banned",
            "account_deactivated",
            Some(shot.to_str().unwrap()),
            2_000,
            60_000,
        )
        .unwrap();
    let rows = store.list().unwrap();
    assert_eq!(
        rows[0].last_screenshot_path.as_deref(),
        Some(shot.to_str().unwrap())
    );
    // 文件删除后，list 自动过滤掉失效截图路径
    std::fs::remove_file(&shot).unwrap();
    let rows_after_delete = store.list().unwrap();
    assert!(rows_after_delete[0].last_screenshot_path.is_none());
}

#[tokio::test]
async fn manager_propagates_failure_screenshot_and_diagnostic_summary() {
    let dir = tempfile::tempdir().unwrap();
    let shot = dir.path().join("deactivated.png");
    std::fs::write(&shot, b"\x89PNG\r\n\x1a\n0000000000000000").unwrap();
    let shot_str = shot.to_str().unwrap().to_string();

    let secrets = Arc::new(Mutex::new(
        LoginSecretsStore::open_in_memory([0x66u8; 32]).unwrap(),
    ));
    secrets
        .lock()
        .unwrap()
        .upsert(&cred("deact@example.com", None), 1_000)
        .unwrap();
    let host = Arc::new(MockHost::new());
    let shot_for_browser = shot_str.clone();
    let browser = Arc::new(FnBrowser {
        handler: Arc::new(move |_req| {
            let path = shot_for_browser.clone();
            Box::pin(async move {
                Err(BrowserRunError::new(
                    "账号已被删除、封禁或停用（account_deactivated）：你没有账户，因为该账户已被删除或停用",
                )
                .with_hint("banned")
                .with_screenshot(Some(path))
                .with_diagnostic(Some(
                    "error_code=account_deactivated · request_id=549c46f4-1700-48ee-870f-44afbe40f136"
                        .to_string(),
                )))
            })
        }),
    });

    let manager = AutoLoginManager::new(secrets, host, browser);
    manager.start_saved("deact@example.com", Some(true)).unwrap();

    wait_until(|| {
        manager
            .state()
            .jobs
            .first()
            .is_some_and(|job| job.status == "failed")
    })
    .await;

    let job = manager.state().jobs.remove(0);
    assert_eq!(job.error_code.as_deref(), Some("banned"));
    assert_eq!(job.screenshot_path.as_deref(), Some(shot_str.as_str()));
    assert!(job
        .diagnostic_summary
        .as_deref()
        .is_some_and(|s| s.contains("account_deactivated")));

    let saved = manager.saved_list().unwrap();
    assert!(!saved[0].enabled);
    assert_eq!(
        saved[0].last_screenshot_path.as_deref(),
        Some(shot_str.as_str())
    );
    manager.shutdown();
}

