//! 隔离的 WKWebView 原生输入验收宿主，只运行本地测试页面，不加载业务账号或服务。

use super::{cdp_bridge, close_session, window_label_for};
use std::time::{Duration, Instant};
use tauri::{WebviewUrl, WebviewWindowBuilder};

/// 在主线程启动临时无痕窗口，由 Node 驱动真实 CDP 与跨域 frame 验收。
pub fn run_native_input_e2e() -> Result<(), String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    drop(listener);
    let server = tiny_http::Server::http(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let initial_url = format!("http://127.0.0.1:{}/", server.server_addr().to_ip().unwrap().port());
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let _ = request.respond(tiny_http::Response::from_string("<!doctype html><title>本地原生输入验收</title>"));
        }
    });
    let mut context = crate::app_context();
    context.config_mut().identifier = "app.wishbox.native-input-test".to_string();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default().setup(move |app| {
        // 测试直接创建无痕窗口；避免在首个导航提交前读取 wry URL（上游此时会 unwrap 空值）。
        WebviewWindowBuilder::new(app, window_label_for("native-input-e2e").map_err(std::io::Error::other)?, WebviewUrl::External(initial_url.parse()?))
            .title("原生输入回归测试").inner_size(1280.0, 786.0).visible(false).incognito(true)
            .initialization_script(super::INIT_BRIDGE_SCRIPT)
            .initialization_script_for_all_frames(include_str!("../../resources/doubao-media/nightwatch/injected/grid-probe.js"))
            .build()?;
        cdp_bridge::ensure_bridge(app.handle(), "native-input-e2e", port).map_err(std::io::Error::other)?;
        let handle = app.handle().clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../nightwatch/tests/native-input-e2e.mjs");
            let result = (|| -> Result<bool, String> {
                let mut child = std::process::Command::new("node").arg(script).arg(port.to_string()).spawn().map_err(|e| e.to_string())?;
                let deadline = Instant::now() + Duration::from_secs(90);
                loop {
                    if let Some(status) = child.try_wait().map_err(|e| e.to_string())? { return Ok(status.success()); }
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("原生输入验收超过 90 秒".to_string());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            })();
            let _ = close_session(&handle, "native-input-e2e");
            if let Err(error) = &result { eprintln!("{error}"); }
            handle.exit(if result == Ok(true) { 0 } else { 1 });
        });
        Ok(())
    }).build(context).map_err(|e| e.to_string())?;
    app.run(|_, _| {});
    Ok(())
}
