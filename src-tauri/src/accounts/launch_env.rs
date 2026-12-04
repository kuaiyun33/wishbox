use super::*;

#[cfg(windows)]
pub(crate) fn hidden_command<S: AsRef<OsStr>>(program: S) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

pub(crate) fn merge_loopback_no_proxy(existing: Option<&str>) -> String {
    let mut values = existing
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(String::from)
        .collect::<Vec<_>>();

    for required in LOOPBACK_NO_PROXY_VALUES {
        if !values
            .iter()
            .any(|value| value.eq_ignore_ascii_case(required))
        {
            values.push(required.to_string());
        }
    }

    values.join(",")
}

pub(crate) fn codex_launch_proxy_url(proxy: Option<&ProxySettings>) -> Option<String> {
    let proxy = proxy?;
    if !proxy.enabled {
        return None;
    }
    normalize_proxy_url(&proxy.url)
        .ok()
        .filter(|value| !value.is_empty())
}

pub(crate) fn chromium_proxy_url(proxy: Option<&ProxySettings>) -> Option<String> {
    codex_launch_proxy_url(proxy).map(|value| {
        value
            .strip_prefix("socks5h://")
            .map(|rest| format!("socks5://{rest}"))
            .unwrap_or(value)
    })
}

pub(crate) fn chromium_proxy_bypass_list() -> String {
    LOOPBACK_NO_PROXY_VALUES.join(";")
}

