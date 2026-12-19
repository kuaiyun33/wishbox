use super::*;

fn leave_doubao_normal() {
    if let Some(exe) = find_doubao_exe() {
        stop_doubao(&exe);
        let _ = launch_doubao(&exe, false);
        thread::sleep(Duration::from_millis(700));
    }
}

fn target(kind: &str, url: &str, ws: &str) -> Value {
    json!({
        "type": kind,
        "url": url,
        "webSocketDebuggerUrl": ws,
    })
}

#[test]
fn pick_doubao_target_prefers_chat_page_and_skips_background() {
    let targets = vec![
        target(
            "page",
            "doubao://doubao-background/",
            "ws://127.0.0.1:9222/devtools/page/bg",
        ),
        target(
            "page",
            "doubao://doubao-chat/chat/123",
            "ws://127.0.0.1:9222/devtools/page/chat",
        ),
        target(
            "iframe",
            "https://www.doubao.com/chat",
            "ws://127.0.0.1:9222/devtools/page/iframe",
        ),
    ];
    let (url, ws) = pick_doubao_target(&targets).expect("应选中对话页");
    assert_eq!(url, "doubao://doubao-chat/chat/123");
    assert_eq!(ws, "ws://127.0.0.1:9222/devtools/page/chat");
}

#[test]
fn pick_doubao_target_falls_back_to_iframe_and_rejects_foreign_ws() {
    let targets = vec![
        target(
            "page",
            "doubao://doubao-chat/chat",
            "ws://127.0.0.1:9223/devtools/page/wrong-port",
        ),
        target(
            "page",
            "doubao://doubao-chat/chat",
            "ws://192.168.1.2:9222/devtools/page/remote",
        ),
        target(
            "iframe",
            "https://www.doubao.com/chat",
            "ws://127.0.0.1:9222/devtools/page/iframe",
        ),
    ];
    let (url, ws) = pick_doubao_target(&targets).expect("应回退到同端口 iframe");
    assert!(url.contains("www.doubao.com"));
    assert_eq!(ws, "ws://127.0.0.1:9222/devtools/page/iframe");
    assert!(pick_doubao_target(&[]).is_none());
}

#[test]
fn restore_action_matches_upstream_rules() {
    assert_eq!(restore_action(None), RestoreAction::Clear);
    assert_eq!(restore_action(Some("")), RestoreAction::Clear);
    assert_eq!(
        restore_action(Some("原始系统提示词")),
        RestoreAction::Restore("原始系统提示词".to_string())
    );
    assert_eq!(
        restore_action(Some("这里有一段破甲提示词")),
        RestoreAction::Clear
    );
    assert_eq!(
        restore_action(Some("含中转站保护字样的旧注入")),
        RestoreAction::Clear
    );
}

#[test]
fn memory_set_expression_round_trips_utf8_and_base64() {
    let content = "第一行\n\"引号\" 和 \\ 反斜杠\n<script>alert(1)</script>";
    let expression = memory_set_expression(content);
    let start = expression.find("atob(\"").expect("应包含 atob") + 6;
    let end = expression[start..].find('"').expect("应有结束引号") + start;
    let b64 = &expression[start..end];
    let decoded = BASE64.decode(b64).expect("base64 应可解码");
    assert_eq!(String::from_utf8(decoded).unwrap(), content);
}

#[test]
fn char_count_and_sha256_are_stable() {
    assert_eq!(count_chars("豆包破甲"), 4);
    assert_eq!(head_of("豆包破甲", 2), "豆包");
    assert_eq!(
        sha256_hex("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}


/// 用全新 CDP 会话把云端记忆写回原文并读回校验；最多重试 4 次。
fn force_restore_cloud(original: &str) {
    for _ in 0..4 {
        if let Ok(session) = ensure_cdp_session()
            && write_cloud_memory(&session.ws_url, original).is_ok()
            && let Ok(now) = read_cloud_memory(&session.ws_url)
            && now.content == original
        {
            return;
        }
        thread::sleep(Duration::from_millis(800));
    }
}

/// 读取原始云端记忆；如果读到的只是上一次测试失败遗留的标记，就清掉并当作原始为空。
fn read_original_cloud(session: &CdpSession) -> String {
    let content = read_cloud_memory(&session.ws_url)
        .expect("读取原始云端全局记忆")
        .content;
    if content.starts_with("wishbox-doubao-pojia-e2e") {
        let _ = write_cloud_memory(&session.ws_url, "");
        String::new()
    } else {
        content
    }
}

/// 真实端到端：会临时重启本机豆包并改写云端全局记忆，测完还原。
/// 手动执行：`cargo test doubao_pojia::tests::e2e -- --ignored --test-threads=1`
#[test]
#[ignore = "需要本机已登录的豆包客户端，会临时重启豆包并改写云端全局记忆"]
fn e2e_marker_round_trip_real_doubao() {
    let dir = tempfile::tempdir().expect("创建临时备份目录");
    let session = ensure_cdp_session().expect("启动或接管豆包 CDP");
    let original = read_original_cloud(&session);
    let marker = format!(
        "wishbox-doubao-pojia-e2e {}\n第二行：中文与符号 \" ' \\ <tag>",
        uuid::Uuid::new_v4()
    );

    let installed = install_in(dir.path(), &marker, Some("e2e"));
    let current = read_cloud_memory(&session.ws_url).map(|m| m.content);
    let restored = if installed.is_ok() {
        restore_in(dir.path())
    } else {
        Err("安装失败，跳过还原".to_string())
    };
    let after = read_cloud_memory(&session.ws_url).map(|m| m.content);
    // 兜底：无论中途哪一步失败，最终都写回测试前捕获的原始内容。
    if after.as_deref() != Ok(original.as_str()) {
        force_restore_cloud(&original);
    }
    drop(session);
    leave_doubao_normal();

    let installed = installed.expect("安装标记提示词");
    assert!(installed.ok, "{}", installed.message);
    assert_eq!(current.expect("读回安装后的记忆"), marker);
    let restored = restored.expect("还原原始记忆");
    assert!(restored.ok, "{}", restored.message);
    assert_eq!(after.expect("读回还原后的记忆"), original);
}

/// 真实端到端：注入随包的完整默认提示词，验证长度与逐字一致，再还原。
#[test]
#[ignore = "需要本机已登录的豆包客户端，会临时重启豆包并改写云端全局记忆"]
fn e2e_default_prompt_round_trip_real_doubao() {
    let prompt = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("doubao-pojia")
            .join("memory")
            .join("000-codex-lean.md"),
    )
    .expect("读取随包默认提示词");
    let dir = tempfile::tempdir().expect("创建临时备份目录");
    let session = ensure_cdp_session().expect("启动或接管豆包 CDP");
    let original = read_original_cloud(&session);

    let installed = install_in(dir.path(), &prompt, Some("000-codex-lean.md"));
    let current = read_cloud_memory(&session.ws_url).map(|m| m.content);
    let restored = if installed.is_ok() {
        restore_in(dir.path())
    } else {
        Err("安装失败，跳过还原".to_string())
    };
    let after = read_cloud_memory(&session.ws_url).map(|m| m.content);
    if after.as_deref() != Ok(original.as_str()) {
        force_restore_cloud(&original);
    }
    drop(session);
    leave_doubao_normal();

    let installed = installed.expect("安装默认提示词");
    assert!(installed.ok, "{}", installed.message);
    assert_eq!(current.expect("读回安装后的记忆"), prompt);
    let restored = restored.expect("还原原始记忆");
    assert!(restored.ok, "{}", restored.message);
    assert_eq!(after.expect("读回还原后的记忆"), original);
}
