import { invoke } from "@tauri-apps/api/core";

/**
 * 前端写后端日志的命令名
 *
 * 对应后端 src-tauri/src/lib.rs `frontend_log(level: String, scope: String, message: String) -> Result<(), String>`
 * （后端 2ba7c91 新增，534b8f0 时在 lib.rs L64–71，并在 L380 注册进 generate_handler），
 * 写进 app.log 的一行是 `[frontend] [level] [scope] message`（src-tauri/src/applog.rs frontend_line）。
 *
 * 注：三个参数都是单词，JS 侧 camelCase 和 Rust 同名。后端不校验 level 的取值，任意字符串都收，
 * 只做转义并截断（level 32 字节、scope 128 字节、message 4KB，applog.rs L24–29）；这里在前端收窄成下面三种
 */
export const FRONTEND_LOG_COMMAND = "frontend_log";

/** 前端约定的级别；后端只当字符串原样写入 */
export type FrontendLogLevel = "error" | "warn" | "info";

/**
 * 把前端错误报给后端日志；任何失败都吞掉，只 console.error，绝不抛出
 *
 * @param level 级别
 * @param scope 来源，如 "snaptrans.overlay"
 * @param message 内容
 * @returns 永远 resolve
 */
export async function reportToBackendLog(level: FrontendLogLevel, scope: string, message: string): Promise<void> {
  try {
    await invoke<null>(FRONTEND_LOG_COMMAND, { level, scope, message });
  } catch (cause) {
    console.error("[backendLog] 上报后端日志失败", cause);
  }
}
