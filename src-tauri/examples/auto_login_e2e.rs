//! 真实 macOS 无痕 WKWebView 自动登录端到端验收程序。

fn main() {
    #[cfg(debug_assertions)]
    {
        if let Err(error) = wishbox_lib::run_auto_login_e2e_acceptance() {
            eprintln!("E2E 验收失败：{error}");
            std::process::exit(1);
        }
    }
    #[cfg(not(debug_assertions))]
    {
        eprintln!("请使用默认 debug 模式运行 auto_login_e2e 验收程序");
        std::process::exit(1);
    }
}
