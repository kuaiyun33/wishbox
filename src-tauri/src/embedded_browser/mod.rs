//! 随心百宝 · 全局共用内置原生浏览器模块（基于 Tauri v2 `WebviewWindow` / macOS `WKWebView`）。
//!
//! 特点与设计原则：
//! - **0 MB 额外体积**：直接复用 macOS 系统 WebKit，无需下载或随包打包 Chromium。
//! - **零 Dock 冲突**：窗口归属随心百宝自身进程，后台隐藏时绝不占用系统 Chrome/Edge 图标或菜单栏。
//! - **独立持久化隔离**：macOS 14+ 按逻辑 `profile_id` 派生确定性 16 字节 `data_store_identifier`，
//!   Cookie / LocalStorage / IndexedDB 持久落盘且不同业务模块互不串号；也支持 `persistent = false` 无痕模式。
//! - **无缝显隐切换**：登录/签到直接 `show()` 弹出应用内窗口，完成后 `hide()` 缩回后台，无需重启浏览器或重连 Cookie。
//! - **可选 CDP 兼容桥接**（见 [`cdp_bridge`]）：为 Node / Python / MCP 脚本提供 `127.0.0.1:<port>`
//!   标准 HTTP `/json/version`、`/json/list` 与 WebSocket JSON-RPC 接口。

pub(crate) mod cdp_bridge;
pub(crate) mod commands;
#[cfg(all(debug_assertions, target_os = "macos"))]
pub(crate) mod native_input_e2e;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::utils::config::BackgroundThrottlingPolicy;
use tauri::webview::{Cookie, NewWindowResponse};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent};
use url::Url;

/// 所有共用内置浏览器窗口的 label 前缀。
pub(crate) const WINDOW_PREFIX: &str = "wb-browser-";
/// 默认模拟真实 macOS Safari 18.4 UA（与底层 WKWebView 引擎完全匹配，避免指纹冲突）。
pub(crate) const DEFAULT_SAFARI_UA: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.4 Safari/605.1.15";
/// 单会话 WebKit HTTP 磁盘缓存软上限（150 MiB，超出后仅清 Disk/Memory/Fetch 缓存，保留登录 Cookie 与本地存储）。
pub(crate) const DEFAULT_HTTP_CACHE_MAX_BYTES: u64 = 150 * 1024 * 1024;
/// 状态变更事件名。
pub(crate) const EVENT_UPDATED: &str = "embedded-browser://updated";
/// `DOM.setFileInputFiles` 单文件最大读取上限（50 MB，避免异常大文件撑爆 WebView 内存）。
pub(crate) const MAX_UPLOAD_FILE_BYTES: u64 = 50 * 1024 * 1024;

static EVAL_SEQ: AtomicU64 = AtomicU64::new(1);
static SESSIONS: OnceLock<Mutex<HashMap<String, SessionMeta>>> = OnceLock::new();

