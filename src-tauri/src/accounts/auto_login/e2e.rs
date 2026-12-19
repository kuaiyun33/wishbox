//! 真实 macOS 无痕 WKWebView 端到端全链路验收入口（仅调试构建可见）。
//!
//! 必须在 macOS 主线程运行（通过 `cargo run --locked --manifest-path src-tauri/Cargo.toml --example auto_login_e2e`）。
//! 全程使用隔离临时目录与本地模拟 OAuth/接码服务，绝不触碰本机真实账号、钥匙串或 Cockpit Tools。

use super::broker::{ExchangedTokens, OAuthEndpoints};
use super::browser::{LoginBrowserDriver, TauriLoginBrowser, close_all_login_windows};
use super::core::totp_code;
use super::manager::{
    AutoLoginAccountSummary, AutoLoginHost, AutoLoginManager, AutoLoginState, PendingEmailRequest,
    build_auth_json_from_tokens,
};
use super::secrets::LoginSecretsStore;
use crate::accounts::{AppStore, ProxySettings};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_http::{Header, Method, Response, Server, StatusCode};

fn make_jwt(payload: serde_json::Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let body = URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
    format!("{header}.{body}.signature")
}

/// 在 macOS 主线程执行真实的 Tauri 无痕 WKWebView 五步自动登录端到端验收
pub fn run_e2e_acceptance() -> Result<(), String> {
    let temp_dir = std::env::temp_dir().join(format!(
        "wishbox-auto-login-e2e-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
    let db_path = temp_dir.join("auto-login.sqlite3");
    let store_path = temp_dir.join("store.json");
    let master_key = [0x7Au8; 32];
    let totp_secret = "JBSWY3DPEHPK3PXP";
    let expected_email = "e2e.real@example.test";
    let deactivated_email = "deactivated.e2e@example.test";
    let expected_password = "RealPass#2026";
    let expected_mail_code = "739204";

    #[derive(Default)]
    struct MockOAuthState {
        redirect_uri: String,
        oauth_state: String,
        code_challenge: String,
        current_email: String,
        steps_hit: Vec<String>,
        pickup_hits: usize,
        server_error: Option<String>,
    }

    let oauth_state = Arc::new(Mutex::new(MockOAuthState::default()));
    let server = Server::http(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let mock_port = server
        .server_addr()
        .to_ip()
        .ok_or_else(|| "无法读取模拟服务端口".to_string())?
        .port();
    let server_state = Arc::clone(&oauth_state);

    std::thread::spawn(move || {
        fn parse_form(body: &str) -> HashMap<String, String> {
            url::form_urlencoded::parse(body.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        }
        fn respond_html(req: tiny_http::Request, status: u16, body: &str) {
            let mut resp = Response::from_string(body).with_status_code(StatusCode(status));
            if let Ok(h) = Header::from_bytes("Content-Type", "text/html; charset=utf-8") {
                resp = resp.with_header(h);
            }
            let _ = req.respond(resp);
        }
        fn respond_redirect(req: tiny_http::Request, location: &str) {
            let mut resp = Response::from_string("").with_status_code(StatusCode(302));
            if let Ok(h) = Header::from_bytes("Location", location) {
                resp = resp.with_header(h);
            }
            let _ = req.respond(resp);
        }

        for mut request in server.incoming_requests() {
            let method = request.method().clone();
            let target = request.url().to_string();
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let parsed_url = url::Url::parse(&format!("http://127.0.0.1:{mock_port}{target}"))
                .unwrap_or_else(|_| url::Url::parse("http://127.0.0.1/").unwrap());
            let path = parsed_url.path().to_string();

            match (method, path.as_str()) {
                (Method::Get, "/oauth/authorize") => {
                    let mut st = server_state.lock().unwrap();
                    for (k, v) in parsed_url.query_pairs() {
                        match k.as_ref() {
                            "redirect_uri" => st.redirect_uri = v.into_owned(),
                            "state" => st.oauth_state = v.into_owned(),
                            "code_challenge" => st.code_challenge = v.into_owned(),
                            _ => {}
                        }
                    }
                    if st.steps_hit.is_empty() {
                        st.steps_hit.push("authorize".to_string());
                    }
                    println!("[E2E] GET /oauth/authorize -> 返回邮箱页");
                    respond_html(
                        request,
                        200,
                        r#"<!doctype html><title>Sign in - OpenAI</title>
                        <form method="POST" action="/step/email">
                          <h1>Welcome back</h1>
                          <input name="email" type="email" />
                          <button type="submit">Continue</button>
                        </form>"#,
                    );
                }
                (Method::Post, "/step/email") => {
                    let form = parse_form(&body);
                    let got = form.get("email").cloned().unwrap_or_default();
                    if got != expected_email && got != deactivated_email {
                        server_state.lock().unwrap().server_error =
                            Some(format!("邮箱不匹配: got={got:?} body={body:?}"));
                        respond_html(request, 400, "bad email");
                        continue;
                    }
                    {
                        let mut st = server_state.lock().unwrap();
                        st.current_email = got.clone();
                        if got == expected_email {
                            st.steps_hit.push("email".to_string());
                        }
                    }
                    println!("[E2E] POST /step/email 验证通过 ({got})");
                    respond_redirect(request, "/step/password");
                }
                (Method::Get, "/step/password") => {
                    respond_html(
                        request,
                        200,
                        r#"<!doctype html><title>Enter your password</title>
                        <form method="POST" action="/step/password">
                          <input name="current-password" type="password" />
                          <button type="submit">Continue</button>
                        </form>"#,
                    );
                }
                (Method::Post, "/step/password") => {
                    let form = parse_form(&body);
                    let got = form.get("current-password").cloned();
                    if got.as_deref() != Some(expected_password) {
                        server_state.lock().unwrap().server_error =
                            Some(format!("密码不匹配: got={got:?}"));
                        respond_html(request, 400, "bad password");
                        continue;
                    }
                    let is_deactivated = {
                        let mut st = server_state.lock().unwrap();
                        if st.current_email == expected_email {
                            st.steps_hit.push("password".to_string());
                        }
                        st.current_email == deactivated_email
                    };
                    println!("[E2E] POST /step/password 验证通过 (deactivated_case={is_deactivated})");
                    respond_redirect(request, "/mfa-challenge");
                }
                (Method::Get, "/mfa-challenge") => {
                    respond_html(
                        request,
                        200,
                        r#"<!doctype html><title>Authenticator 2FA</title>
                        <form method="POST" action="/mfa-challenge">
                          <p>Enter the 6-digit code from your authenticator app.</p>
                          <input name="code" type="text" />
                          <button type="submit" name="intent">Verify</button>
                        </form>"#,
                    );
                }
                (Method::Post, "/mfa-challenge") => {
                    let form = parse_form(&body);
                    let submitted = form.get("code").cloned().unwrap_or_default();
                    let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                    let valid_codes = [
                        totp_code(totp_secret, now_ms.saturating_sub(30_000), 6, 30).unwrap(),
                        totp_code(totp_secret, now_ms, 6, 30).unwrap(),
                        totp_code(totp_secret, now_ms + 30_000, 6, 30).unwrap(),
                    ];
                    if !valid_codes.contains(&submitted) {
                        server_state.lock().unwrap().server_error = Some(format!(
                            "提交的 TOTP {submitted} 不在有效窗口 {valid_codes:?} 内"
                        ));
                        respond_html(request, 400, "bad totp");
                        continue;
                    }
                    let is_deactivated = {
                        let mut st = server_state.lock().unwrap();
                        if st.current_email == expected_email {
                            st.steps_hit.push("totp".to_string());
                        }
                        st.current_email == deactivated_email
                    };
                    if is_deactivated {
                        println!("[E2E] POST /mfa-challenge -> 模拟停用账户身份验证错误页");
                        respond_redirect(request, "/error?error=account_deactivated");
                    } else {
                        println!("[E2E] Step 4/7: POST /mfa-challenge RFC 6238 TOTP 验证通过");
                        respond_redirect(request, "/step/email-code");
                    }
                }
                (Method::Get, "/error") => {
                    respond_html(
                        request,
                        200,
                        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><title>身份验证错误</title>
                        <style>body{font-family:-apple-system,sans-serif;display:flex;justify-content:center;padding:48px;background:#fff;color:#111}
                        .box{max-width:460px;text-align:center}.note{background:#efefef;border-radius:12px;padding:16px;margin:20px 0;color:#555}
                        .diag{background:#f7f7f7;border-radius:12px;padding:16px;text-align:left;font-family:monospace;margin-top:16px}
                        button{border:1px solid #ddd;border-radius:999px;padding:10px 28px;background:#fff;margin-top:12px}</style></head>
                        <body><main class="box">
                          <h1>身份验证错误</h1>
                          <div class="note">你没有账户，因为该账户已被删除或停用。如果你认为这是错误，请通过我们的帮助中心 help.openai.com 联系我们。</div>
                          <button type="button">重试</button>
                          <div class="diag">
                            <strong>诊断信息</strong>
                            <p>Auth login details<br/>request_id: 549c46f4-1700-48ee-870f-44afbe40f136<br/>error_code: account_deactivated</p>
                            <button type="button">复制诊断信息</button>
                          </div>
                        </main></body></html>"#,
                    );
                }
                (Method::Get, "/step/email-code") => {
                    respond_html(
                        request,
                        200,
                        r#"<!doctype html><title>Check your inbox</title>
                        <form method="POST" action="/step/email-code">
                          <p>We sent a one-time verification code to your email.</p>
                          <input name="code" type="text" />
                          <button type="submit">Continue</button>
                        </form>"#,
                    );
                }
                (Method::Get, "/pickup/e2e") => {
                    let mut st = server_state.lock().unwrap();
                    st.pickup_hits += 1;
                    let code_attr = if st.pickup_hits >= 2 {
                        expected_mail_code
                    } else {
                        ""
                    };
                    println!(
                        "[E2E] GET /pickup/e2e 第 {} 次轮询 (has_code={})",
                        st.pickup_hits,
                        !code_attr.is_empty()
                    );
                    respond_html(
                        request,
                        200,
                        &format!(r#"<meta name="verification-code" content="{code_attr}">"#),
                    );
                }
                (Method::Post, "/step/email-code") => {
                    let form = parse_form(&body);
                    let got = form.get("code").cloned();
                    if got.as_deref() != Some(expected_mail_code) {
                        server_state.lock().unwrap().server_error =
                            Some(format!("邮箱验证码不匹配: got={got:?}"));
                        respond_html(request, 400, "bad email code");
                        continue;
                    }
                    server_state
                        .lock()
                        .unwrap()
                        .steps_hit
                        .push("email-code".to_string());
                    println!("[E2E] Step 5/7: POST /step/email-code 接码验证通过");
                    respond_redirect(request, "/step/consent");
                }
                (Method::Get, "/step/consent") => {
                    respond_html(
                        request,
                        200,
                        r#"<!doctype html><title>Authorize Codex Desktop</title>
                        <form method="POST" action="/step/consent">
                          <p>Allow Codex Desktop to access your account?</p>
                          <button type="submit">Allow</button>
                        </form>"#,
                    );
                }
                (Method::Post, "/step/consent") => {
                    let mut st = server_state.lock().unwrap();
                    st.steps_hit.push("consent".to_string());
                    let location = format!(
                        "{}?code=mock_auth_code_e2e&state={}",
                        st.redirect_uri, st.oauth_state
                    );
                    println!("[E2E] Step 6/7: POST /step/consent -> 302 回调 {location}");
                    respond_redirect(request, &location);
                }
                (Method::Post, "/oauth/token") => {
                    let form = parse_form(&body);
                    let code = form.get("code").cloned();
                    let verifier = form.get("code_verifier").cloned().unwrap_or_default();
                    let computed_challenge =
                        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                    let mut st = server_state.lock().unwrap();
                    if code.as_deref() != Some("mock_auth_code_e2e")
                        || computed_challenge != st.code_challenge
                    {
                        st.server_error = Some("PKCE S256 或授权码校验失败".to_string());
                        respond_html(request, 400, r#"{"error":"invalid_grant"}"#);
                        continue;
                    }
                    st.steps_hit.push("token_exchange".to_string());
                    println!("[E2E] Step 7/7: POST /oauth/token PKCE S256 校验通过，签发令牌");
                    let id_token = make_jwt(serde_json::json!({
                        "email": expected_email,
                        "chatgpt_plan_type": "plus",
                        "exp": chrono::Utc::now().timestamp() + 7200
                    }));
                    let access_token = make_jwt(serde_json::json!({
                        "https://api.openai.com/auth": {
                            "chatgpt_account_id": "acct_e2e_wkwebview",
                            "chatgpt_plan_type": "plus"
                        },
                        "exp": chrono::Utc::now().timestamp() + 7200
                    }));
                    let json_body = serde_json::json!({
                        "id_token": id_token,
                        "access_token": access_token,
                        "refresh_token": "rt_e2e_wkwebview",
                        "expires_in": 7200
                    })
                    .to_string();
                    let mut resp =
                        Response::from_string(json_body).with_status_code(StatusCode(200));
                    if let Ok(h) = Header::from_bytes("Content-Type", "application/json") {
                        resp = resp.with_header(h);
                    }
                    let _ = request.respond(resp);
                }
                _ => respond_html(request, 404, "Not Found"),
            }
        }
    });

    struct LiveE2EHost {
        app: tauri::AppHandle,
        mock_port: u16,
        store: Arc<Mutex<AppStore>>,
        store_path: std::path::PathBuf,
        master_key: [u8; 32],
    }

    impl AutoLoginHost for LiveE2EHost {
        fn proxy_settings(&self) -> ProxySettings {
            ProxySettings::default()
        }
        fn gateway_port(&self) -> Option<u16> {
            None
        }
        fn candidate_ports(&self) -> Vec<u16> {
            vec![0]
        }
        fn oauth_endpoints(&self, stable_id: String) -> OAuthEndpoints {
            OAuthEndpoints {
                auth_endpoint: format!("http://127.0.0.1:{}/oauth/authorize", self.mock_port),
                token_endpoint: format!("http://127.0.0.1:{}/oauth/token", self.mock_port),
                hosted_auth: None,
                app_version: "26.820.60940".to_string(),
                stable_id,
            }
        }
        fn session_timeout(&self) -> Duration {
            Duration::from_secs(60)
        }
        fn save_exchanged_account(
            &self,
            tokens: ExchangedTokens,
            join_api_pool: bool,
            _reason: String,
        ) -> Pin<Box<dyn Future<Output = Result<AutoLoginAccountSummary, String>> + Send>> {
            let store_arc = Arc::clone(&self.store);
            let store_path = self.store_path.clone();
            let key = self.master_key;
            Box::pin(async move {
                let auth_json = build_auth_json_from_tokens(&tokens)?;
                let mut store = store_arc.lock().unwrap();
                let updated = crate::accounts::profiles::upsert_auth_profile_in_store(
                    &mut store, auth_json, None, &key,
                )?;
                let text = serde_json::to_string_pretty(&*store).map_err(|e| e.to_string())?;
                std::fs::write(&store_path, text).map_err(|e| e.to_string())?;
                let saved = store.profiles.last().unwrap().clone();
                Ok(AutoLoginAccountSummary {
                    profile_id: saved.id,
                    is_new_account: !updated,
                    email: saved.summary.email.unwrap_or(tokens.email),
                    plan: saved.summary.plan.unwrap_or_default(),
                    hourly_remaining: Some(100),
                    weekly_remaining: Some(100),
                    joined_api_pool: join_api_pool,
                })
            })
        }
        fn publish_state(&self, state: AutoLoginState) {
            if let Some(job) = state.jobs.last() {
                println!(
                    "[E2E][state] status={} phase={} message={}",
                    job.status, job.phase, job.message
                );
            }
        }
        fn notify_pending(&self, _request: PendingEmailRequest) {}
        fn notify_reauth_failure(&self, _email: &str, _error_code: &str, _error: &str) {}
        fn close_all_windows(&self) {
            close_all_login_windows(&self.app);
        }
    }

    let app_store = Arc::new(Mutex::new(AppStore::default()));
    let store_for_setup = Arc::clone(&app_store);
    let oauth_for_verify = Arc::clone(&oauth_state);
    let db_path_setup = db_path.clone();
    let store_path_setup = store_path.clone();
    let temp_dir_cleanup = temp_dir.clone();

    let app = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let secrets = Arc::new(Mutex::new(
                LoginSecretsStore::open(&db_path_setup, master_key).unwrap(),
            ));
            let host: Arc<dyn AutoLoginHost> = Arc::new(LiveE2EHost {
                app: handle.clone(),
                mock_port,
                store: Arc::clone(&store_for_setup),
                store_path: store_path_setup.clone(),
                master_key,
            });
            let browser: Arc<dyn LoginBrowserDriver> =
                Arc::new(TauriLoginBrowser::new(handle.clone()));
            let manager = AutoLoginManager::new(secrets, host, browser);
            let cred_line = format!(
                "{expected_email}----{expected_password}----{totp_secret}----http://127.0.0.1:{mock_port}/pickup/e2e"
            );
            let deactivated_cred_line = format!(
                "{deactivated_email}----{expected_password}----{totp_secret}"
            );

            tauri::async_runtime::spawn(async move {
                let mut created_screenshots: Vec<String> = Vec::new();
                let verify = async {
                    let batch = manager.start_batch(&cred_line, true, Some(true))?;
                    if batch.queued != 1 {
                        return Err(format!("预期入队 1 个账号，实际 {}", batch.queued));
                    }
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
                    let mut final_state: Option<AutoLoginState> = None;
                    while tokio::time::Instant::now() < deadline {
                        let st = manager.state();
                        if let Some(job) = st.jobs.first() {
                            if job.status == "success" || job.status == "failed" {
                                final_state = Some(st);
                                break;
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    let final_state =
                        final_state.ok_or_else(|| "真实 WKWebView 自动登录超时".to_string())?;
                    let job = final_state
                        .jobs
                        .first()
                        .ok_or_else(|| "缺少任务记录".to_string())?;
                    if job.status != "success" {
                        return Err(format!("任务未成功：{:?} {:?}", job.error, job.message));
                    }
                    let account = job
                        .account
                        .as_ref()
                        .ok_or_else(|| "缺少写入账号摘要".to_string())?;
                    if account.email != expected_email || account.plan != "plus" || !account.joined_api_pool {
                        return Err(format!("账号摘要不符：{account:?}"));
                    }
                    {
                        let st = oauth_for_verify.lock().unwrap();
                        if let Some(err) = &st.server_error {
                            return Err(format!("模拟服务端校验失败：{err}"));
                        }
                        let expected_steps = vec![
                            "authorize",
                            "email",
                            "password",
                            "totp",
                            "email-code",
                            "consent",
                            "token_exchange",
                        ];
                        if st.steps_hit != expected_steps {
                            return Err(format!(
                                "服务端执行步骤不符：got={:?} expected={expected_steps:?}",
                                st.steps_hit
                            ));
                        }
                        if st.pickup_hits < 2 {
                            return Err(format!("接码轮询次数不足：{}", st.pickup_hits));
                        }
                    }
                    {
                        let persisted = store_for_setup.lock().unwrap();
                        if persisted.profiles.len() != 1
                            || persisted.profiles[0].summary.email.as_deref() != Some(expected_email)
                            || persisted.profiles[0].summary.account_id.as_deref()
                                != Some("acct_e2e_wkwebview")
                        {
                            return Err("Wishbox 原生账号库写入内容校验失败".to_string());
                        }
                    }

                    // 场景 2：还原真实 account_deactivated 身份验证错误页，验证快速失败与 WKWebView 真实截图落盘
                    println!("[E2E] Scenario 2: 验证 account_deactivated 快速识别与失败现场截图");
                    let fail_started = tokio::time::Instant::now();
                    let fail_batch = manager.start_batch(&deactivated_cred_line, true, Some(false))?;
                    if fail_batch.queued != 1 {
                        return Err(format!("场景 2 预期入队 1 个账号，实际 {}", fail_batch.queued));
                    }
                    let fail_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                    let mut fail_job = None;
                    while tokio::time::Instant::now() < fail_deadline {
                        let st = manager.state();
                        if let Some(job) = st
                            .jobs
                            .iter()
                            .rev()
                            .find(|j| j.email == deactivated_email)
                        {
                            if job.status == "failed" || job.status == "success" {
                                fail_job = Some(job.clone());
                                break;
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    let fail_job = fail_job.ok_or_else(|| {
                        "场景 2 停用错误页未在 20s 内快速失败（仍在等待）".to_string()
                    })?;
                    println!(
                        "[E2E] Scenario 2 finished in {:?}: status={} code={:?} shot={:?}",
                        fail_started.elapsed(),
                        fail_job.status,
                        fail_job.error_code,
                        fail_job.screenshot_path
                    );
                    if fail_job.status != "failed" || fail_job.error_code.as_deref() != Some("banned") {
                        return Err(format!("场景 2 错误分类不符：{fail_job:?}"));
                    }
                    let diag = fail_job.diagnostic_summary.as_deref().unwrap_or("");
                    if !diag.contains("account_deactivated")
                        || !diag.contains("549c46f4-1700-48ee-870f-44afbe40f136")
                    {
                        return Err(format!("场景 2 缺少结构化诊断信息：{diag:?}"));
                    }
                    let shot_path = fail_job
                        .screenshot_path
                        .clone()
                        .ok_or_else(|| "场景 2 未保存失败现场截图".to_string())?;
                    created_screenshots.push(shot_path.clone());
                    let shot_bytes = std::fs::read(&shot_path)
                        .map_err(|e| format!("无法读取失败现场截图 {shot_path}：{e}"))?;
                    if !shot_bytes.starts_with(b"\x89PNG\r\n\x1a\n") || shot_bytes.len() < 2048 {
                        return Err(format!(
                            "场景 2 截图不是有效 PNG（bytes={}）",
                            shot_bytes.len()
                        ));
                    }
                    let saved_rows = manager.saved_list()?;
                    let deactivated_row = saved_rows
                        .iter()
                        .find(|row| row.email == deactivated_email)
                        .ok_or_else(|| "场景 2 缺少已存密钥串记录".to_string())?;
                    if deactivated_row.enabled {
                        return Err("场景 2 停用账号应自动置为停用状态".to_string());
                    }
                    if deactivated_row.last_screenshot_path.as_deref() != Some(shot_path.as_str()) {
                        return Err("场景 2 已存密钥串未记录失败截图路径".to_string());
                    }

                    manager.shutdown();
                    let raw_db = std::fs::read(&db_path_setup).map_err(|e| e.to_string())?;
                    let raw_db_text = String::from_utf8_lossy(&raw_db);
                    if raw_db_text.contains(expected_password) || raw_db_text.contains(totp_secret) {
                        return Err("SQLite 密钥库意外包含明文凭据".to_string());
                    }
                    let raw_store =
                        std::fs::read_to_string(&store_path_setup).map_err(|e| e.to_string())?;
                    if !raw_store.contains("AES-256-GCM") || raw_store.contains("rt_e2e_wkwebview") {
                        return Err("账号库加密封装校验失败".to_string());
                    }
                    Ok(())
                }
                .await;

                for shot in &created_screenshots {
                    let _ = std::fs::remove_file(shot);
                }
                let _ = std::fs::remove_dir_all(&temp_dir_cleanup);
                match verify {
                    Ok(()) => {
                        println!("[E2E] ALL 7 STEPS + ACCOUNT_DEACTIVATED FAST FAIL & REAL WKWEBVIEW PNG SCREENSHOT PASSED!");
                        handle.exit(0);
                    }
                    Err(err) => {
                        eprintln!("[E2E] FAILED: {err}");
                        handle.exit(1);
                    }
                }
            });
            Ok(())
        })
        .build(crate::app_context())
        .map_err(|e| format!("构建 Tauri 测试运行时失败：{e}"))?;

    app.run(|_, _| {});
    Ok(())
}
