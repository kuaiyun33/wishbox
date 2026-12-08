#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // 使用同一签名应用运行隔离原生输入验收，复用真实辅助功能授权。
    #[cfg(all(debug_assertions, target_os = "macos"))]
    if std::env::args().any(|arg| arg == "--native-input-e2e") {
        if let Err(error) = wishbox_lib::run_native_input_e2e() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    wishbox_lib::run();
}