/// 注入到内置浏览器每个页面的轻量桥接脚本（仅暴露辅助方法，不影响正常页面渲染）。
const INIT_BRIDGE_SCRIPT: &str = r#"
(() => {
  if (window.__wbBridge) return;

  const nodeToId = new WeakMap();
  const idToNode = new Map();
  const MAX_TRACKED_NODES = 4096;
  const nodeRegistry = typeof FinalizationRegistry === 'function'
    ? new FinalizationRegistry((id) => {
        const ref = idToNode.get(id);
        if (ref && ref.deref() === undefined) idToNode.delete(id);
      })
    : null;
  let nextNodeId = 2; // 1 保留给 #document
  const pruneNodeMap = () => {
    if (idToNode.size <= MAX_TRACKED_NODES) return;
    for (const [k, ref] of idToNode) {
      if (ref.deref() === undefined) idToNode.delete(k);
      if (idToNode.size <= MAX_TRACKED_NODES) return;
    }
    while (idToNode.size > MAX_TRACKED_NODES) {
      const oldest = idToNode.keys().next().value;
      if (oldest === undefined) break;
      idToNode.delete(oldest);
    }
  };
  const getNodeId = (el) => {
    if (!el) return 0;
    if (el === document) return 1;
    let id = nodeToId.get(el);
    if (id) {
      const existing = idToNode.get(id);
      if (existing && existing.deref() === el) return id;
    }
    id = nextNodeId++;
    nodeToId.set(el, id);
    if (typeof WeakRef === 'function') {
      idToNode.set(id, new WeakRef(el));
      if (nodeRegistry) nodeRegistry.register(el, id);
      pruneNodeMap();
    } else {
      idToNode.set(id, { deref: () => el });
      if (idToNode.size > MAX_TRACKED_NODES) {
        const oldest = idToNode.keys().next().value;
        if (oldest !== undefined) idToNode.delete(oldest);
      }
    }
    return id;
  };
  const getNodeById = (id) => {
    if (id === 1) return document;
    const key = Number(id);
    const ref = idToNode.get(key);
    if (!ref) return null;
    const el = ref.deref();
    if (!el) {
      idToNode.delete(key);
      return null;
    }
    return el;
  };

  // 可选焦点模拟：后台隐藏时仍让页面认为处于激活状态，避免编辑器/动画暂停
  let focusEmulated = false;
  const origHasFocus = typeof document.hasFocus === 'function' ? document.hasFocus.bind(document) : () => true;
  try {
    document.hasFocus = function() {
      return focusEmulated ? true : origHasFocus();
    };
  } catch {}

  // 被动网络响应环形缓冲（仅在 Network.enable 打开后记录，平时零开销）
  let netEnabled = false;
  let netReqSeq = 1;
  const netQueue = [];
  const pushNetEvent = (url, status, mime, size) => {
    if (!netEnabled || !url || typeof url !== 'string') return;
    if (!url.startsWith('http://') && !url.startsWith('https://')) return;
    const requestId = 'wb_req_' + (netReqSeq++);
    netQueue.push({
      requestId,
      url,
      status: Number(status || 200),
      mimeType: String(mime || '').split(';')[0].trim().toLowerCase(),
      encodedDataLength: Number(size || 0),
    });
    if (netQueue.length > 256) netQueue.splice(0, netQueue.length - 256);
  };

  if (typeof window.fetch === 'function') {
    const origFetch = window.fetch.bind(window);
    window.fetch = function(...args) {
      return origFetch(...args).then((resp) => {
        try {
          if (netEnabled && resp) {
            const ct = resp.headers?.get?.('content-type') || '';
            const cl = Number(resp.headers?.get?.('content-length') || 0);
            pushNetEvent(resp.url || String(args[0]?.url || args[0] || ''), resp.status, ct, cl);
          }
        } catch {}
        return resp;
      });
    };
  }

  if (typeof window.XMLHttpRequest === 'function') {
    const origOpen = XMLHttpRequest.prototype.open;
    const origSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function(method, url, ...rest) {
      this.__wbUrl = String(url || '');
      return origOpen.call(this, method, url, ...rest);
    };
    XMLHttpRequest.prototype.send = function(...args) {
      if (netEnabled) {
        this.addEventListener('loadend', () => {
          try {
            const ct = this.getResponseHeader('content-type') || '';
            const cl = Number(this.getResponseHeader('content-length') || 0);
            pushNetEvent(this.responseURL || this.__wbUrl || '', this.status, ct, cl);
          } catch {}
        }, { once: true });
      }
      return origSend.apply(this, args);
    };
  }

  if (typeof PerformanceObserver === 'function') {
    try {
      const po = new PerformanceObserver((list) => {
        if (!netEnabled) return;
        for (const entry of list.getEntries()) {
          if (entry && entry.name) {
            pushNetEvent(entry.name, entry.responseStatus || 200, entry.contentType || '', entry.encodedBodySize || entry.transferSize || 0);
          }
        }
      });
      po.observe({ type: 'resource', buffered: false });
    } catch {}
  }

  // 后台静音同步：隐藏模式下自动静音页面内 audio/video，切回前台恢复
  let hiddenMuted = false;
  let muteScanTimer = null;
  const muteMediaEl = (el) => {
    if (!el.__wbOrigMutedSaved) {
      el.__wbOrigMuted = Boolean(el.muted);
      el.__wbOrigMutedSaved = true;
    }
    if (!el.muted) el.muted = true;
  };
  const applyMediaMute = () => {
    muteScanTimer = null;
    if (!hiddenMuted) return;
    try {
      for (const el of document.querySelectorAll('audio,video')) {
        muteMediaEl(el);
      }
    } catch {}
  };
  const scheduleMediaMute = () => {
    if (!hiddenMuted || muteScanTimer !== null) return;
    muteScanTimer = setTimeout(applyMediaMute, 120);
  };
  const setHiddenMuted = (flag) => {
    hiddenMuted = Boolean(flag);
    if (!hiddenMuted && muteScanTimer !== null) {
      clearTimeout(muteScanTimer);
      muteScanTimer = null;
    }
    try {
      for (const el of document.querySelectorAll('audio,video')) {
        if (hiddenMuted) {
          muteMediaEl(el);
        } else if (el.__wbOrigMutedSaved) {
          el.muted = Boolean(el.__wbOrigMuted);
          delete el.__wbOrigMutedSaved;
        }
      }
    } catch {}
  };
  if (typeof MutationObserver === 'function') {
    const startObserve = () => {
      if (!document.documentElement) return;
      new MutationObserver((records) => {
        if (!hiddenMuted) return;
        let needScan = false;
        for (const rec of records) {
          for (const node of rec.addedNodes) {
            if (!node || node.nodeType !== 1) continue;
            const tag = node.tagName;
            if (tag === 'AUDIO' || tag === 'VIDEO') {
              muteMediaEl(node);
            } else if (node.childElementCount > 0) {
              needScan = true;
            }
          }
          if (needScan) break;
        }
        if (needScan) scheduleMediaMute();
      }).observe(document.documentElement, { childList: true, subtree: true });
    };
    if (document.documentElement) startObserve();
    else window.addEventListener('DOMContentLoaded', startObserve, { once: true });
  }

  const decodeBase64Bytes = (b64) => {
    const bin = atob(b64);
    const len = bin.length;
    const out = new Uint8Array(len);
    for (let i = 0; i < len; i++) out[i] = bin.charCodeAt(i);
    return out;
  };

  let lastMouseTargetRef = null;
  const getLastMouseTarget = () => {
    if (!lastMouseTargetRef) return null;
    const el = lastMouseTargetRef.deref();
    if (!el || !el.isConnected) {
      lastMouseTargetRef = null;
      return null;
    }
    return el;
  };
  const setLastMouseTarget = (el) => {
    lastMouseTargetRef = el
      ? (typeof WeakRef === 'function' ? new WeakRef(el) : { deref: () => el })
      : null;
  };

  const assignFilesToInput = (nodeId, files) => {
    const el = getNodeById(nodeId);
    if (!el || el.tagName !== 'INPUT' || String(el.type || '').toLowerCase() !== 'file') {
      throw new Error('目标节点不是有效的文件上传控件');
    }
    const dt = new DataTransfer();
    for (const file of files) dt.items.add(file);
    const prevTracker = el._valueTracker;
    try {
      const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'files');
      if (desc && typeof desc.set === 'function') desc.set.call(el, dt.files);
      else el.files = dt.files;
    } catch {
      el.files = dt.files;
    }
    if (prevTracker && typeof prevTracker.setValue === 'function') {
      try { prevTracker.setValue(''); } catch {}
    }
    el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
    return { count: dt.files.length };
  };

  window.__wbPending = window.__wbPending || {};
  window.__wbBridge = {
    setFocusEmulated(enabled) {
      focusEmulated = Boolean(enabled);
      return true;
    },
    setHiddenMuted,
    setNetEnabled(enabled) {
      netEnabled = Boolean(enabled);
      if (!netEnabled) netQueue.length = 0;
      return true;
    },
    drainNetEvents() {
      if (!netQueue.length) return [];
      return netQueue.splice(0, netQueue.length);
    },
    querySelectorAll(rootNodeId, selector) {
      const root = getNodeById(rootNodeId || 1);
      if (!root || typeof root.querySelectorAll !== 'function') return [];
      return [...root.querySelectorAll(String(selector || ''))].map(getNodeId);
    },
    getAttributes(nodeId) {
      const el = getNodeById(nodeId);
      if (!el || !el.attributes) return [];
      const flat = [];
      for (const attr of el.attributes) {
        flat.push(attr.name, attr.value);
      }
      return flat;
    },
    setFileInputFiles(nodeId, filesSpec) {
      const files = [];
      for (const spec of filesSpec || []) {
        const bytes = decodeBase64Bytes(spec.base64 || '');
        files.push(new File([bytes], String(spec.name || 'file'), {
          type: String(spec.mime || 'application/octet-stream'),
          lastModified: Date.now(),
        }));
      }
      return assignFilesToInput(nodeId, files);
    },
    insertText(text) {
      const str = String(text ?? '');
      let el = document.activeElement;
      if (!el || el === document.body || el === document.documentElement) {
        el = document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"], textarea, input:not([type="hidden"]):not([type="file"])');
        if (el && typeof el.focus === 'function') el.focus();
      }
      if (!el) return { ok: false, reason: 'no-active-element' };
      const tag = (el.tagName || '').toUpperCase();
      if (tag === 'INPUT' || tag === 'TEXTAREA') {
        const proto = tag === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
        const start = typeof el.selectionStart === 'number' ? el.selectionStart : el.value.length;
        const end = typeof el.selectionEnd === 'number' ? el.selectionEnd : el.value.length;
        const next = el.value.slice(0, start) + str + el.value.slice(end);
        const tracker = el._valueTracker;
        if (setter) setter.call(el, next);
        else el.value = next;
        try { el.setSelectionRange(start + str.length, start + str.length); } catch {}
        if (tracker && typeof tracker.setValue === 'function') {
          try { tracker.setValue(el.value.slice(0, start)); } catch {}
        }
        el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType: 'insertText', data: str }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        return { ok: true, mode: 'input' };
      }
      // contenteditable / ProseMirror / Tiptap
      const before = el.textContent || '';
      let execOk = false;
      try {
        execOk = document.execCommand('insertText', false, str);
      } catch {
        execOk = false;
      }
      const after = el.textContent || '';
      if (execOk && (str.length === 0 || after !== before)) {
        return { ok: true, mode: 'execCommand' };
      }
      // 兜底：派发 beforeinput + Range 写入 + input
      try {
        const bi = new InputEvent('beforeinput', {
          bubbles: true,
          cancelable: true,
          composed: true,
          inputType: 'insertText',
          data: str,
        });
        const proceed = el.dispatchEvent(bi);
        if (proceed && (el.textContent || '') === before) {
          const sel = window.getSelection();
          if (sel && sel.rangeCount > 0) {
            const range = sel.getRangeAt(0);
            range.deleteContents();
            const tn = document.createTextNode(str);
            range.insertNode(tn);
            range.setStartAfter(tn);
            range.collapse(true);
            sel.removeAllRanges();
            sel.addRange(range);
          } else {
            el.appendChild(document.createTextNode(str));
          }
          el.dispatchEvent(new InputEvent('input', {
            bubbles: true,
            composed: true,
            inputType: 'insertText',
            data: str,
          }));
        }
      } catch {}
      return { ok: true, mode: 'fallback' };
    },
    dispatchKeyEvent(p) {
      const type = String(p?.type || 'keyDown');
      const key = String(p?.key || '');
      const code = String(p?.code || '');
      const keyCode = Number(p?.windowsVirtualKeyCode || p?.nativeVirtualKeyCode || (key === 'Enter' ? 13 : key === 'Escape' ? 27 : key === 'Backspace' ? 8 : 0));
      const mods = Number(p?.modifiers || 0);
      const altKey = Boolean(mods & 1);
      const ctrlKey = Boolean(mods & 2);
      const metaKey = Boolean(mods & 4);
      const shiftKey = Boolean(mods & 8);
      const target = (document.activeElement && document.activeElement !== document.body)
        ? document.activeElement
        : (document.querySelector('div.tiptap.ProseMirror, [contenteditable="true"]') || document.activeElement || document.body || document);

      const domType = (type === 'keyDown' || type === 'rawKeyDown')
        ? 'keydown'
        : type === 'keyUp'
          ? 'keyup'
          : type === 'char'
            ? 'keypress'
            : 'keydown';

      const init = {
        key,
        code,
        keyCode,
        which: keyCode,
        charCode: domType === 'keypress' ? keyCode : 0,
        altKey,
        ctrlKey,
        metaKey,
        shiftKey,
        bubbles: true,
        cancelable: true,
        composed: true,
        view: window,
      };
      const ev = new KeyboardEvent(domType, init);
      try {
        Object.defineProperty(ev, 'keyCode', { get: () => keyCode });
        Object.defineProperty(ev, 'which', { get: () => keyCode });
      } catch {}
      const notCancelled = target.dispatchEvent(ev);

      if (domType === 'keydown' && notCancelled) {
        if ((metaKey || ctrlKey) && !shiftKey && !altKey && key.toLowerCase() === 'a') {
          try {
            if (target.select) target.select();
            else document.execCommand('selectAll', false, null);
          } catch {}
        } else if (key === 'Backspace' || keyCode === 8) {
          try {
            const tag = (target.tagName || '').toUpperCase();
            if (tag === 'INPUT' || tag === 'TEXTAREA') {
              const s = target.selectionStart ?? target.value.length;
              const e = target.selectionEnd ?? target.value.length;
              const next = s !== e ? target.value.slice(0, s) + target.value.slice(e) : target.value.slice(0, Math.max(0, s - 1)) + target.value.slice(e);
              const proto = tag === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
              const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
              if (setter) setter.call(target, next); else target.value = next;
              target.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'deleteContentBackward' }));
            } else {
              document.execCommand('delete', false, null);
            }
          } catch {}
        } else if ((key === 'Enter' || keyCode === 13) && !shiftKey && !altKey && !ctrlKey && !metaKey) {
          // 兼容监听 keypress 的处理器
          try {
            const kp = new KeyboardEvent('keypress', { ...init, charCode: 13 });
            Object.defineProperty(kp, 'keyCode', { get: () => 13 });
            Object.defineProperty(kp, 'which', { get: () => 13 });
            target.dispatchEvent(kp);
          } catch {}
        }
      }
      return { ok: true, notCancelled };
    },
    dispatchMouseEvent(p) {
      const type = String(p?.type || 'mouseMoved');
      const x = Number(p?.x || 0);
      const y = Number(p?.y || 0);
      const buttonName = String(p?.button || 'none');
      const button = buttonName === 'right' ? 2 : buttonName === 'middle' ? 1 : 0;
      const buttons = p?.buttons !== undefined
        ? Number(p.buttons)
        : (type === 'mousePressed' ? (button === 2 ? 2 : button === 1 ? 4 : 1) : 0);
      const detail = Number(p?.clickCount || (type === 'mousePressed' || type === 'mouseReleased' ? 1 : 0));
      const el = document.elementFromPoint(x, y) || document.body || document.documentElement;
      if (!el) return { ok: false };

      const base = {
        bubbles: true,
        cancelable: true,
        composed: true,
        view: window,
        clientX: x,
        clientY: y,
        screenX: x,
        screenY: y,
        button,
        buttons,
        detail,
      };
      if (type === 'mouseMoved') {
        const prevTarget = getLastMouseTarget();
        if (prevTarget && prevTarget !== el) {
          try { prevTarget.dispatchEvent(new PointerEvent('pointerout', { ...base, pointerId: 1, pointerType: 'mouse' })); } catch {}
          try { prevTarget.dispatchEvent(new MouseEvent('mouseout', base)); } catch {}
          try { el.dispatchEvent(new PointerEvent('pointerover', { ...base, pointerId: 1, pointerType: 'mouse' })); } catch {}
          try { el.dispatchEvent(new MouseEvent('mouseover', base)); } catch {}
        }
        setLastMouseTarget(el);
        try { el.dispatchEvent(new PointerEvent('pointermove', { ...base, pointerId: 1, pointerType: 'mouse' })); } catch {}
        el.dispatchEvent(new MouseEvent('mousemove', base));
      } else if (type === 'mousePressed') {
        try { el.dispatchEvent(new PointerEvent('pointerdown', { ...base, pointerId: 1, pointerType: 'mouse', isPrimary: true })); } catch {}
        el.dispatchEvent(new MouseEvent('mousedown', base));
        try {
          const focusable = el.closest?.('button,a,input,textarea,select,[tabindex],[contenteditable="true"]') || el;
          if (typeof focusable.focus === 'function') focusable.focus();
        } catch {}
      } else if (type === 'mouseReleased') {
        try { el.dispatchEvent(new PointerEvent('pointerup', { ...base, pointerId: 1, pointerType: 'mouse', isPrimary: true })); } catch {}
        el.dispatchEvent(new MouseEvent('mouseup', base));
        if (button === 0) {
          el.dispatchEvent(new MouseEvent('click', { ...base, detail: detail || 1 }));
        } else if (button === 2) {
          el.dispatchEvent(new MouseEvent('contextmenu', base));
        }
      }
      return { ok: true };
    },
  };
})();
"#;

