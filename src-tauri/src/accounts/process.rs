use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexLaunchKind {
    Desktop,
    Cli,
}

#[derive(Debug, Clone)]
pub(crate) struct CodexProcessInfo {
    pub(crate) pid: u32,
    pub(crate) executable_path: Option<PathBuf>,
    pub(crate) launch_kind: CodexLaunchKind,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CodexProcessSnapshot {
    pub(crate) processes: Vec<CodexProcessInfo>,
}

impl CodexProcessSnapshot {
    pub(crate) fn is_running(&self) -> bool {
        !self.processes.is_empty()
    }

    pub(crate) fn launch_kind(&self) -> Option<CodexLaunchKind> {
        self.processes.first().map(|process| process.launch_kind)
    }

    pub(crate) fn executable_path(&self) -> Option<&Path> {
        self.processes
            .iter()
            .find_map(|process| process.executable_path.as_deref())
    }
}

#[cfg(windows)]
pub(crate) fn detect_codex_launch_target(_codex_home: &Path) -> CodexProcessSnapshot {
    let desktop_paths = [
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|path| path.join("Programs\\Codex\\Codex.exe")),
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|path| path.join("Programs\\ChatGPT\\ChatGPT.exe")),
    ];
    if let Some(path) = desktop_paths
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
    {
        return CodexProcessSnapshot {
            processes: vec![CodexProcessInfo {
                pid: 0,
                executable_path: Some(path),
                launch_kind: CodexLaunchKind::Desktop,
            }],
        };
    }
    CodexProcessSnapshot {
        processes: vec![CodexProcessInfo {
            pid: 0,
            executable_path: None,
            launch_kind: CodexLaunchKind::Desktop,
        }],
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn detect_codex_launch_target(_codex_home: &Path) -> CodexProcessSnapshot {
    for path in [
        PathBuf::from("/Applications/Codex.app"),
        PathBuf::from("/Applications/ChatGPT.app"),
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Applications/Codex.app"))
            .unwrap_or_default(),
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Applications/ChatGPT.app"))
            .unwrap_or_default(),
    ] {
        if path.is_dir() {
            return CodexProcessSnapshot {
                processes: vec![CodexProcessInfo {
                    pid: 0,
                    executable_path: Some(path),
                    launch_kind: CodexLaunchKind::Desktop,
                }],
            };
        }
    }
    CodexProcessSnapshot {
        processes: vec![CodexProcessInfo {
            pid: 0,
            executable_path: None,
            launch_kind: CodexLaunchKind::Desktop,
        }],
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub(crate) fn detect_codex_launch_target(codex_home: &Path) -> CodexProcessSnapshot {
    for candidate in [
        PathBuf::from("/usr/bin/codex"),
        PathBuf::from("/usr/local/bin/codex"),
        codex_home.join("bin/codex"),
    ] {
        if candidate.is_file() {
            return CodexProcessSnapshot {
                processes: vec![CodexProcessInfo {
                    pid: 0,
                    executable_path: Some(candidate),
                    launch_kind: CodexLaunchKind::Cli,
                }],
            };
        }
    }
    CodexProcessSnapshot {
        processes: vec![CodexProcessInfo {
            pid: 0,
            executable_path: None,
            launch_kind: CodexLaunchKind::Cli,
        }],
    }
}

#[derive(Debug, Default)]
pub(crate) struct CodexRelaunchGuard {
    pub(crate) snapshot: Option<CodexProcessSnapshot>,
    pub(crate) proxy: Option<ProxySettings>,
}

impl CodexRelaunchGuard {
    pub(crate) fn arm(&mut self, snapshot: CodexProcessSnapshot, proxy: Option<ProxySettings>) {
        self.snapshot = Some(snapshot);
        self.proxy = proxy;
    }

    pub(crate) fn relaunch(&mut self) -> Result<(), String> {
        let Some(snapshot) = self.snapshot.take() else {
            return Ok(());
        };
        relaunch_codex_processes(&snapshot, self.proxy.as_ref())
    }
}

impl Drop for CodexRelaunchGuard {
    fn drop(&mut self) {
        if let Some(snapshot) = self.snapshot.take() {
            let _ = relaunch_codex_processes(&snapshot, self.proxy.as_ref());
        }
    }
}

pub(crate) fn current_executable_marker() -> String {
    std::env::current_exe()
        .ok()
        .map(|path| path.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub(crate) fn is_own_switcher_process(text: &str, current_exe: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if !current_exe.is_empty() && lower.contains(current_exe) {
        return true;
    }
    [
        "codexswitcher",
        "codex switcher",
        "codex-account-switcher",
        "codex_account_switcher",
        "local.codex.account-switcher",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

pub(crate) fn path_ends_with_client_binary(path: &str, binary: &str) -> bool {
    path.ends_with(&format!("/{binary}")) || path.ends_with(&format!("\\{binary}.exe"))
}

pub(crate) fn classify_codex_process(
    name: &str,
    executable_path: Option<&str>,
    command_line: &str,
    current_exe: &str,
) -> Option<CodexLaunchKind> {
    let path = executable_path.unwrap_or("");
    let combined = format!("{name}\n{path}\n{command_line}");
    if is_own_switcher_process(&combined, current_exe) {
        return None;
    }

    let name_lower = name.to_ascii_lowercase();
    let path_lower = path.to_ascii_lowercase();
    let command_lower = command_line.to_ascii_lowercase();
    let explicit_cli = command_lower.contains("@openai/codex")
        || command_lower.contains("@openai/chatgpt")
        || command_lower.contains("codex.js")
        || command_lower.contains("chatgpt.js")
        || command_lower.contains("/bin/codex")
        || command_lower.contains("/bin/chatgpt")
        || command_lower.contains("\\bin\\codex")
        || command_lower.contains("\\bin\\chatgpt")
        || path_lower.contains("node_modules")
        || path_lower.contains("@openai/codex")
        || path_lower.contains("@openai/chatgpt");
    let is_desktop_binary = path_lower.contains(".app/contents/macos/codex")
        || path_lower.contains(".app/contents/macos/chatgpt")
        || path_lower.contains("openai.codex")
        || path_lower.contains("openai.chatgpt")
        || (cfg!(windows)
            && (name_lower == "codex.exe" || name_lower == "chatgpt.exe")
            && !explicit_cli);
    let is_desktop_main = is_desktop_binary
        && !path_lower.contains("\\resources\\")
        && !path_lower.contains("/resources/")
        && !command_lower.contains("--type=")
        && !command_lower.contains("--utility-sub-type=");
    if is_desktop_main {
        return Some(CodexLaunchKind::Desktop);
    }
    if is_desktop_binary {
        return None;
    }

    let is_cli = explicit_cli
        || path_ends_with_client_binary(&path_lower, "codex")
        || path_ends_with_client_binary(&path_lower, "chatgpt")
        || command_lower.starts_with("codex ")
        || command_lower.starts_with("chatgpt ");
    is_cli.then_some(CodexLaunchKind::Cli)
}

#[cfg(windows)]
pub(crate) fn collect_codex_process_snapshot() -> CodexProcessSnapshot {
    let current_exe = current_executable_marker();
    let script = r#"Get-CimInstance Win32_Process |
Where-Object { $_.Name -match '(?i)(codex|chatgpt)' -or $_.ExecutablePath -match '(?i)(OpenAI\.(Codex|ChatGPT)|@openai[\\/](codex|chatgpt))' -or $_.CommandLine -match '(?i)(@openai[\\/](codex|chatgpt)|(codex|chatgpt)\.js|[\\/]bin[\\/](codex|chatgpt))' } |
Select-Object ProcessId,Name,ExecutablePath,CommandLine |
ConvertTo-Json -Compress"#;
    let output = hidden_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            let parsed = parse_windows_codex_process_json(
                String::from_utf8_lossy(&output.stdout).trim(),
                &current_exe,
            );
            if !parsed.processes.is_empty() {
                return parsed;
            }
        }
    }

    let output = hidden_command("wmic")
        .args([
            "process",
            "get",
            "ProcessId,Name,ExecutablePath,CommandLine",
            "/FORMAT:LIST",
        ])
        .output();
    let processes = output
        .ok()
        .map(|output| {
            codex_process_ids_from_wmic_output(
                &String::from_utf8_lossy(&output.stdout),
                &current_exe,
            )
        })
        .unwrap_or_default()
        .into_iter()
        .map(|pid| CodexProcessInfo {
            pid,
            executable_path: None,
            launch_kind: CodexLaunchKind::Cli,
        })
        .collect();
    CodexProcessSnapshot { processes }
}

#[cfg(windows)]
pub(crate) fn parse_windows_codex_process_json(
    output: &str,
    current_exe: &str,
) -> CodexProcessSnapshot {
    let Ok(value) = serde_json::from_str::<Value>(output) else {
        return CodexProcessSnapshot::default();
    };
    let values = match value {
        Value::Array(values) => values,
        value => vec![value],
    };
    let mut desktop = Vec::new();
    let mut cli = Vec::new();
    for value in values {
        let Some(pid) = value
            .get("ProcessId")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
        else {
            continue;
        };
        let name = value.get("Name").and_then(Value::as_str).unwrap_or("");
        let executable_path = value
            .get("ExecutablePath")
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty());
        let command_line = value
            .get("CommandLine")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(launch_kind) =
            classify_codex_process(name, executable_path, command_line, current_exe)
        else {
            continue;
        };
        let info = CodexProcessInfo {
            pid,
            executable_path: executable_path.map(PathBuf::from),
            launch_kind,
        };
        match launch_kind {
            CodexLaunchKind::Desktop => desktop.push(info),
            CodexLaunchKind::Cli => cli.push(info),
        }
    }
    CodexProcessSnapshot {
        processes: if desktop.is_empty() { cli } else { desktop },
    }
}

#[cfg(not(windows))]
pub(crate) fn collect_codex_process_snapshot() -> CodexProcessSnapshot {
    let current_exe = current_executable_marker();
    let output = Command::new("ps")
        .args(["-axww", "-o", "pid=,comm=,command="])
        .output();
    let mut desktop = Vec::new();
    let mut cli = Vec::new();
    for line in output
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
        .lines()
    {
        let mut parts = line.trim().splitn(3, char::is_whitespace);
        let Some(pid) = parts.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        let name = parts.next().unwrap_or("");
        let command_line = parts.next().unwrap_or("");
        let executable = command_line.split_whitespace().next();
        let Some(launch_kind) =
            classify_codex_process(name, executable, command_line, &current_exe)
        else {
            continue;
        };
        let info = CodexProcessInfo {
            pid,
            executable_path: executable.map(PathBuf::from),
            launch_kind,
        };
        match launch_kind {
            CodexLaunchKind::Desktop => desktop.push(info),
            CodexLaunchKind::Cli => cli.push(info),
        }
    }
    CodexProcessSnapshot {
        processes: if desktop.is_empty() { cli } else { desktop },
    }
}

pub(crate) fn is_codex_running() -> bool {
    collect_codex_process_snapshot().is_running()
}

#[cfg(not(windows))]
pub(crate) fn process_is_running(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub(crate) fn wait_for_processes_exit(pids: &[u32], timeout: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if pids.iter().all(|pid| !process_is_running(*pid)) {
            return true;
        }
        thread::sleep(Duration::from_millis(150));
    }
    pids.iter().all(|pid| !process_is_running(*pid))
}

#[cfg(windows)]
pub(crate) fn relaunch_official_cli(
    snapshot: &CodexProcessSnapshot,
    proxy: Option<&ProxySettings>,
) -> Result<(), String> {
    if let Some(path) = snapshot.executable_path().filter(|path| path.exists()) {
        let mut command = Command::new(path);
        apply_codex_launch_env(&mut command, proxy);
        command
            .spawn()
            .map_err(|error| format!("无法重新启动 {OFFICIAL_CLIENT_DISPLAY_NAME} CLI: {error}"))?;
        return Ok(());
    }
    let mut last_error = None;
    for command in ["codex", "chatgpt"] {
        let mut launch = hidden_command("cmd");
        apply_codex_launch_env(&mut launch, proxy);
        match launch.args(["/C", "start", "", command]).spawn() {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(format!("{command}: {error}")),
        }
    }
    Err(format!(
        "无法重新启动 {OFFICIAL_CLIENT_DISPLAY_NAME} CLI，请确认 codex 或 chatgpt 已安装并在 PATH 中{}",
        last_error
            .map(|error| format!(": {error}"))
            .unwrap_or_default()
    ))
}

#[cfg(not(windows))]
pub(crate) fn relaunch_official_cli(
    snapshot: &CodexProcessSnapshot,
    proxy: Option<&ProxySettings>,
) -> Result<(), String> {
    if let Some(path) = snapshot.executable_path().filter(|path| path.exists()) {
        let mut command = Command::new(path);
        apply_codex_launch_env(&mut command, proxy);
        command
            .spawn()
            .map_err(|error| format!("无法重新启动 {OFFICIAL_CLIENT_DISPLAY_NAME} CLI: {error}"))?;
        return Ok(());
    }
    let mut last_error = None;
    for command in ["codex", "chatgpt"] {
        let mut launch = Command::new(command);
        apply_codex_launch_env(&mut launch, proxy);
        match launch.spawn() {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(format!("{command}: {error}")),
        }
    }
    Err(format!(
        "无法重新启动 {OFFICIAL_CLIENT_DISPLAY_NAME} CLI，请确认 codex 或 chatgpt 已安装并在 PATH 中{}",
        last_error
            .map(|error| format!(": {error}"))
            .unwrap_or_default()
    ))
}

#[cfg(windows)]
pub(crate) fn terminate_codex_processes(snapshot: &CodexProcessSnapshot) -> Result<(), String> {
    for process in &snapshot.processes {
        hidden_command("taskkill")
            .args(["/PID", &process.pid.to_string(), "/T", "/F"])
            .spawn()
            .map_err(display_err)?;
    }
    thread::sleep(Duration::from_millis(1200));
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn terminate_codex_processes(snapshot: &CodexProcessSnapshot) -> Result<(), String> {
    let pids = snapshot
        .processes
        .iter()
        .map(|process| process.pid)
        .collect::<Vec<_>>();
    for pid in &pids {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
    }
    if wait_for_processes_exit(&pids, Duration::from_secs(3)) {
        return Ok(());
    }
    for pid in &pids {
        if process_is_running(*pid) {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
    }
    if wait_for_processes_exit(&pids, Duration::from_secs(5)) {
        Ok(())
    } else {
        Err("Codex 进程未能完全退出，请手动关闭后重试".to_string())
    }
}

#[cfg(windows)]
pub(crate) fn windows_codex_app_user_model_id() -> Option<String> {
    let script = r#"$entry = Get-StartApps |
Where-Object { $_.Name -match '(?i)^(Codex|ChatGPT)$' -or $_.AppID -match '(?i)OpenAI\.(Codex|ChatGPT)' } |
Select-Object -First 1
if ($entry) { Write-Output $entry.AppID }"#;
    let output = hidden_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(String::from)
}

#[cfg(windows)]
pub(crate) fn relaunch_codex_processes(
    snapshot: &CodexProcessSnapshot,
    proxy: Option<&ProxySettings>,
) -> Result<(), String> {
    match snapshot.launch_kind() {
        Some(CodexLaunchKind::Desktop) => {
            enable_windows_system_proxy_temporarily(proxy, Duration::from_secs(45))?;
            if let Some(path) = snapshot.executable_path().filter(|path| path.exists()) {
                let mut command = Command::new(path);
                apply_codex_launch_env(&mut command, proxy);
                apply_codex_desktop_launch_args(&mut command, proxy);
                match command.spawn() {
                    Ok(_) => return Ok(()),
                    Err(error) => {
                        let fallback_error =
                            format!("无法通过已捕获路径启动 Codex 桌面应用: {error}");
                        if let Some(app_id) = windows_codex_app_user_model_id() {
                            let mut command = Command::new("explorer.exe");
                            apply_codex_launch_env(&mut command, proxy);
                            command
                                .arg(format!("shell:AppsFolder\\{app_id}"))
                                .spawn()
                                .map_err(|error| {
                                    format!(
                                        "{fallback_error}；且无法通过 Windows 应用入口启动 Codex: {error}"
                                    )
                                })?;
                            return Ok(());
                        }
                        return Err(fallback_error);
                    }
                }
            }
            if let Some(app_id) = windows_codex_app_user_model_id() {
                let mut command = Command::new("explorer.exe");
                apply_codex_launch_env(&mut command, proxy);
                command
                    .arg(format!("shell:AppsFolder\\{app_id}"))
                    .spawn()
                    .map_err(|error| format!("无法通过 Windows 应用入口启动 Codex: {error}"))?;
                return Ok(());
            }
            Err("未找到 Codex 桌面应用启动入口".to_string())
        }
        Some(CodexLaunchKind::Cli) => relaunch_official_cli(snapshot, proxy),
        None => Ok(()),
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn relaunch_codex_processes(
    snapshot: &CodexProcessSnapshot,
    proxy: Option<&ProxySettings>,
) -> Result<(), String> {
    match snapshot.launch_kind() {
        Some(CodexLaunchKind::Desktop) => {
            let mut command = Command::new("open");
            apply_codex_launch_env(&mut command, proxy);
            command.args(["-a", "Codex"]);
            if chromium_proxy_url(proxy).is_some() {
                command.arg("--args");
            }
            apply_codex_desktop_launch_args(&mut command, proxy);
            let status = command.status().map_err(display_err)?;
            if status.success() {
                Ok(())
            } else {
                let mut command = Command::new("open");
                apply_codex_launch_env(&mut command, proxy);
                command.args(["-a", "ChatGPT"]);
                if chromium_proxy_url(proxy).is_some() {
                    command.arg("--args");
                }
                apply_codex_desktop_launch_args(&mut command, proxy);
                let status = command.status().map_err(display_err)?;
                if status.success() {
                    Ok(())
                } else {
                    Err("无法重新启动 Codex.app 或 ChatGPT.app".to_string())
                }
            }
        }
        Some(CodexLaunchKind::Cli) => relaunch_official_cli(snapshot, proxy),
        None => Ok(()),
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub(crate) fn relaunch_codex_processes(
    snapshot: &CodexProcessSnapshot,
    proxy: Option<&ProxySettings>,
) -> Result<(), String> {
    relaunch_official_cli(snapshot, proxy)
}

#[cfg(any(windows, test))]
pub(crate) fn codex_process_ids_from_wmic_output(output: &str, current_exe: &str) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut block = Vec::new();
    for line in output.lines() {
        if line.trim().is_empty() {
            if let Some(pid) = codex_process_id_from_wmic_block(&block.join("\n"), current_exe) {
                ids.push(pid);
            }
            block.clear();
        } else {
            block.push(line);
        }
    }
    if let Some(pid) = codex_process_id_from_wmic_block(&block.join("\n"), current_exe) {
        ids.push(pid);
    }
    ids
}

#[cfg(any(windows, test))]
pub(crate) fn codex_process_id_from_wmic_block(block: &str, current_exe: &str) -> Option<u32> {
    let pid = block.lines().find_map(|line| {
        line.strip_prefix("ProcessId=")
            .and_then(|value| value.trim().parse::<u32>().ok())
    })?;
    if looks_like_codex_process(block, current_exe) {
        Some(pid)
    } else {
        None
    }
}

#[cfg(any(windows, test))]
pub(crate) fn looks_like_codex_process(line: &str, current_exe: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if !(lower.contains("codex") || lower.contains("chatgpt")) {
        return false;
    }
    if !current_exe.is_empty() && lower.contains(current_exe) {
        return false;
    }
    let own_process_markers = [
        "codexswitcher",
        "codex switcher",
        "codex-account-switcher",
        "codex_account_switcher",
        "local.codex.account-switcher",
    ];
    if own_process_markers
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return false;
    }
    true
}
