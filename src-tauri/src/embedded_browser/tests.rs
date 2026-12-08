//! 全局共用内置原生浏览器与 CDP 桥接单元测试。

use std::path::Path;

use super::cdp_bridge::{encode_server_ws_frame, is_allowed_ws_origin};
use super::{
    data_store_identifier_for, decode_wry_eval_payload, guess_mime_from_path,
    normalize_js_expression, parse_allowed_url, window_label_for,
};

#[test]
fn data_store_identifier_is_deterministic_and_isolated_per_profile() {
    let a1 = data_store_identifier_for("doubao-media");
    let a2 = data_store_identifier_for("  DOUBAO-MEDIA ");
    let b = data_store_identifier_for("other-module");
    assert_eq!(a1, a2);
    assert_ne!(a1, b);
    // 校验 RFC 4122 UUID v4 位标记
    assert_eq!(a1[6] & 0xf0, 0x40);
    assert_eq!(a1[8] & 0xc0, 0x80);
}

#[test]
fn window_label_sanitizes_and_rejects_empty() {
    assert_eq!(
        window_label_for("doubao-media").expect("valid"),
        "wb-browser-doubao-media"
    );
    assert_eq!(
        window_label_for("My Tool/1").expect("valid"),
        "wb-browser-my-tool-1"
    );
    assert!(window_label_for("   ").is_err());
    assert!(window_label_for("---").is_err());
}

#[test]
fn url_and_ws_origin_validators_block_unsafe_inputs() {
    assert!(parse_allowed_url("https://www.doubao.com/chat/").is_ok());
    assert!(parse_allowed_url("http://127.0.0.1:8080/test").is_ok());
    assert!(parse_allowed_url("about:blank").is_ok());
    assert!(parse_allowed_url("file:///etc/passwd").is_err());
    assert!(parse_allowed_url("javascript:alert(1)").is_err());

    assert!(is_allowed_ws_origin(None));
    assert!(is_allowed_ws_origin(Some("")));
    assert!(is_allowed_ws_origin(Some("http://127.0.0.1:1438")));
    assert!(is_allowed_ws_origin(Some("http://localhost:3000")));
    assert!(!is_allowed_ws_origin(Some("https://evil.example.com")));
}

#[test]
fn js_expression_normalization_and_wry_payload_decoding_work() {
    assert_eq!(normalize_js_expression("  location.href ; ;  "), "location.href");
    assert_eq!(
        normalize_js_expression("(() => 1 + 2)();"),
        "(() => 1 + 2)()"
    );

    let single = decode_wry_eval_payload(r#"{"__wbStatus":"ok","value":42}"#).expect("single");
    assert_eq!(single["value"], 42);

    // wry 在 macOS 上对 JSON.stringify 字符串二次编码的场景
    let double =
        decode_wry_eval_payload(r#""{\"__wbStatus\":\"ok\",\"value\":\"hello\"}""#).expect("double");
    assert_eq!(double["value"], "hello");
    assert!(decode_wry_eval_payload("null").is_none());
}

#[test]
fn server_ws_frame_encoding_is_unmasked_across_lengths() {
    let small = encode_server_ws_frame(0x1, b"hi");
    assert_eq!(small[0], 0x81);
    assert_eq!(small[1], 2); // bit7 == 0 (unmasked)
    assert_eq!(&small[2..], b"hi");

    let med_payload = vec![b'a'; 300];
    let med = encode_server_ws_frame(0x1, &med_payload);
    assert_eq!(med[0], 0x81);
    assert_eq!(med[1], 126);
    assert_eq!(u16::from_be_bytes([med[2], med[3]]), 300);
    assert_eq!(med.len(), 4 + 300);

    assert_eq!(guess_mime_from_path(Path::new("ref.webp")), "image/webp");
    assert_eq!(guess_mime_from_path(Path::new("a.PNG")), "image/png");
    assert_eq!(guess_mime_from_path(Path::new("bgm.mp3")), "audio/mpeg");
}

/// 重现按钮高 32px、标题栏偏移 32px 时整次点击落在按钮外的问题。
#[cfg(target_os = "macos")]
#[test]
fn native_input_respects_content_origin_and_rejects_stale_viewport() {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let bounds = rect(0.0, 0.0, 1280.0, 786.0);
    let layout = rect(0.0, 32.0, 1280.0, 754.0);
    let point = super::native_mouse_view_point(bounds, layout, true, 777.0, 622.0, Some(754.0)).unwrap();
    assert_eq!(point, NSPoint::new(777.0, 654.0));
    assert!(super::native_mouse_view_point(bounds, layout, true, 777.0, 622.0, Some(828.0)).is_err());
    assert!(super::native_mouse_view_point(bounds, layout, true, 777.0, 755.0, Some(754.0)).is_err());
    // 普通无覆盖标题栏的视图，以及非翻转坐标系不叠加固定 32px。
    let content = rect(0.0, 0.0, 1280.0, 754.0);
    assert_eq!(super::native_mouse_view_point(content, content, true, 777.0, 622.0, None).unwrap(), NSPoint::new(777.0, 622.0));
    assert_eq!(super::native_mouse_view_point(content, content, false, 777.0, 622.0, None).unwrap(), NSPoint::new(777.0, 132.0));
}