/// 会话创建参数（供应用内任意模块复用）。
#[derive(Debug, Clone)]
pub(crate) struct BrowserSessionOptions {
    /// 逻辑会话 ID（如 `"doubao-media"`），用于派生窗口 label 与独立持久化数据存储 ID。
    pub id: String,
    /// 前台显示时的窗口标题。
    pub title: String,
    /// 首次打开 URL。
    pub initial_url: String,
    /// 窗口逻辑宽度。
    pub width: f64,
    /// 窗口逻辑高度。
    pub height: f64,
    /// 初始是否前台可见。
    pub visible: bool,
    /// 是否使用独立持久化存储（macOS 14+ `WKWebsiteDataStore`）；`false` 时为无痕内存存储。
    pub persistent: bool,
    /// 用户点击窗口左上角关闭按钮时是否改为隐藏到后台（而非销毁会话）。
    pub hide_on_close: bool,
    /// 后台隐藏时是否自动静音页面媒体。
    pub mute_when_hidden: bool,
    /// 自定义 User-Agent（`None` 时使用与 WKWebView 匹配的真实 Safari macOS UA）。
    pub user_agent: Option<String>,
}

impl BrowserSessionOptions {
    pub(crate) fn new(id: impl Into<String>, title: impl Into<String>, initial_url: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            initial_url: initial_url.into(),
            width: 1280.0,
            height: 860.0,
            visible: false,
            persistent: true,
            hide_on_close: true,
            mute_when_hidden: true,
            user_agent: None,
        }
    }
}

#[derive(Debug, Clone)]
struct SessionMeta {
    title: String,
    width: f64,
    height: f64,
    persistent: bool,
    hide_on_close: bool,
    mute_when_hidden: bool,
    user_agent: String,
    /// 当前活跃底层窗口句柄指针，用于过滤回收重建时旧窗口延迟送达的 `Destroyed` 事件。
    window_ptr: usize,
    /// 用户主动点红叉隐藏窗口的递增计数，供登录监听器识别手动关窗动作。
    hidden_by_user_seq: u64,
    /// 显式关闭中标记（放行 `CloseRequested` 不再拦截）。
    closing: bool,
    /// 静默回收重建中标记（保留 CDP 桥接端口监听）。
    recycling: bool,
}

fn webview_window_ptr(win: &WebviewWindow) -> usize {
    #[cfg(target_os = "macos")]
    {
        win.ns_window().map(|p| p as usize).unwrap_or(0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = win;
        0
    }
}

fn raw_window_ptr(win: &Window) -> usize {
    #[cfg(target_os = "macos")]
    {
        win.ns_window().map(|p| p as usize).unwrap_or(0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = win;
        0
    }
}

/// 空安全读取 `WebviewWindow` 当前 URL（规避 wry 0.57 在 macOS `WKWebView.URL == nil` 时调用 `unwrap()` 崩溃的问题）。
fn safe_webview_url(win: &WebviewWindow, fallback: &str) -> String {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::rc::autoreleasepool;
        use objc2::runtime::AnyObject;
        use objc2_foundation::{MainThreadMarker, NSString};

        let on_main = MainThreadMarker::new().is_some();
        let (tx, rx) = std::sync::mpsc::sync_channel::<String>(1);
        let fallback_owned = fallback.to_string();
        if win
            .with_webview(move |webview| {
                let value = autoreleasepool(|_| unsafe {
                    let wk_view = webview.inner() as *mut AnyObject;
                    if wk_view.is_null() {
                        return fallback_owned;
                    }
                    let url_obj: *mut AnyObject = msg_send![wk_view, URL];
                    if url_obj.is_null() {
                        return "about:blank".to_string();
                    }
                    let abs_ptr: *const NSString = msg_send![url_obj, absoluteString];
                    abs_ptr
                        .as_ref()
                        .map(|s| s.to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "about:blank".to_string())
                });
                let _ = tx.try_send(value);
            })
            .is_err()
        {
            return fallback.to_string();
        }
        if on_main {
            rx.try_recv().unwrap_or_else(|_| fallback.to_string())
        } else {
            rx.recv_timeout(Duration::from_secs(2))
                .unwrap_or_else(|_| fallback.to_string())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        win.url()
            .map(|u| u.to_string())
            .unwrap_or_else(|_| fallback.to_string())
    }
}

/// 判断 URL 是否为空白休眠页（空串或 `about:blank`）。
pub(crate) fn is_blank_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank")
}

fn has_active_native_input() -> bool {
    NATIVE_INPUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
}

/// 暴露给前后端的内置浏览器会话状态快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EmbeddedSessionInfo {
    pub id: String,
    pub label: String,
    pub title: String,
    pub url: String,
    pub visible: bool,
    pub persistent: bool,
    pub hide_on_close: bool,
    pub cdp_port: Option<u16>,
    pub user_agent: String,
}

/// JS 表达式求值结果。
#[derive(Debug, Clone)]
pub(crate) enum EvalOutcome {
    Value { value: Value, is_undefined: bool },
    Exception(String),
}

fn sessions_map() -> &'static Mutex<HashMap<String, SessionMeta>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 将任意逻辑会话 ID 规范化为合法的 Tauri 窗口 label（`wb-browser-<sanitized>`）。
pub(crate) fn window_label_for(id: &str) -> Result<String, String> {
    let cleaned: String = id
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        return Err("内置浏览器会话 ID 不能为空".to_string());
    }
    Ok(format!("{WINDOW_PREFIX}{trimmed}"))
}

/// 基于 SHA-256 为逻辑 `profile_id` 派生确定性 16 字节 RFC 4122 UUID 标识，
/// 供 macOS 14+ `WKWebsiteDataStore::dataStoreForIdentifier:` 实现持久化分舱隔离。
pub(crate) fn data_store_identifier_for(profile_id: &str) -> [u8; 16] {
    let mut hasher = Sha256::new();
    hasher.update(b"wishbox:embedded-browser:v1:");
    hasher.update(profile_id.trim().to_ascii_lowercase().as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // 设置为合法 UUID v4 位标记
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes
}

/// 校验允许内置浏览器加载的 URL 协议（仅允许 `https://`、`http://`、`about:blank`）。
pub(crate) fn parse_allowed_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "about:blank" {
        return Url::parse("about:blank").map_err(|e| format!("URL 无效：{e}"));
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("URL 格式无效（{trimmed}）：{e}"))?;
    match parsed.scheme() {
        "https" | "http" => Ok(parsed),
        other => Err(format!("内置浏览器不支持该协议：{other}")),
    }
}

fn find_window(app: &AppHandle, id: &str) -> Option<WebviewWindow> {
    let label = window_label_for(id).ok()?;
    app.get_webview_window(&label)
}

/// 给指定会话的 `WKWebView` 抓一张 PNG。
///
/// 复用无痕登录模块已经验证过的原生快照通道（`takeSnapshotWithConfiguration`，
/// 失败降级到 `NSView.cacheDisplay`），因此**不需要窗口可见，也不需要屏幕录制权限**。
///
/// 这是内置浏览器支持 `Page.captureScreenshot` 的实现，也是"看懂验证画面 → 让视觉模型
/// 给出操作坐标"这条链路的唯一屏幕来源（WKWebView 没法装 Chrome 扩展）。
pub(crate) async fn capture_session_png(
    app: &AppHandle,
    session_id: &str,
) -> Result<(&'static str, Vec<u8>), String> {
    let window = find_window(app, session_id).ok_or_else(|| {
        format!("会话 {session_id} 的浏览器窗口不存在，无法截图")
    })?;
    crate::accounts::auto_login::diagnostics::capture_webview_png_with_fallback(&window).await
}

/// 把页面坐标换算到 WKWebView 内容区内的 NSView 坐标。
/// 页面坐标以内容区左上角为原点；WKWebView 的 bounds 还可能包含标题栏。
/// 截取内容布局与视图的交集后换算，避免把标题栏高度写成固定补偿值。
#[cfg(target_os = "macos")]
fn native_mouse_view_point(
    bounds: objc2_foundation::NSRect,
    layout: objc2_foundation::NSRect,
    flipped: bool,
    x: f64,
    y: f64,
    viewport_height: Option<f64>,
) -> Result<objc2_foundation::NSPoint, String> {
    let left = bounds.origin.x.max(layout.origin.x);
    let bottom = bounds.origin.y.max(layout.origin.y);
    let right = (bounds.origin.x + bounds.size.width).min(layout.origin.x + layout.size.width);
    let top = (bounds.origin.y + bounds.size.height).min(layout.origin.y + layout.size.height);
    let width = right - left;
    let height = top - bottom;
    if width < 2.0 || height < 2.0 || !x.is_finite() || !y.is_finite()
        || x < 0.0 || y < 0.0 || x >= width || y >= height
    {
        return Err("原生输入坐标超出网页内容区".to_string());
    }
    if viewport_height.is_some_and(|h| !h.is_finite() || (h - height).abs() > 1.0) {
        return Err("网页视口已变化，需要重新读取元素位置".to_string());
    }
    Ok(objc2_foundation::NSPoint { x: left + x, y: if flipped { bottom + y } else { top - y } })
}

/// 系统鼠标由唯一 CDP 连接持有，覆盖所有 Node 进程和账号。
struct NativeInputLease {
    owner: u64,
    generation: u64,
    alive: Arc<AtomicBool>,
    active: bool,
    pressed_at: Option<(f64, f64)>,
}

static NATIVE_INPUT: Mutex<Option<NativeInputLease>> = Mutex::new(None);

/// 即使窗口关闭或视口变化，也在最后一个真实屏幕位置释放鼠标。
#[cfg(target_os = "macos")]
fn release_native_button(lease: &mut NativeInputLease) -> Result<(), String> {
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::{CGEvent, CGEventTapLocation, CGEventType, CGMouseButton};
    if let Some((x, y)) = lease.pressed_at {
        let event = CGEvent::new_mouse_event(None, CGEventType::LeftMouseUp, CGPoint::new(x, y), CGMouseButton::Left)
            .ok_or_else(|| "创建鼠标释放事件失败".to_string())?;
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        lease.pressed_at = None;
    }
    Ok(())
}

