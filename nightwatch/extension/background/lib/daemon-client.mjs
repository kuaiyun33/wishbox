/**
 * 守护脚本客户端（扩展侧）。
 *
 * 本地通道：扩展 → http://127.0.0.1:<port>，用 token 鉴权。
 * 目的是把扩展做不了的事交给本机脚本：
 *   - 写文件（失败截图、NDJSON 日志留档）
 *   - 发系统通知（macOS 横幅，仅靠 chrome.notifications 在后台可能不响）
 *   - 看门狗：扩展卡死时由脚本兜底并记录
 *
 * 设计原则：守护脚本不可达 ≠ 流程失败。所有调用都是 best-effort，
 * 失败只记日志，绝不阻断验证处理主流程。
 */

export function createDaemonClient({ getConfig, logger = null, fetchImpl = null, now = () => Date.now() } = {}) {
  const doFetch = fetchImpl || ((...a) => fetch(...a))
  let cachedToken = null

  const base = () => getConfig().daemon?.endpoint || ''
  const enabled = () => Boolean(getConfig().daemon?.enabled)

  async function resolveToken() {
    if (cachedToken) return cachedToken
    const cfg = getConfig()
    if (cfg.daemon?.token) {
      cachedToken = cfg.daemon.token
      return cachedToken
    }
    // 守护脚本首次启动会把 token 写到 /ping，仅本机 127.0.0.1 可达
    try {
      const res = await doFetch(`${cfg.daemon.endpoint}/ping`, { method: 'GET' })
      if (!res.ok) return null
      const json = await res.json()
      if (json?.token) {
        cachedToken = json.token
        return cachedToken
      }
    } catch {}
    return null
  }

  async function post(path, body, { timeoutMs = 8_000 } = {}) {
    if (!enabled()) return { ok: false, skipped: true, error: '守护脚本未启用' }
    const endpoint = base()
    if (!endpoint) return { ok: false, skipped: true, error: '未配置守护脚本地址' }
    const token = await resolveToken()
    if (!token) return { ok: false, error: '无法获取守护脚本 token' }
    const controller = new AbortController()
    const timer = setTimeout(() => controller.abort(), timeoutMs)
    try {
      const res = await doFetch(`${endpoint}${path}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Nightwatch-Token': token },
        body: JSON.stringify(body),
        signal: controller.signal,
      })
      const text = await res.text()
      let json = null
      try {
        json = JSON.parse(text)
      } catch {}
      if (!res.ok) {
        logger?.warn('daemon.fail', `守护脚本返回 ${res.status}`, { path, status: res.status, body: text.slice(0, 200) })
        return { ok: false, status: res.status, error: json?.error || text.slice(0, 200) }
      }
      logger?.debug('daemon.call', `守护脚本调用成功 ${path}`, { path })
      return { ok: true, json }
    } catch (e) {
      logger?.warn('daemon.fail', `守护脚本不可达：${e?.message || e}`, { path })
      return { ok: false, error: String(e?.message || e) }
    } finally {
      clearTimeout(timer)
    }
  }

  return {
    resolveToken,
    async ping() {
      if (!enabled()) return { ok: false, skipped: true }
      try {
        const res = await doFetch(`${base()}/ping`, { method: 'GET', signal: AbortSignal.timeout(3_000) })
        return { ok: res.ok, status: res.status, json: res.ok ? await res.json() : null }
      } catch (e) {
        return { ok: false, error: String(e?.message || e) }
      }
    },
    /** 落盘一张截图。dataBase64 不带 data: 前缀。 */
    async saveScreenshot({ dataBase64, taskId, step, label = 'capture', ext = 'png' }) {
      if (!dataBase64) return { ok: false, error: '没有截图数据' }
      const r = await post('/screenshot', {
        dataBase64,
        taskId,
        step,
        label,
        ext,
        at: now(),
      })
      if (r.ok) logger?.info('screenshot.saved', '失败截图已留档', { path: r.json?.path, label })
      return r
    },
    /** 追加结构化日志（NDJSON） */
    async appendLog(entries) {
      const list = Array.isArray(entries) ? entries : [entries]
      return post('/log', { entries: list, at: now() })
    },
    /** 发系统通知 */
    async notify({ title, message, level = 'info', sound = true }) {
      const r = await post('/notify', { title, message, level, sound })
      if (r.ok) logger?.info('notify.sent', '已发送系统通知', { title })
      return r
    },
    /** 报告任务状态，供守护脚本看门狗判断"是否该报警" */
    async reportState(state) {
      return post('/state', { state, at: now() })
    },
    /** 心跳：告诉守护脚本"我还活着"，防止看门狗误报 */
    async heartbeat(extra = {}) {
      return post('/heartbeat', { at: now(), ...extra }, { timeoutMs: 4_000 })
    },
  }
}
