//! 使用隔离无痕窗口验证原生坐标、跨域元素读取和提交回执。
fn main() {
    #[cfg(all(debug_assertions, target_os = "macos"))]
    if let Err(error) = wishbox_lib::run_native_input_e2e() {
        eprintln!("原生输入验收失败：{error}");
        std::process::exit(1);
    }
    #[cfg(not(all(debug_assertions, target_os = "macos")))]
    panic!("请在 macOS 上以 debug 构建运行原生输入验收");
}