/// 断连、超时和收尾共用释放入口；其它连接不能解除当前所有者。
pub(crate) fn release_native_input(owner: u64) -> Result<bool, String> {
    let mut state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(lease) = state.as_mut().filter(|lease| lease.owner == owner) {
        #[cfg(target_os = "macos")]
        release_native_button(lease)?;
        *state = None;
        return Ok(true);
    }
    Ok(false)
}

/// 操作错误先撤销事件投递、释放按键，保留所有权供窗口收尾。
pub(crate) fn cancel_native_input(owner: u64) -> Result<(), String> {
    let mut state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(lease) = state.as_mut().filter(|lease| lease.owner == owner) {
        lease.active = false;
        #[cfg(target_os = "macos")]
        release_native_button(lease)?;
    }
    Ok(())
}

/// 主线程中先隐藏当前所有者窗口，再释放租约，避免另一个连接准备后被误隐藏。
pub(crate) async fn restore_native_input(app: &AppHandle, session_id: &str, owner: u64) -> Result<(), String> {
    let generation = {
        let state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
        let Some(lease) = state.as_ref().filter(|lease| lease.owner == owner) else { return Ok(()); };
        lease.generation
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let app_handle = app.clone();
    let session_id = session_id.to_string();
    app.run_on_main_thread(move || {
        let result = (|| {
            let mut state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
            let Some(lease) = state.as_mut().filter(|lease| lease.owner == owner && lease.generation == generation) else { return Ok(()); };
            #[cfg(target_os = "macos")]
            release_native_button(lease)?;
            let hidden = hide_session(&app_handle, &session_id).map(|_| ());
            *state = None;
            hidden
        })();
        let _ = tx.send(result);
    }).map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(5), rx).await
        .map_err(|_| "还原输入窗口超时".to_string())?
        .map_err(|_| "还原输入窗口回调关闭".to_string())?
}

/// 在读取页面几何和截图之前准备原生输入；所有权由原生桥管理。
#[cfg(target_os = "macos")]
pub(crate) async fn prepare_native_input(app: &AppHandle, session_id: &str, owner: u64, alive: Arc<AtomicBool>) -> Result<(), String> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSView, NSWindow};
    if !alive.load(Ordering::Relaxed) { return Err("输入连接已断开".to_string()); }
    let (generation, newly_acquired) = {
        let mut state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lease) = state.as_ref() {
            if lease.owner != owner { return Err("系统鼠标正被另一验证任务使用".to_string()); }
            if !lease.active { return Err("上一轮输入尚未完成清理".to_string()); }
            if lease.pressed_at.is_some() { return Err("拖拽中不能重新准备窗口".to_string()); }
            (lease.generation, false)
        } else {
            let generation = EVAL_SEQ.fetch_add(1, Ordering::Relaxed);
            *state = Some(NativeInputLease { owner, generation, alive, active: true, pressed_at: None });
            (generation, true)
        }
    };
    if newly_acquired {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(180)).await;
            let mut state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(lease) = state.as_mut().filter(|lease| lease.owner == owner && lease.generation == generation) {
                if release_native_button(lease).is_ok() { *state = None; }
            }
        });
    }
    let window = find_window(app, session_id).ok_or_else(|| "浏览器窗口不存在".to_string())?;
    let input_window = window.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    window.with_webview(move |webview| {
        let result = (|| -> Result<(), String> {
            let state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
            let lease = state.as_ref().filter(|lease| lease.owner == owner && lease.generation == generation
                && lease.active && lease.alive.load(Ordering::Relaxed))
                .ok_or_else(|| "原生输入所有权已结束".to_string())?;
            if lease.pressed_at.is_some() { return Err("拖拽中不能重新准备窗口".to_string()); }
            input_window.show().map_err(|e| e.to_string())?;
            input_window.unminimize().map_err(|e| e.to_string())?;
            input_window.set_focus().map_err(|e| e.to_string())?;
            let view = unsafe { (webview.inner() as *const NSView).as_ref() }
                .ok_or_else(|| "无法获取 WKWebView".to_string())?;
            let win = unsafe { (webview.ns_window() as *const NSWindow).as_ref() }
                .ok_or_else(|| "无法获取 NSWindow".to_string())?;
            unsafe {
                let current: *mut AnyObject = msg_send![objc2::class!(NSRunningApplication), currentApplication];
                let _: bool = msg_send![current, activateWithOptions: 3usize];
                if let Some(screen) = win.screen() {
                    let visible = screen.visibleFrame();
                    let mut frame = win.frame();
                    frame.size.width = frame.size.width.min(visible.size.width);
                    frame.size.height = frame.size.height.min(visible.size.height);
                    frame.origin.x = frame.origin.x.clamp(visible.origin.x, visible.origin.x + visible.size.width - frame.size.width);
                    frame.origin.y = frame.origin.y.clamp(visible.origin.y, visible.origin.y + visible.size.height - frame.size.height);
                    win.setFrame_display(frame, true);
                }
                win.setAlphaValue(1.0);
                win.deminiaturize(None);
                win.setAcceptsMouseMovedEvents(true);
                win.orderFrontRegardless();
                win.makeKeyAndOrderFront(None);
                let _: bool = msg_send![win, makeFirstResponder: view];
            }
            Ok(())
        })();
        let _ = tx.send(result);
    }).map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(5), rx).await
        .map_err(|_| "准备原生输入超时".to_string())?
        .map_err(|_| "准备原生输入回调关闭".to_string())??;
    // 只在准备阶段等待窗口布局稳定，避免每个鼠标事件多耗 150ms。
    tokio::time::sleep(Duration::from_millis(220)).await;
    Ok(())
}

/// 把 CSS 视口坐标转换为屏幕坐标，通过系统输入队列发送可路由到跨域 iframe 的原生事件。
#[cfg(target_os = "macos")]
pub(crate) async fn send_native_mouse(
    app: &AppHandle, session_id: &str, kind: &str, x: f64, y: f64,
    buttons: i64, viewport_height: Option<f64>, owner: u64,
) -> Result<(), String> {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSView, NSWindow};
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID, CGEvent, CGEventField, CGEventType, CGEventTapLocation, CGMouseButton, CGPreflightPostEventAccess};
    if kind == "mouseReleased" {
        let mut state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
        let Some(lease) = state.as_mut() else { return Ok(()); };
        if lease.owner != owner { return Err("不能释放其它任务的鼠标".to_string()); }
        return release_native_button(lease);
    }
    if !CGPreflightPostEventAccess() {
        return Err("原生拖拽需要系统辅助功能权限，请在系统设置中允许随心百宝控制电脑".to_string());
    }
    let generation = {
        let state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
        state.as_ref().filter(|lease| lease.owner == owner && lease.active && lease.alive.load(Ordering::Relaxed))
            .ok_or_else(|| "原生输入未准备或所有权已结束".to_string())?.generation
    };
    let window = find_window(app, session_id).ok_or_else(|| "浏览器窗口不存在".to_string())?;
    let kind = kind.to_string();
    let (tx, rx) = tokio::sync::oneshot::channel();
    window.with_webview(move |webview| {
        let result = autoreleasepool(|_| -> Result<(), String> {
            let mut state = NATIVE_INPUT.lock().unwrap_or_else(|e| e.into_inner());
            let lease = state.as_mut().filter(|lease| lease.owner == owner && lease.generation == generation
                && lease.active && lease.alive.load(Ordering::Relaxed))
                .ok_or_else(|| "原生输入未准备或所有权已结束".to_string())?;
            if (kind == "mousePressed" && lease.pressed_at.is_some())
                || (kind == "mouseMoved" && (buttons & 1 == 1) != lease.pressed_at.is_some()) {
                return Err("鼠标按住状态与当前任务不一致".to_string());
            }
            let view = unsafe { (webview.inner() as *const NSView).as_ref() }
                .ok_or_else(|| "无法获取 WKWebView".to_string())?;
            let win = unsafe { (webview.ns_window() as *const NSWindow).as_ref() }
                .ok_or_else(|| "无法获取 NSWindow".to_string())?;
            if kind != "mouseReleased" && (!win.isVisible() || !win.isKeyWindow()) {
                return Err(format!("原生输入窗口未就绪或焦点已丢失（visible={} key={}），请重新准备后定位", win.isVisible(), win.isKeyWindow()));
            }
            let layout = view.convertRect_fromView(win.contentLayoutRect(), None);
            let point = native_mouse_view_point(view.bounds(), layout, view.isFlipped(), x, y, viewport_height)?;
            let event_type = match kind.as_str() {
                "mousePressed" => CGEventType::LeftMouseDown,
                "mouseReleased" => CGEventType::LeftMouseUp,
                "mouseMoved" if buttons & 1 == 1 => CGEventType::LeftMouseDragged,
                "mouseMoved" => CGEventType::MouseMoved,
                _ => return Err(format!("不支持的原生鼠标事件类型：{kind}")),
            };
            let screen = win.convertPointToScreen(view.convertPoint_toView(point, None));
            let display = CGDisplayBounds(CGMainDisplayID());
            let event = CGEvent::new_mouse_event(None, event_type,
                CGPoint::new(screen.x, display.size.height - screen.y), CGMouseButton::Left)
                .ok_or_else(|| "创建原生鼠标事件失败".to_string())?;
            CGEvent::set_integer_value_field(Some(&event), CGEventField::MouseEventClickState,
                if kind == "mouseMoved" { 0 } else { 1 });
            // 从系统输入队列投递，WebKit 才能读取持续按住的鼠标状态。
            // 上方先确认本工位可见且持有焦点，坐标由该窗口转换。
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
            if kind == "mousePressed" || lease.pressed_at.is_some() {
                lease.pressed_at = Some((screen.x, display.size.height - screen.y));
            }
            Ok(())
        });
        let _ = tx.send(result);
    }).map_err(|e| format!("调度原生输入失败：{e}"))?;
    tokio::time::timeout(Duration::from_secs(5), rx).await
        .map_err(|_| "原生输入超时".to_string())?
        .map_err(|_| "原生输入回调关闭".to_string())?
}

#[cfg(not(target_os = "macos"))]
pub(crate) async fn prepare_native_input(_app: &AppHandle, _session_id: &str, _owner: u64, _alive: Arc<AtomicBool>) -> Result<(), String> {
    Err("当前平台暂不支持原生鼠标事件".to_string())
}