#[cfg(windows)]
pub(crate) fn powershell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(windows)]
pub(crate) fn windows_proxy_server_value(proxy: Option<&ProxySettings>) -> Option<String> {
    let proxy_url = codex_launch_proxy_url(proxy)?;
    let parsed = url::Url::parse(&proxy_url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port()?;
    let address = format!("{host}:{port}");
    match parsed.scheme().to_ascii_lowercase().as_str() {
        "socks5" | "socks5h" => Some(format!("socks={address}")),
        _ => Some(address),
    }
}

#[cfg(windows)]
pub(crate) fn windows_proxy_override_value() -> String {
    let mut values = LOOPBACK_NO_PROXY_VALUES
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    values.push("<local>".to_string());
    values.join(";")
}

pub(crate) fn apply_codex_desktop_launch_args(
    command: &mut Command,
    proxy: Option<&ProxySettings>,
) {
    if let Some(proxy_url) = chromium_proxy_url(proxy) {
        command
            .arg(format!("--proxy-server={proxy_url}"))
            .arg(format!(
                "--proxy-bypass-list={}",
                chromium_proxy_bypass_list()
            ));
    }
}

#[cfg(windows)]
pub(crate) fn enable_windows_system_proxy_temporarily(
    proxy: Option<&ProxySettings>,
    duration: Duration,
) -> Result<(), String> {
    let Some(proxy_server) = windows_proxy_server_value(proxy) else {
        return Ok(());
    };
    let proxy_override = windows_proxy_override_value();
    let ready_path = std::env::temp_dir().join(format!(
        "codex-switcher-system-proxy-{}.ready",
        Uuid::new_v4()
    ));
    let ready = ready_path.to_string_lossy().to_string();
    let seconds = duration.as_secs().max(5);
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
$notify = @'
using System;
using System.Runtime.InteropServices;
public static class NativeInternetOptions {{
  [DllImport("wininet.dll", SetLastError=true)]
  public static extern bool InternetSetOption(IntPtr hInternet, int dwOption, IntPtr lpBuffer, int dwBufferLength);
}}
'@
if (-not ('NativeInternetOptions' -as [type])) {{ Add-Type $notify }}
$props = Get-ItemProperty -Path $key
$hadEnable = $props.PSObject.Properties.Name -contains 'ProxyEnable'
$hadServer = $props.PSObject.Properties.Name -contains 'ProxyServer'
$hadOverride = $props.PSObject.Properties.Name -contains 'ProxyOverride'
$oldEnable = if ($hadEnable) {{ $props.ProxyEnable }} else {{ $null }}
$oldServer = if ($hadServer) {{ $props.ProxyServer }} else {{ $null }}
$oldOverride = if ($hadOverride) {{ $props.ProxyOverride }} else {{ $null }}
Set-ItemProperty -Path $key -Name ProxyEnable -Type DWord -Value 1
Set-ItemProperty -Path $key -Name ProxyServer -Type String -Value {proxy_server}
Set-ItemProperty -Path $key -Name ProxyOverride -Type String -Value {proxy_override}
[NativeInternetOptions]::InternetSetOption([IntPtr]::Zero, 39, [IntPtr]::Zero, 0) | Out-Null
[NativeInternetOptions]::InternetSetOption([IntPtr]::Zero, 37, [IntPtr]::Zero, 0) | Out-Null
New-Item -ItemType File -Path {ready} -Force | Out-Null
Start-Sleep -Seconds {seconds}
if ($hadEnable) {{ Set-ItemProperty -Path $key -Name ProxyEnable -Type DWord -Value $oldEnable }} else {{ Remove-ItemProperty -Path $key -Name ProxyEnable -ErrorAction SilentlyContinue }}
if ($hadServer) {{ Set-ItemProperty -Path $key -Name ProxyServer -Type String -Value $oldServer }} else {{ Remove-ItemProperty -Path $key -Name ProxyServer -ErrorAction SilentlyContinue }}
if ($hadOverride) {{ Set-ItemProperty -Path $key -Name ProxyOverride -Type String -Value $oldOverride }} else {{ Remove-ItemProperty -Path $key -Name ProxyOverride -ErrorAction SilentlyContinue }}
[NativeInternetOptions]::InternetSetOption([IntPtr]::Zero, 39, [IntPtr]::Zero, 0) | Out-Null
[NativeInternetOptions]::InternetSetOption([IntPtr]::Zero, 37, [IntPtr]::Zero, 0) | Out-Null
Remove-Item -Path {ready} -Force -ErrorAction SilentlyContinue
"#,
        proxy_server = powershell_single_quote(&proxy_server),
        proxy_override = powershell_single_quote(&proxy_override),
        ready = powershell_single_quote(&ready),
        seconds = seconds,
    );
    hidden_command("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .spawn()
        .map_err(|error| format!("无法临时启用系统代理: {error}"))?;

    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        if ready_path.exists() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

pub(crate) fn env_line_key(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let assignment = trimmed.strip_prefix("export ").unwrap_or(trimmed);
    assignment
        .split_once('=')
        .map(|(key, _)| key.trim().to_string())
        .filter(|key| !key.is_empty())
}

pub(crate) fn env_line_value(line: &str) -> Option<&str> {
    line.trim_start()
        .strip_prefix("export ")
        .unwrap_or_else(|| line.trim_start())
        .split_once('=')
        .map(|(_, value)| value.trim())
}

pub(crate) fn is_codex_proxy_env_key(key: &str) -> bool {
    CODEX_PROXY_ENV_KEYS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(key))
}

pub(crate) fn render_codex_proxy_env(content: &str, proxy: &ProxySettings) -> String {
    let existing_no_proxy = content.lines().find_map(|line| {
        env_line_key(line)
            .filter(|key| {
                key.eq_ignore_ascii_case("NO_PROXY") || key.eq_ignore_ascii_case("no_proxy")
            })
            .and_then(|_| env_line_value(line))
    });
    let no_proxy = merge_loopback_no_proxy(existing_no_proxy);
    let mut lines = content
        .lines()
        .filter(|line| {
            env_line_key(line)
                .map(|key| !is_codex_proxy_env_key(&key))
                .unwrap_or(true)
        })
        .map(String::from)
        .collect::<Vec<_>>();

    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    if !lines.is_empty() {
        lines.push(String::new());
    }
    lines
        .push("# Managed by CodexSwitcher. Used by Codex app-server without TUN mode.".to_string());
    if let Some(proxy_url) = codex_launch_proxy_url(Some(proxy)) {
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            lines.push(format!("{key}={proxy_url}"));
        }
    }
    lines.push(format!("NO_PROXY={no_proxy}"));
    lines.push(format!("no_proxy={no_proxy}"));
    format!("{}\n", lines.join("\n"))
}

pub(crate) fn sync_codex_proxy_env_file(
    codex_home: &Path,
    proxy: &ProxySettings,
) -> Result<(), String> {
    fs::create_dir_all(codex_home).map_err(display_err)?;
    let env_path = codex_home.join(".env");
    let content = fs::read_to_string(&env_path).unwrap_or_default();
    fs::write(&env_path, render_codex_proxy_env(&content, proxy)).map_err(display_err)
}

pub(crate) fn apply_codex_launch_env(command: &mut Command, proxy: Option<&ProxySettings>) {
    if let Some(proxy_url) = codex_launch_proxy_url(proxy) {
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            command.env(key, &proxy_url);
        }
    }
    let existing = std::env::var("NO_PROXY")
        .ok()
        .or_else(|| std::env::var("no_proxy").ok());
    let no_proxy = merge_loopback_no_proxy(existing.as_deref());
    command.env("NO_PROXY", &no_proxy);
    command.env("no_proxy", no_proxy);
}