/// 诊断：返回 WKWebView / NSWindow 的真实几何，用于校准原生事件坐标。
/// 不做任何猜测——把 AppKit 眼里的数字直接吐出来。
#[cfg(target_os = "macos")]
pub(crate) async fn debug_geometry(
    app: &AppHandle,
    session_id: &str,
) -> Result<serde_json::Value, String> {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSView, NSWindow};
    use objc2_foundation::NSPoint;
    use std::sync::{Arc, Mutex};
    use tokio::sync::oneshot;

    let window = find_window(app, session_id)
        .ok_or_else(|| format!("会话 {session_id} 的浏览器窗口不存在"))?;
    let (tx, rx) = oneshot::channel::<Result<serde_json::Value, String>>();
    let slot = Arc::new(Mutex::new(Some(tx)));
    let slot_dispatch = Arc::clone(&slot);

    window
        .with_webview(move |webview| {
            let out = autoreleasepool(|_| -> Result<serde_json::Value, String> {
                let view_ptr = webview.inner() as *const NSView;
                let win_ptr = webview.ns_window() as *const NSWindow;
                let Some(view) = (unsafe { view_ptr.as_ref() }) else {
                    return Err("无法获取视图".to_string());
                };
                let Some(ns_window) = (unsafe { win_ptr.as_ref() }) else {
                    return Err("无法获取窗口".to_string());
                };
                let vb = view.bounds();
                let vf = view.frame();
                let wf = ns_window.frame();
                let flipped = view.isFlipped();
                let clr = ns_window.contentLayoutRect();
                let cv_frame = ns_window
                    .contentView()
                    .map(|cv| cv.frame())
                    .unwrap_or(objc2_foundation::NSRect::new(
                        NSPoint::ZERO,
                        objc2_foundation::NSSize::ZERO,
                    ));
                // 视图在窗口里的位置（view 左上角换算到窗口坐标）
                let origin_in_window: NSPoint =
                    unsafe { objc2::msg_send![view, convertPoint: NSPoint::ZERO, toView: std::ptr::null::<objc2::runtime::AnyObject>()] };
                // 坐标换算样例：把几个 CSS 点经 AppKit 换算后的窗口坐标一并返回，
                // 供校准核对（不猜测，直接看 AppKit 算出来是什么）
                let mut samples = Vec::new();
                for (cx, cy) in [(0.0_f64, 0.0_f64), (100.0, 100.0), (640.0, 300.0), (640.0, 800.0)] {
                    let vp = NSPoint { x: cx, y: cy };
                    let wp: NSPoint = unsafe {
                        objc2::msg_send![view, convertPoint: vp, toView: std::ptr::null::<objc2::runtime::AnyObject>()]
                    };
                    samples.push(serde_json::json!({ "css": { "x": cx, "y": cy }, "window": { "x": wp.x, "y": wp.y } }));
                }
                Ok(serde_json::json!({
                    "canPostInput": objc2_core_graphics::CGPreflightPostEventAccess(),
                    "windowVisible": ns_window.isVisible(),
                    "windowKey": ns_window.isKeyWindow(),
                    "mouseButtonDown": objc2_core_graphics::CGEventSource::button_state(
                        objc2_core_graphics::CGEventSourceStateID::HIDSystemState, objc2_core_graphics::CGMouseButton::Left),
                    "viewBounds": { "x": vb.origin.x, "y": vb.origin.y, "w": vb.size.width, "h": vb.size.height },
                    "convertSamples": samples,
                    "viewFrame": { "x": vf.origin.x, "y": vf.origin.y, "w": vf.size.width, "h": vf.size.height },
                    "windowFrame": { "x": wf.origin.x, "y": wf.origin.y, "w": wf.size.width, "h": wf.size.height },
                    "contentViewFrame": { "x": cv_frame.origin.x, "y": cv_frame.origin.y, "w": cv_frame.size.width, "h": cv_frame.size.height },
                    "contentLayoutRect": { "x": clr.origin.x, "y": clr.origin.y, "w": clr.size.width, "h": clr.size.height },
                    "viewOriginInWindow": { "x": origin_in_window.x, "y": origin_in_window.y },
                    "isFlipped": flipped,
                }))
            });
            if let Ok(mut g) = slot_dispatch.lock() {
                if let Some(t) = g.take() {
                    let _ = t.send(out);
                }
            }
        })
        .map_err(|e| format!("调度失败：{e}"))?;

    match tokio::time::timeout(Duration::from_secs(5), rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err("回调通道关闭".to_string()),
        Err(_) => Err("超时".to_string()),
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) async fn debug_geometry(
    _app: &AppHandle,
    _session_id: &str,
) -> Result<serde_json::Value, String> {
    Err("仅 macOS 支持".to_string())
}

#[cfg(not(target_os = "macos"))]
pub(crate) async fn send_native_mouse(
    _app: &AppHandle,
    _session_id: &str,
    _kind: &str,
    _x: f64,
    _y: f64,
    _buttons: i64,
    _viewport_height: Option<f64>,
    _owner: u64,
) -> Result<(), String> {
    Err("当前平台暂不支持原生鼠标事件".to_string())
}

fn emit_updated(app: &AppHandle) {
    let _ = app.emit(EVENT_UPDATED, ());
}

fn sync_hidden_mute(window: &WebviewWindow, mute: bool) {
    let flag = if mute { "true" } else { "false" };
    let _ = window.eval(format!(
        "try {{ window.__wbBridge && window.__wbBridge.setHiddenMuted({flag}); }} catch {{}}"
    ));
}

/// 非阻塞复位页面桥接中的网络监听或焦点模拟开关（WebSocket 断开时清理残留状态）。
pub(crate) fn reset_bridge_flags(app: &AppHandle, id: &str, clear_net: bool, clear_focus: bool) {
    if !clear_net && !clear_focus {
        return;
    }
    let Some(win) = find_window(app, id) else {
        return;
    };
    let mut parts = Vec::with_capacity(2);
    if clear_net {
        parts.push("window.__wbBridge.setNetEnabled(false);");
    }
    if clear_focus {
        parts.push("window.__wbBridge.setFocusEmulated(false);");
    }
    let _ = win.eval(format!(
        "try {{ if (window.__wbBridge) {{ {} }} }} catch {{}}",
        parts.join(" ")
    ));
}

#[cfg(target_os = "macos")]
#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {
    static WKWebsiteDataTypeCookies: *const objc2_foundation::NSString;
    static WKWebsiteDataTypeDiskCache: *const objc2_foundation::NSString;
    static WKWebsiteDataTypeMemoryCache: *const objc2_foundation::NSString;
    static WKWebsiteDataTypeFetchCache: *const objc2_foundation::NSString;
}

/// 刚以 `about:blank` 创建或回收的持久化 `WKWebView` 可能惰性延迟加载磁盘 Cookie；
/// 仅在首次 `cookies()` 返回空时触达一次 `WKWebsiteDataStore.fetchDataRecordsOfTypes:`（零网络请求、不唤醒页面）。
#[cfg(target_os = "macos")]
fn hydrate_persistent_cookie_store(win: &WebviewWindow) {
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{MainThreadMarker, NSSet, NSString};

    if MainThreadMarker::new().is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
    let tx_slot = Arc::new(Mutex::new(Some(tx)));
    let scheduled = win.with_webview(move |webview| unsafe {
        let wk_view = webview.inner() as *mut AnyObject;
        if wk_view.is_null() {
            return;
        }
        let config: *mut AnyObject = msg_send![wk_view, configuration];
        let data_store: *mut AnyObject = if config.is_null() {
            std::ptr::null_mut()
        } else {
            msg_send![config, websiteDataStore]
        };
        let Some(cookie_type) = WKWebsiteDataTypeCookies.as_ref() else {
            return;
        };
        if data_store.is_null() {
            return;
        }
        let refs: [&NSString; 1] = [cookie_type];
        let types = NSSet::from_slice(&refs);
        let done_slot = Arc::clone(&tx_slot);
        let done = RcBlock::new(move |_records: *mut AnyObject| {
            if let Ok(mut guard) = done_slot.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.try_send(());
                }
            }
        });
        let _: () = msg_send![
            data_store,
            fetchDataRecordsOfTypes: &*types,
            completionHandler: &*done
        ];
    });
    if scheduled.is_ok() {
        let _ = rx.recv_timeout(Duration::from_millis(1500));
    }
}

#[cfg(target_os = "macos")]
fn session_network_cache_bytes(app: &AppHandle, normalized_id: &str) -> u64 {
    let Some(home) = dirs::home_dir() else {
        return 0;
    };
    let bundle_id = app.config().identifier.as_str();
    let store_uuid = uuid::Uuid::from_bytes(data_store_identifier_for(normalized_id))
        .hyphenated()
        .to_string();
    let cache_dir = home
        .join("Library/WebKit")
        .join(bundle_id)
        .join("WebsiteDataStore")
        .join(store_uuid)
        .join("NetworkCache");
    if !cache_dir.is_dir() {
        return 0;
    }
    walkdir::WalkDir::new(cache_dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

/// 当持久化内置浏览器的 WebKit HTTP 磁盘缓存超出 `max_bytes` 时，
/// 仅清理 DiskCache / MemoryCache / FetchCache，绝对保留 Cookie、LocalStorage 与 IndexedDB。
pub(crate) fn purge_session_http_cache_if_needed(app: &AppHandle, id: &str, max_bytes: u64) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(label) = window_label_for(id) else {
            return false;
        };
        let normalized_id = label.trim_start_matches(WINDOW_PREFIX).to_string();
        let bytes = session_network_cache_bytes(app, &normalized_id);
        if bytes <= max_bytes {
            return false;
        }
        let Some(win) = app.get_webview_window(&label) else {
            return false;
        };
        let id_log = normalized_id.clone();
        let size_mb = bytes as f64 / (1024.0 * 1024.0);
        let scheduled = win.with_webview(move |webview| {
            use block2::RcBlock;
            use objc2::msg_send;
            use objc2::runtime::AnyObject;
            use objc2_foundation::{NSDate, NSSet, NSString};

            unsafe {
                let wk_view = webview.inner() as *mut AnyObject;
                if wk_view.is_null() {
                    return;
                }
                let config: *mut AnyObject = msg_send![wk_view, configuration];
                if config.is_null() {
                    return;
                }
                let data_store: *mut AnyObject = msg_send![config, websiteDataStore];
                if data_store.is_null() {
                    return;
                }
                let mut refs: Vec<&NSString> = Vec::with_capacity(3);
                for raw in [
                    WKWebsiteDataTypeDiskCache,
                    WKWebsiteDataTypeMemoryCache,
                    WKWebsiteDataTypeFetchCache,
                ] {
                    if let Some(s) = raw.as_ref() {
                        refs.push(s);
                    }
                }
                if refs.is_empty() {
                    return;
                }
                let types = NSSet::from_slice(&refs);
                let since = NSDate::dateWithTimeIntervalSince1970(0.0);
                let done = RcBlock::new(move || {
                    crate::applog::log_line!(
                        "[embedded-browser] 已清理会话 {} 的 WebKit HTTP 缓存（清理前 {:.1} MiB，登录态已保留）",
                        id_log,
                        size_mb
                    );
                });
                let _: () = msg_send![
                    data_store,
                    removeDataOfTypes: &*types,
                    modifiedSince: &*since,
                    completionHandler: &*done
                ];
            }
        });
        scheduled.is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, id, max_bytes);
        false
    }
}

/// 将处于后台隐藏状态的内置浏览器导航至 `about:blank`，立即卸载重型 SPA DOM、图片解码缓存与心跳连接。
/// 窗口可见或正在执行原生输入时安全跳过并返回 `Ok(false)`。
pub(crate) fn sleep_session_to_blank(app: &AppHandle, id: &str) -> Result<bool, String> {
    if has_active_native_input() {
        return Ok(false);
    }
    let Some(win) = find_window(app, id) else {
        return Ok(false);
    };
    if win.is_visible().unwrap_or(false) {
        return Ok(false);
    }
    let cur_url = safe_webview_url(&win, "about:blank");
    if is_blank_url(&cur_url) {
        purge_session_http_cache_if_needed(app, id, DEFAULT_HTTP_CACHE_MAX_BYTES);
        return Ok(false);
    }
    let blank = Url::parse("about:blank").map_err(|e| e.to_string())?;
    win.navigate(blank)
        .map_err(|e| format!("内置浏览器休眠导航失败：{e}"))?;
    reset_bridge_flags(app, id, true, true);
    purge_session_http_cache_if_needed(app, id, DEFAULT_HTTP_CACHE_MAX_BYTES);
    crate::applog::log_line!("[embedded-browser] 会话 {} 已空闲休眠至 about:blank", id);
    Ok(true)
}

/// 保持 CDP 桥接端口监听不变的前提下，销毁并重建隐藏的 `about:blank` 窗口，
/// 促使 macOS 立即退出膨胀的旧 `WebContent` 进程并归还物理/压缩内存（持久化登录态完整保留）。
/// 窗口可见或正在执行原生输入时安全跳过并返回 `Ok(false)`。
pub(crate) fn recycle_session_to_blank(app: &AppHandle, id: &str) -> Result<bool, String> {
    if has_active_native_input() {
        return Ok(false);
    }
    let label = window_label_for(id)?;
    let normalized_id = label.trim_start_matches(WINDOW_PREFIX).to_string();
    let Some(win) = app.get_webview_window(&label) else {
        return Ok(false);
    };
    if win.is_visible().unwrap_or(false) {
        return Ok(false);
    }
    let meta = {
        let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.get_mut(&normalized_id) else {
            return Ok(false);
        };
        if entry.recycling || entry.closing {
            return Ok(false);
        }
        entry.recycling = true;
        entry.closing = true;
        entry.clone()
    };

    let _ = win.destroy().or_else(|_| win.close());
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.get_webview_window(&label).is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(40));
    }

    let opts = BrowserSessionOptions {
        id: normalized_id.clone(),
        title: meta.title,
        initial_url: "about:blank".to_string(),
        width: meta.width,
        height: meta.height,
        visible: false,
        persistent: meta.persistent,
        hide_on_close: meta.hide_on_close,
        mute_when_hidden: meta.mute_when_hidden,
        user_agent: Some(meta.user_agent),
    };
    if let Err(err) = ensure_session(app, opts) {
        let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(&normalized_id) {
            entry.recycling = false;
            entry.closing = false;
        }
        return Err(err);
    }
    if meta.persistent {
        purge_session_http_cache_if_needed(app, &normalized_id, DEFAULT_HTTP_CACHE_MAX_BYTES);
    }
    crate::applog::log_line!(
        "[embedded-browser] 会话 {} 已回收 WebContent 进程并待命于 about:blank",
        normalized_id
    );
    Ok(true)
}

/// 确保指定 ID 的内置 `WKWebView` 会话已创建；若已存在则按 `opts.visible` 切换显隐。
pub(crate) fn ensure_session(
    app: &AppHandle,
    opts: BrowserSessionOptions,
) -> Result<EmbeddedSessionInfo, String> {
    let label = window_label_for(&opts.id)?;
    let normalized_id = label.trim_start_matches(WINDOW_PREFIX).to_string();
    let url = parse_allowed_url(&opts.initial_url)?;
    let ua = opts
        .user_agent
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SAFARI_UA.to_string());

    if let Some(win) = app.get_webview_window(&label) {
        {
            let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(meta) = guard.get_mut(&normalized_id) {
                meta.hide_on_close = opts.hide_on_close;
                meta.mute_when_hidden = opts.mute_when_hidden;
                meta.closing = false;
                meta.recycling = false;
            }
        }
        if opts.visible {
            show_window(&win, opts.mute_when_hidden)?;
        } else {
            hide_window(&win, opts.mute_when_hidden)?;
        }
        emit_updated(app);
        return get_session_info(app, &normalized_id)
            .ok_or_else(|| "内置浏览器会话状态读取失败".to_string());
    }

    let prev_meta = {
        let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        let prev = guard.get(&normalized_id).cloned();
        let meta = SessionMeta {
            title: opts.title.clone(),
            width: opts.width.max(480.0),
            height: opts.height.max(360.0),
            persistent: opts.persistent,
            hide_on_close: opts.hide_on_close,
            mute_when_hidden: opts.mute_when_hidden,
            user_agent: ua.clone(),
            window_ptr: 0,
            hidden_by_user_seq: prev.as_ref().map(|m| m.hidden_by_user_seq).unwrap_or(0),
            closing: false,
            // 回收期保持 recycling=true 直至新窗口句柄写入，避免旧窗延迟送达的 Destroyed 误停桥接
            recycling: prev.as_ref().map(|m| m.recycling).unwrap_or(false),
        };
        guard.insert(normalized_id.clone(), meta);
        prev
    };

    let app_for_new_win = app.clone();
    let label_for_new_win = label.clone();
    let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .title(&opts.title)
        .inner_size(opts.width.max(480.0), opts.height.max(360.0))
        .min_inner_size(640.0, 480.0)
        .center()
        .visible(opts.visible)
        .focused(opts.visible)
        .user_agent(&ua)
        .background_throttling(BackgroundThrottlingPolicy::Disabled)
        .initialization_script(INIT_BRIDGE_SCRIPT)
        .initialization_script_for_all_frames(include_str!("../../resources/doubao-media/nightwatch/injected/grid-probe.js"))
        .on_new_window(move |target_url, _features| {
            // 将 target="_blank" 登录/授权弹窗留在当前内置窗口内打开，避免静默丢失
            if matches!(target_url.scheme(), "https" | "http") {
                if let Some(w) = app_for_new_win.get_webview_window(&label_for_new_win) {
                    let _ = w.navigate(target_url);
                }
            }
            NewWindowResponse::Deny
        });

    if opts.persistent {
        #[cfg(target_os = "macos")]
        {
            builder = builder.data_store_identifier(data_store_identifier_for(&normalized_id));
        }
    } else {
        builder = builder.incognito(true);
    }

    let win = match builder.build() {
        Ok(w) => w,
        Err(e) => {
            let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = prev_meta {
                guard.insert(normalized_id, prev);
            } else {
                guard.remove(&normalized_id);
            }
            return Err(format!("创建内置浏览器窗口失败：{e}"));
        }
    };

    let new_ptr = webview_window_ptr(&win);
    {
        let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(meta) = guard.get_mut(&normalized_id) {
            meta.window_ptr = new_ptr;
            meta.recycling = false;
            meta.closing = false;
        }
    }

    if opts.visible {
        let _ = show_window(&win, opts.mute_when_hidden);
    } else if opts.mute_when_hidden {
        sync_hidden_mute(&win, true);
    }

    crate::applog::log_line!(
        "[embedded-browser] 会话 {} 已创建（visible={} persistent={}）",
        normalized_id,
        opts.visible,
        opts.persistent
    );
    emit_updated(app);
    get_session_info(app, &normalized_id)
        .ok_or_else(|| "内置浏览器创建成功但读取快照失败".to_string())
}

fn show_window(win: &WebviewWindow, mute_when_hidden: bool) -> Result<(), String> {
    if mute_when_hidden {
        sync_hidden_mute(win, false);
    }
    let _ = win.unminimize();
    win.show().map_err(|e| format!("显示内置浏览器窗口失败：{e}"))?;
    let _ = win.set_focus();
    Ok(())
}

fn hide_window(win: &WebviewWindow, mute_when_hidden: bool) -> Result<(), String> {
    if mute_when_hidden {
        sync_hidden_mute(win, true);
    }
    win.hide().map_err(|e| format!("隐藏内置浏览器窗口失败：{e}"))
}

/// 将已存在的内置浏览器会话切到前台可见（并自动取消后台静音）。
pub(crate) fn show_session(app: &AppHandle, id: &str) -> Result<EmbeddedSessionInfo, String> {
    let label = window_label_for(id)?;
    let normalized_id = label.trim_start_matches(WINDOW_PREFIX).to_string();
    let win = app
        .get_webview_window(&label)
        .ok_or_else(|| format!("内置浏览器会话不存在：{normalized_id}"))?;
    let mute_when_hidden = sessions_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&normalized_id)
        .map(|m| m.mute_when_hidden)
        .unwrap_or(true);
    show_window(&win, mute_when_hidden)?;
    emit_updated(app);
    get_session_info(app, &normalized_id)
        .ok_or_else(|| "读取内置浏览器会话失败".to_string())
}

/// 将内置浏览器会话隐藏到纯后台静默运行（保留全部页面状态与登录态，不重启）。
pub(crate) fn hide_session(app: &AppHandle, id: &str) -> Result<EmbeddedSessionInfo, String> {
    let label = window_label_for(id)?;
    let normalized_id = label.trim_start_matches(WINDOW_PREFIX).to_string();
    let win = app
        .get_webview_window(&label)
        .ok_or_else(|| format!("内置浏览器会话不存在：{normalized_id}"))?;
    let mute_when_hidden = sessions_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&normalized_id)
        .map(|m| m.mute_when_hidden)
        .unwrap_or(true);
    hide_window(&win, mute_when_hidden)?;
    emit_updated(app);
    get_session_info(app, &normalized_id)
        .ok_or_else(|| "读取内置浏览器会话失败".to_string())
}

/// 销毁内置浏览器会话窗口（持久化 `WKWebsiteDataStore` 中的 Cookie 会保留在磁盘）。
pub(crate) fn close_session(app: &AppHandle, id: &str) -> Result<bool, String> {
    let label = window_label_for(id)?;
    let normalized_id = label.trim_start_matches(WINDOW_PREFIX).to_string();
    cdp_bridge::stop_bridge_for_session(&normalized_id);

    {
        let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(meta) = guard.get_mut(&normalized_id) {
            meta.closing = true;
        }
    }

    let existed = if let Some(win) = app.get_webview_window(&label) {
        let _ = win.destroy().or_else(|_| win.close());
        true
    } else {
        false
    };

    {
        let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&normalized_id);
    }
    if existed {
        crate::applog::log_line!("[embedded-browser] 会话 {} 已关闭", normalized_id);
        emit_updated(app);
    }
    Ok(existed)
}

/// 判断会话当前是否存活。
pub(crate) fn has_session(app: &AppHandle, id: &str) -> bool {
    find_window(app, id).is_some()
}

/// 判断会话窗口当前是否前台可见。
pub(crate) fn is_session_visible(app: &AppHandle, id: &str) -> bool {
    find_window(app, id)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false)
}

/// 读取用户点击红叉隐藏窗口的递增序号（供登录监听器感知手动关窗）。
pub(crate) fn user_hide_seq(id: &str) -> u64 {
    let Ok(label) = window_label_for(id) else {
        return 0;
    };
    let normalized_id = label.trim_start_matches(WINDOW_PREFIX);
    sessions_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(normalized_id)
        .map(|m| m.hidden_by_user_seq)
        .unwrap_or(0)
}

/// 获取单个会话状态快照。
pub(crate) fn get_session_info(app: &AppHandle, id: &str) -> Option<EmbeddedSessionInfo> {
    let label = window_label_for(id).ok()?;
    let normalized_id = label.trim_start_matches(WINDOW_PREFIX).to_string();
    let win = app.get_webview_window(&label)?;
    let meta = sessions_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&normalized_id)
        .cloned();
    let url = safe_webview_url(&win, "about:blank");
    let visible = win.is_visible().unwrap_or(false);
    let title = win
        .title()
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| meta.as_ref().map(|m| m.title.clone()))
        .unwrap_or_else(|| normalized_id.clone());
    Some(EmbeddedSessionInfo {
        id: normalized_id.clone(),
        label,
        title,
        url,
        visible,
        persistent: meta.as_ref().map(|m| m.persistent).unwrap_or(true),
        hide_on_close: meta.as_ref().map(|m| m.hide_on_close).unwrap_or(true),
        cdp_port: cdp_bridge::port_for_session(&normalized_id),
        user_agent: meta
            .map(|m| m.user_agent)
            .unwrap_or_else(|| DEFAULT_SAFARI_UA.to_string()),
    })
}

/// 列出所有活跃内置浏览器会话。
pub(crate) fn list_sessions(app: &AppHandle) -> Vec<EmbeddedSessionInfo> {
    let ids: Vec<String> = sessions_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .cloned()
        .collect();
    let mut out: Vec<EmbeddedSessionInfo> = ids
        .into_iter()
        .filter_map(|id| get_session_info(app, &id))
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// 导航到指定 URL。
pub(crate) fn navigate(app: &AppHandle, id: &str, raw_url: &str) -> Result<(), String> {
    let url = parse_allowed_url(raw_url)?;
    let win = find_window(app, id).ok_or_else(|| format!("内置浏览器会话不存在：{id}"))?;
    win.navigate(url).map_err(|e| format!("页面导航失败：{e}"))
}

/// 刷新当前页面。
pub(crate) fn reload(app: &AppHandle, id: &str) -> Result<(), String> {
    let win = find_window(app, id).ok_or_else(|| format!("内置浏览器会话不存在：{id}"))?;
    win.reload().map_err(|e| format!("页面刷新失败：{e}"))
}

/// 剥离表达式尾部多余分号与空白，便于直接嵌入 `const __v = (\n...\n);` 而无需调用 `eval()`（避免触发站点 CSP `unsafe-eval` 限制）。
pub(crate) fn normalize_js_expression(expression: &str) -> &str {
    let mut s = expression.trim();
    while let Some(stripped) = s.strip_suffix(';') {
        s = stripped.trim_end();
    }
    s
}

/// 解码 `wry::eval_with_callback` 在 macOS 上可能双重 JSON 编码的返回值。
pub(crate) fn decode_wry_eval_payload(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return None;
    }
    if let Ok(inner) = serde_json::from_str::<String>(trimmed) {
        if let Ok(val) = serde_json::from_str::<Value>(&inner) {
            return Some(val);
        }
    }
    serde_json::from_str::<Value>(trimmed).ok()
}

fn eval_raw_blocking(win: &WebviewWindow, script: &str, timeout: Duration) -> Result<String, String> {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let slot = Arc::new(Mutex::new(Some(tx)));
    let cb_slot = Arc::clone(&slot);
    win.eval_with_callback(script, move |raw| {
        if let Ok(mut guard) = cb_slot.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(raw);
            }
        }
    })
    .map_err(|e| format!("调用 WebView 脚本失败：{e}"))?;

    rx.recv_timeout(timeout)
        .map_err(|_| format!("WebView 脚本执行超时（{}ms）", timeout.as_millis()))
}

/// 在内置 `WKWebView` 中执行 JS 表达式并支持可选 `awaitPromise`（不依赖 `eval()`，兼容严格 CSP）。
pub(crate) fn eval_expression(
    app: &AppHandle,
    id: &str,
    expression: &str,
    await_promise: bool,
    timeout: Duration,
) -> Result<EvalOutcome, String> {
    let win = find_window(app, id).ok_or_else(|| format!("内置浏览器会话不存在：{id}"))?;
    let expr = normalize_js_expression(expression);
    if expr.is_empty() {
        return Ok(EvalOutcome::Value {
            value: Value::Null,
            is_undefined: true,
        });
    }
    let seq = EVAL_SEQ.fetch_add(1, Ordering::Relaxed);
    let slot_key = format!("__wb_p_{seq}");
    let wrapper = format!(
        r#"(() => {{
  const __fmtErr = (err) => {{
    if (!err) return 'Unknown JavaScript error';
    if (typeof err === 'string') return err;
    const head = err.message
      ? (err.name ? `${{err.name}}: ${{err.message}}` : String(err.message))
      : String(err);
    const st = err.stack ? String(err.stack) : '';
    if (!st) return head;
    return st.includes(head) ? st : `${{head}}\n${{st}}`;
  }};
  try {{
    const __v = (
{expr}
    );
    if ({await_flag} && __v && (typeof __v === 'object' || typeof __v === 'function') && typeof __v.then === 'function') {{
      window.__wbPending = window.__wbPending || {{}};
      window.__wbPending[{slot_json}] = {{ done: false }};
      Promise.resolve(__v).then(
        (val) => {{
          if (!window.__wbPending || !Object.prototype.hasOwnProperty.call(window.__wbPending, {slot_json})) return;
          try {{
            window.__wbPending[{slot_json}] = {{ done: true, ok: true, isUndefined: val === undefined, value: val === undefined ? null : val }};
          }} catch (se) {{
            window.__wbPending[{slot_json}] = {{ done: true, ok: false, error: __fmtErr(se) }};
          }}
        }},
        (err) => {{
          if (!window.__wbPending || !Object.prototype.hasOwnProperty.call(window.__wbPending, {slot_json})) return;
          window.__wbPending[{slot_json}] = {{ done: true, ok: false, error: __fmtErr(err) }};
        }}
      );
      return JSON.stringify({{ __wbStatus: 'pending', slot: {slot_json} }});
    }}
    if (__v === undefined) {{
      return JSON.stringify({{ __wbStatus: 'ok', isUndefined: true, value: null }});
    }}
    return JSON.stringify({{ __wbStatus: 'ok', isUndefined: false, value: __v }});
  }} catch (e) {{
    return JSON.stringify({{ __wbStatus: 'err', error: __fmtErr(e) }});
  }}
}})()"#,
        await_flag = if await_promise { "true" } else { "false" },
        slot_json = serde_json::to_string(&slot_key).unwrap_or_else(|_| "\"__wb_p\"".to_string()),
    );

    let deadline = Instant::now() + timeout;
    let first_raw = eval_raw_blocking(&win, &wrapper, timeout.min(Duration::from_secs(12)))?;
    let Some(envelope) = decode_wry_eval_payload(&first_raw) else {
        return Ok(EvalOutcome::Value {
            value: Value::Null,
            is_undefined: true,
        });
    };

    match envelope.get("__wbStatus").and_then(Value::as_str) {
        Some("ok") => Ok(EvalOutcome::Value {
            value: envelope.get("value").cloned().unwrap_or(Value::Null),
            is_undefined: envelope
                .get("isUndefined")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        Some("err") => Ok(EvalOutcome::Exception(
            envelope
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Unknown JavaScript error")
                .to_string(),
        )),
        Some("pending") => {
            let slot_json =
                serde_json::to_string(&slot_key).unwrap_or_else(|_| "\"__wb_p\"".to_string());
            let poll_script = format!(
                r#"(() => {{
  const map = window.__wbPending;
  if (!map || !map[{slot_json}]) return JSON.stringify({{ __wbStatus: 'gone' }});
  const item = map[{slot_json}];
  if (!item.done) return JSON.stringify({{ __wbStatus: 'pending' }});
  delete map[{slot_json}];
  if (item.ok) return JSON.stringify({{ __wbStatus: 'ok', isUndefined: Boolean(item.isUndefined), value: item.value === undefined ? null : item.value }});
  return JSON.stringify({{ __wbStatus: 'err', error: String(item.error || 'Promise rejected') }});
}})()"#
            );
            let mut poll_delay_ms = 35u64;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    let _ = win.eval(format!(
                        "try {{ window.__wbPending && delete window.__wbPending[{slot_json}]; }} catch {{}}"
                    ));
                    return Err(format!("异步脚本执行超时（{}ms）", timeout.as_millis()));
                }
                std::thread::sleep(Duration::from_millis(poll_delay_ms));
                poll_delay_ms = match poll_delay_ms {
                    0..=35 => 60,
                    36..=80 => 120,
                    _ => 200,
                };
                let rem = deadline.saturating_duration_since(Instant::now());
                let raw = eval_raw_blocking(&win, &poll_script, rem.min(Duration::from_secs(5)))?;
                let Some(polled) = decode_wry_eval_payload(&raw) else {
                    continue;
                };
                match polled.get("__wbStatus").and_then(Value::as_str) {
                    Some("pending") => continue,
                    Some("ok") => {
                        return Ok(EvalOutcome::Value {
                            value: polled.get("value").cloned().unwrap_or(Value::Null),
                            is_undefined: polled
                                .get("isUndefined")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        });
                    }
                    Some("err") => {
                        return Ok(EvalOutcome::Exception(
                            polled
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("Promise rejected")
                                .to_string(),
                        ));
                    }
                    _ => return Err("页面导航导致异步脚本上下文重置".to_string()),
                }
            }
        }
        _ => Ok(EvalOutcome::Value {
            value: envelope,
            is_undefined: false,
        }),
    }
}

/// 读取当前会话 `WKHTTPCookieStore` 全部 Cookie，转换为 CDP `Storage.getCookies` 标准格式。
pub(crate) fn get_cookies_cdp(app: &AppHandle, id: &str) -> Result<Vec<Value>, String> {
    let win = find_window(app, id).ok_or_else(|| format!("内置浏览器会话不存在：{id}"))?;
    let mut list = win
        .cookies()
        .map_err(|e| format!("读取内置浏览器 Cookie 失败：{e}"))?;
    #[cfg(target_os = "macos")]
    if list.is_empty() {
        let persistent = window_label_for(id)
            .ok()
            .and_then(|label| {
                let normalized = label.trim_start_matches(WINDOW_PREFIX);
                sessions_map()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(normalized)
                    .map(|m| m.persistent)
            })
            .unwrap_or(false);
        if persistent {
            hydrate_persistent_cookie_store(&win);
            if let Ok(reloaded) = win.cookies() {
                list = reloaded;
            }
        }
    }
    let out = list
        .into_iter()
        .map(|c| {
            let expires_ts = c
                .expires_datetime()
                .map(|dt| dt.unix_timestamp() as f64)
                .unwrap_or(-1.0);
            let session = c.expires_datetime().is_none();
            let same_site = match c.same_site() {
                Some(ss) => match format!("{ss:?}").as_str() {
                    "Strict" => "Strict",
                    "None" => "None",
                    _ => "Lax",
                },
                None => "Lax",
            };
            json!({
                "name": c.name(),
                "value": c.value(),
                "domain": c.domain().unwrap_or(""),
                "path": c.path().unwrap_or("/"),
                "expires": expires_ts,
                "httpOnly": c.http_only().unwrap_or(false),
                "secure": c.secure().unwrap_or(false),
                "session": session,
                "sameSite": same_site,
            })
        })
        .collect();
    Ok(out)
}

/// 将 CDP `Storage.setCookies` 参数批量写入 `WKHTTPCookieStore`。
pub(crate) fn set_cookies_cdp(app: &AppHandle, id: &str, cookies: &[Value]) -> Result<usize, String> {
    let win = find_window(app, id).ok_or_else(|| format!("内置浏览器会话不存在：{id}"))?;
    let mut applied = 0usize;
    for item in cookies {
        let Some(name) = item.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(value) = item.get("value").and_then(Value::as_str) else {
            continue;
        };
        let mut cookie = Cookie::new(name.to_string(), value.to_string());
        if let Some(domain) = item.get("domain").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            cookie.set_domain(domain.to_string());
        }
        let path = item.get("path").and_then(Value::as_str).unwrap_or("/");
        cookie.set_path(path.to_string());
        if let Some(secure) = item.get("secure").and_then(Value::as_bool) {
            cookie.set_secure(secure);
        }
        if let Some(http_only) = item.get("httpOnly").and_then(Value::as_bool) {
            cookie.set_http_only(http_only);
        }
        if win.set_cookie(cookie).is_ok() {
            applied += 1;
        }
    }
    Ok(applied)
}

/// 根据扩展名推断常见上传文件 MIME 类型。
pub(crate) fn guess_mime_from_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// 查询内置浏览器会话对应 `WebContent` 子进程的 PID 与 macOS 权威物理内存占用（`ri_phys_footprint`，字节）。
/// 非 macOS 或不可读取时优雅返回 `(None, None)`，不中断正常流程。
pub(crate) fn get_session_memory_footprint(app: &AppHandle, id: &str) -> (Option<i32>, Option<u64>) {
    #[cfg(target_os = "macos")]
    {
        use objc2::runtime::AnyObject;
        use objc2::{msg_send, sel};
        use objc2_foundation::MainThreadMarker;

        if MainThreadMarker::new().is_some() {
            return (None, None);
        }
        let Some(win) = find_window(app, id) else {
            return (None, None);
        };
        let (tx, rx) = std::sync::mpsc::sync_channel::<Option<i32>>(1);
        if win
            .with_webview(move |webview| unsafe {
                let wk_view = webview.inner() as *mut AnyObject;
                if wk_view.is_null() {
                    let _ = tx.try_send(None);
                    return;
                }
                let selector = sel!(_webProcessIdentifier);
                let supported: bool = msg_send![wk_view, respondsToSelector: selector];
                if !supported {
                    let _ = tx.try_send(None);
                    return;
                }
                let pid: libc::pid_t = msg_send![wk_view, _webProcessIdentifier];
                let _ = tx.try_send((pid > 0).then_some(pid));
            })
            .is_err()
        {
            return (None, None);
        }
        let Some(pid) = rx.recv_timeout(Duration::from_secs(1)).ok().flatten() else {
            return (None, None);
        };
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        let rc = unsafe {
            libc::proc_pid_rusage(
                pid,
                libc::RUSAGE_INFO_V4,
                usage.as_mut_ptr() as *mut libc::rusage_info_t,
            )
        };
        if rc == 0 {
            let info = unsafe { usage.assume_init() };
            (Some(pid), Some(info.ri_phys_footprint))
        } else {
            (Some(pid), None)
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, id);
        (None, None)
    }
}

/// 读取本地文件并通过 `DataTransfer` + `File` 直接以 base64 注入指定 `<input type="file">` 节点。
/// （目标页如豆包下发了 `CSP: upgrade-insecure-requests`，会导致 `WKWebView` 将明文回环
/// `http://127.0.0.1` 升级为 `https://` 触发 TLS 握手失败与策略上报，故不走跨协议 `fetch`。）
pub(crate) fn set_file_input_files(
    app: &AppHandle,
    id: &str,
    node_id: u64,
    files: &[String],
) -> Result<Value, String> {
    let mut specs = Vec::with_capacity(files.len());
    for raw in files {
        let p = std::path::PathBuf::from(raw.trim());
        let meta = std::fs::metadata(&p)
            .map_err(|e| format!("无法访问上传文件（{}）：{e}", p.display()))?;
        if !meta.is_file() {
            return Err(format!("上传路径不是普通文件：{}", p.display()));
        }
        if meta.len() > MAX_UPLOAD_FILE_BYTES {
            return Err(format!(
                "上传文件过大（{} bytes，上限 {} MB）：{}",
                meta.len(),
                MAX_UPLOAD_FILE_BYTES / (1024 * 1024),
                p.display()
            ));
        }
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("upload.bin")
            .to_string();
        let mime = guess_mime_from_path(&p);
        let bytes = std::fs::read(&p)
            .map_err(|e| format!("读取上传文件失败（{}）：{e}", p.display()))?;
        specs.push(json!({
            "name": name,
            "mime": mime,
            "base64": STANDARD.encode(&bytes),
        }));
    }
    let expr = format!(
        "window.__wbBridge && window.__wbBridge.setFileInputFiles({node_id}, {})",
        serde_json::to_string(&specs).map_err(|e| format!("序列化文件数据失败：{e}"))?
    );
    match eval_expression(app, id, &expr, false, Duration::from_secs(20))? {
        EvalOutcome::Value { value, .. } => Ok(value),
        EvalOutcome::Exception(msg) => Err(msg),
    }
}

/// 统一处理 `wb-browser-*` 窗口事件（在 `settings::on_window_event` 中委托调用）。
///
/// 返回 `true` 表示事件属于内置浏览器窗口并已处理。
pub(crate) fn handle_window_event(window: &Window, event: &WindowEvent) -> bool {
    let label = window.label();
    if !label.starts_with(WINDOW_PREFIX) {
        return false;
    }
    let id = label.trim_start_matches(WINDOW_PREFIX).to_string();
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            let (should_hide, mute_when_hidden) = {
                let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(meta) = guard.get_mut(&id) {
                    if meta.hide_on_close && !meta.closing {
                        meta.hidden_by_user_seq = meta.hidden_by_user_seq.saturating_add(1);
                        (true, meta.mute_when_hidden)
                    } else {
                        (false, false)
                    }
                } else {
                    (false, false)
                }
            };
            if should_hide {
                api.prevent_close();
                if mute_when_hidden {
                    if let Some(wv) = window.app_handle().get_webview_window(label) {
                        sync_hidden_mute(&wv, true);
                    }
                }
                let _ = window.hide();
                emit_updated(window.app_handle());
                let _ = window.app_handle().emit("doubao-media://updated", ());
            }
        }
        WindowEvent::Destroyed => {
            let event_ptr = raw_window_ptr(window);
            let should_cleanup = {
                let mut guard = sessions_map().lock().unwrap_or_else(|e| e.into_inner());
                match guard.get(&id) {
                    Some(meta)
                        if meta.recycling
                            || (meta.window_ptr != 0
                                && event_ptr != 0
                                && meta.window_ptr != event_ptr) =>
                    {
                        false
                    }
                    _ => {
                        guard.remove(&id);
                        true
                    }
                }
            };
            if should_cleanup {
                cdp_bridge::stop_bridge_for_session(&id);
                emit_updated(window.app_handle());
            }
        }
        _ => {}
    }
    true
}

/// 应用退出时清理全部 CDP 桥接监听与内置浏览器窗口（持久化存储由 WebKit 自动落盘）。
pub(crate) fn shutdown(app: &AppHandle) {
    let ids: Vec<String> = sessions_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .cloned()
        .collect();
    for id in ids {
        let _ = close_session(app, &id);
    }
    cdp_bridge::stop_all_bridges();
}
