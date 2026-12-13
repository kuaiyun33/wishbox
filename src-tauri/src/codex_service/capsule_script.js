// 运行在 Codex 桌面端 renderer 内：自适应底栏状态胶囊 + 点击详情弹框 + 心跳看门狗自动清理
(() => {
  const payload = __WISHBOX_CAPSULE_PAYLOAD__;
  const cssText = __WISHBOX_CAPSULE_STYLES__;
  const OWN_SELECTOR = '[data-wishbox-codex-capsule], [data-wishbox-codex-capsule-dialog], [data-wishbox-codex-capsule-style]';
  const CONTROL_SELECTOR = 'button, [role="button"], input, select, textarea, [data-composer-navigation-target], [role="status"], [role="progressbar"], canvas, svg';
  const EDITOR_SELECTOR = '.ProseMirror[contenteditable="true"], textarea:not(:disabled):not([readonly]), [role="textbox"][contenteditable="true"]';
  const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

  function destroyRoot() {
    const root = window.__wishboxCodexCapsule;
    if (root) {
      try { root.observer?.disconnect(); } catch {}
      try { root.resizeObserver?.disconnect(); } catch {}
      if (root.watchdogTimer) window.clearInterval(root.watchdogTimer);
      if (root.resizeHandler) window.removeEventListener('resize', root.resizeHandler);
      if (root.scrollHandler) window.removeEventListener('scroll', root.scrollHandler, true);
      if (root.keyHandler) window.removeEventListener('keydown', root.keyHandler);
      if (root.pointerHandler) window.removeEventListener('pointerdown', root.pointerHandler, true);
    }
    document.querySelectorAll(OWN_SELECTOR).forEach((el) => el.remove());
    delete window.__wishboxCodexCapsule;
  }

  if (payload && payload.action === 'cleanup') {
    destroyRoot();
    return { cleaned: true };
  }

  const root = window.__wishboxCodexCapsule || (window.__wishboxCodexCapsule = {});
  if (root.version !== 2) {
    destroyRoot();
    window.__wishboxCodexCapsule = { version: 2 };
  }
  const state = window.__wishboxCodexCapsule;
  state.heartbeatAt = Date.now();
  state.data = payload;
  if (payload.handledRefreshToken && state.refreshRequestToken === payload.handledRefreshToken) {
    state.refreshRequestToken = null;
  }

  const esc = (v) => String(v ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const finite = (v) => typeof v === 'number' && Number.isFinite(v);
  const quotaTone = (v) => !finite(v) ? null : v >= 80 ? 'high' : v >= 40 ? 'medium' : v >= 10 ? 'low' : 'critical';
  const fmtPct = (v) => finite(v) ? Math.round(v) + '%' : '—';
  const fmtSpeed = (v) => finite(v) && v > 0 ? v.toFixed(1) : '—';
  const fmtCache = (v) => finite(v) && v >= 0 ? v.toFixed(1) + '%' : '—';
  const fmtCompact = (v) => {
    if (!finite(v)) return '0';
    if (v >= 1e6) return (v / 1e6).toFixed(1) + 'M';
    if (v >= 1e3) return (v / 1e3).toFixed(1) + 'K';
    return String(Math.round(v));
  };
  const fmtCost = (v) => !finite(v) || v <= 0 ? '$0.00' : v < 0.01 ? '$' + v.toFixed(4) : '$' + v.toFixed(2);

  function visibleRect(node) {
    if (!node || node.getClientRects().length === 0) return null;
    const style = getComputedStyle(node);
    if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse') return null;
    const rect = node.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0 ? rect : null;
  }

  function detectThreadId(card) {
    const composerRoot = card?.closest('[data-codex-composer-root]');
    const portal = composerRoot?.querySelector('[data-above-composer-portal], [data-above-composer-conversation-id]');
    let candidate = portal?.getAttribute('data-above-composer-conversation-id') || '';
    if (!candidate) {
      candidate = document
        .querySelector('[data-app-action-sidebar-thread-selected="true"][data-app-action-sidebar-thread-id]')
        ?.getAttribute('data-app-action-sidebar-thread-id') || '';
    }
    const clean = String(candidate).trim().replace(/^local:/, '');
    return UUID_RE.test(clean) ? clean.toLowerCase() : null;
  }

  function findComposerAndFooter() {
    const cards = [...document.querySelectorAll('[data-composer-surface-variant], [data-codex-composer-root]')]
      .filter((el) => visibleRect(el) && !el.closest(OWN_SELECTOR) && [...el.querySelectorAll(EDITOR_SELECTOR)].some(visibleRect));
    const focused = document.activeElement?.closest('[data-codex-composer-root], [data-composer-surface-variant]');
    const card = (focused && cards.find((c) => c === focused || c.contains(focused))) || cards[0] || null;
    if (!card) return { card: null, footer: null, anchor: null };
    const footer =
      card.querySelector('[class*="ComposerLayoutFooter-"], [class*="_ComposerLayoutFooter_"], [class*="_footer_"]')
      || [...card.querySelectorAll('div')].reverse().find((d) => {
        const r = visibleRect(d);
        return r && r.height >= 24 && r.height <= 64 && d.querySelector('button');
      })
      || card;
    const anchor =
      [...(footer?.querySelectorAll('[data-composer-navigation-target="permissions"]') || [])].find(visibleRect)
      || [...(footer?.querySelectorAll('[data-composer-navigation-target="reasoning"], button') || [])].find(visibleRect)
      || null;
    return { card, footer, anchor };
  }

  function findEmptyGap(footerRect, anchorRect, blockers, size) {
    const pad = 8;
    const top = anchorRect ? anchorRect.top + anchorRect.height / 2 : footerRect.bottom - 18;
    if (top - size.height / 2 < 0 || top + size.height / 2 > window.innerHeight) return null;
    const left = Math.max(pad, footerRect.left + pad, anchorRect ? anchorRect.right + pad : footerRect.left + pad);
    const right = Math.min(window.innerWidth - pad, footerRect.right - pad);
    if (right - left < size.width) return null;
    const bandTop = top - size.height / 2 - 2;
    const bandBottom = top + size.height / 2 + 2;
    const intervals = blockers
      .filter((r) => r.bottom > bandTop && r.top < bandBottom && r.right > left && r.left < right)
      .map((r) => [Math.max(left, r.left - pad), Math.min(right, r.right + pad)])
      .sort((a, b) => a[0] - b[0]);
    let cursor = left;
    let best = null;
    for (const [start, end] of [...intervals, [right, right]]) {
      const gap = start - cursor;
      if (gap >= size.width && (!best || gap > best.width)) {
        best = { left: (cursor + start) / 2, top, width: gap };
      }
      cursor = Math.max(cursor, end);
    }
    return best;
  }

  function ensureStyle() {
    let style = document.querySelector('[data-wishbox-codex-capsule-style]');
    if (!style) {
      style = document.createElement('style');
      style.setAttribute('data-wishbox-codex-capsule-style', 'true');
      document.head.appendChild(style);
    }
    if (style.textContent !== cssText) style.textContent = cssText;
  }

  function buildMetricFields(d) {
    return [
      {
        key: 'five-hour',
        label: '5h',
        value: fmtPct(d.fiveHourPercent),
        unit: '',
        tone: quotaTone(d.fiveHourPercent),
        unknown: !finite(d.fiveHourPercent),
        hint: '5 小时窗口聚合剩余额度',
      },
      {
        key: 'weekly',
        label: '周',
        value: fmtPct(d.weeklyPercent),
        unit: '',
        tone: quotaTone(d.weeklyPercent),
        unknown: !finite(d.weeklyPercent),
        hint: '周窗口聚合剩余额度',
      },
      {
        key: 'speed',
        icon: '↗',
        label: '',
        value: fmtSpeed(d.tokensPerSecond),
        unit: 'tok/s',
        tone: null,
        unknown: !(finite(d.tokensPerSecond) && d.tokensPerSecond > 0),
        hint: '当前/最近流式输出速率',
      },
      {
        key: 'cache',
        label: '缓存',
        value: fmtCache(d.cacheHitRate),
        unit: '',
        tone: null,
        unknown: !finite(d.cacheHitRate),
        hint: '输入 Prompt 缓存命中率',
      },
    ];
  }

  function renderMetrics(host, fields) {
    const html = fields.map((f) =>
      '<span data-wb-metric data-wb-key="' + esc(f.key) + '"'
      + (f.tone ? ' data-wb-tone="' + esc(f.tone) + '"' : '')
      + (f.unknown ? ' data-wb-unknown="true"' : '')
      + ' title="' + esc(f.hint) + '">'
      + (f.icon ? '<span data-wb-icon aria-hidden="true">' + esc(f.icon) + '</span>' : '')
      + (f.label ? '<span data-wb-label>' + esc(f.label) + '</span>' : '')
      + '<span data-wb-value>' + esc(f.value) + '</span>'
      + (f.unit ? '<span data-wb-unit>' + esc(f.unit) + '</span>' : '')
      + '</span>'
    ).join('');
    if (host.__wbHtml !== html) {
      host.innerHTML = html;
      host.__wbHtml = html;
    }
  }

  function renderDialog(host, d) {
    let dialog = document.querySelector('[data-wishbox-codex-capsule-dialog]');
    if (!state.dialogOpen) {
      if (dialog) dialog.style.display = 'none';
      return;
    }
    if (!dialog) {
      dialog = document.createElement('section');
      dialog.setAttribute('data-wishbox-codex-capsule-dialog', 'true');
      dialog.setAttribute('role', 'dialog');
      dialog.setAttribute('aria-label', 'Wishbox Codex 服务实时状态');
      document.body.appendChild(dialog);
    }
    const plansHtml = (d.plans || []).length
      ? '<table class="wb-dlg-table"><thead><tr><th>套餐</th><th>账号</th><th>5h 额度</th><th>周额度</th></tr></thead><tbody>'
        + d.plans.map((p) =>
          '<tr><td>' + esc(p.plan) + '</td><td>' + esc(p.availableCount + '/' + p.count) + '</td><td>'
          + esc(fmtPct(p.fiveHourRemainingPercent)) + '</td><td>' + esc(fmtPct(p.weeklyRemainingPercent)) + '</td></tr>'
        ).join('')
        + '</tbody></table>'
      : '';
    const logsHtml = (d.recentLogs || []).length
      ? '<table class="wb-dlg-table"><thead><tr><th>模型</th><th>账号</th><th>Token</th><th>状态</th></tr></thead><tbody>'
        + d.recentLogs.slice(0, 5).map((r) =>
          '<tr><td>' + esc(r.model) + '</td><td>' + esc(r.account) + '</td><td>'
          + esc(fmtCompact(r.totalTokens)) + '</td><td>' + esc(r.success ? '成功' : '失败') + '</td></tr>'
        ).join('')
        + '</tbody></table>'
      : '';
    dialog.innerHTML =
      '<div class="wb-dlg-head">'
      + '<div class="wb-dlg-title"><span>Codex 服务实时状态</span></div>'
      + '<div class="wb-dlg-actions">'
      + '<button type="button" class="wb-dlg-btn" data-wb-refresh>' + (d.refreshing || state.refreshRequestToken ? '刷新中...' : '刷新额度') + '</button>'
      + '<button type="button" class="wb-dlg-btn" data-wb-close>关闭</button>'
      + '</div></div>'
      + '<div class="wb-dlg-grid">'
      + '<div class="wb-dlg-card"><span>5h 剩余额度</span><strong>' + esc(fmtPct(d.fiveHourPercent)) + '</strong></div>'
      + '<div class="wb-dlg-card"><span>周剩余额度</span><strong>' + esc(fmtPct(d.weeklyPercent)) + '</strong></div>'
      + '<div class="wb-dlg-card"><span>输出速度</span><strong>' + esc(fmtSpeed(d.tokensPerSecond)) + ' tok/s</strong></div>'
      + '<div class="wb-dlg-card"><span>缓存命中率</span><strong>' + esc(fmtCache(d.cacheHitRate)) + '</strong></div>'
      + '</div>'
      + '<div class="wb-dlg-pool">'
      + '<span>可用账号：<strong>' + esc(d.availableAccounts + '/' + d.totalAccounts) + '</strong></span>'
      + '<span>冷却：<strong>' + esc(d.coolingAccounts) + '</strong></span>'
      + '<span>额度受限：<strong>' + esc(d.quotaLimitedAccounts) + '</strong></span>'
      + '<span>异常：<strong>' + esc(d.abnormalAccounts) + '</strong></span>'
      + '<span>今日请求：<strong>' + esc(d.todayRequests) + '</strong></span>'
      + '<span>估算费用：<strong>' + esc(fmtCost(d.todayCostUsd)) + '</strong></span>'
      + '</div>'
      + plansHtml
      + logsHtml
      + '<div class="wb-dlg-foot"><span>Wishbox 本地网关 · :' + esc(d.port) + '</span><span>实时更新中</span></div>';

    dialog.style.display = 'flex';
    const hostRect = host.getBoundingClientRect();
    const dlgRect = dialog.getBoundingClientRect();
    const left = Math.min(window.innerWidth - dlgRect.width - 12, Math.max(12, hostRect.left + hostRect.width / 2 - dlgRect.width / 2));
    const top = Math.max(12, hostRect.top - dlgRect.height - 10);
    dialog.style.left = left + 'px';
    dialog.style.top = top + 'px';

    dialog.querySelector('[data-wb-close]')?.addEventListener('click', () => {
      state.dialogOpen = false;
      render();
    });
    dialog.querySelector('[data-wb-refresh]')?.addEventListener('click', () => {
      if (!state.refreshRequestToken) {
        state.refreshRequestToken = Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 7);
        render();
      }
    });
  }

  function render() {
    ensureStyle();
    const d = state.data;
    if (!d) return;
    let host = document.querySelector('[data-wishbox-codex-capsule]');
    if (!host) {
      host = document.createElement('button');
      host.setAttribute('type', 'button');
      host.setAttribute('data-wishbox-codex-capsule', 'true');
      host.setAttribute('aria-haspopup', 'dialog');
      host.setAttribute('aria-label', 'Wishbox Codex 服务状态胶囊');
      document.body.appendChild(host);
    }
    if (host.parentElement !== document.body) document.body.appendChild(host);
    host.onclick = () => {
      state.dialogOpen = !state.dialogOpen;
      render();
    };

    const fields = buildMetricFields(d);
    renderMetrics(host, fields);

    const { card, footer, anchor } = findComposerAndFooter();
    state.threadId = detectThreadId(card);

    let placed = null;
    if (footer && !footer.hasAttribute('data-dictation-view')) {
      const footerRect = visibleRect(footer);
      const anchorRect = visibleRect(anchor);
      if (footerRect) {
        host.removeAttribute('data-wb-fallback');
        host.style.display = 'inline-flex';
        host.style.visibility = 'hidden';
        const capsuleRect = host.getBoundingClientRect();
        const blockers = [...footer.querySelectorAll('*')]
          .filter((el) => !el.closest(OWN_SELECTOR) && (el.matches(CONTROL_SELECTOR) || [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim())))
          .map(visibleRect)
          .filter(Boolean);
        placed = findEmptyGap(footerRect, anchorRect, blockers, capsuleRect);
        if (placed) {
          host.style.left = placed.left + 'px';
          host.style.top = placed.top + 'px';
          host.style.visibility = 'visible';
        }
      }
    }
    if (!placed) {
      // 窗口过窄或暂无输入底栏时，自动贴合底栏安全浮层位，确保四项指标稳定可见且不挡内容
      host.setAttribute('data-wb-fallback', 'true');
      host.style.display = 'inline-flex';
      host.style.visibility = 'visible';
    }

    host.setAttribute('aria-expanded', String(Boolean(state.dialogOpen)));
    renderDialog(host, d);
  }

  state.render = render;
  state.scheduleRender = () => {
    if (state.rafScheduled) return;
    state.rafScheduled = true;
    requestAnimationFrame(() => {
      state.rafScheduled = false;
      render();
    });
  };

  if (!state.resizeHandler) {
    state.resizeHandler = () => state.scheduleRender();
    window.addEventListener('resize', state.resizeHandler, { passive: true });
  }
  if (!state.scrollHandler) {
    state.scrollHandler = () => state.scheduleRender();
    window.addEventListener('scroll', state.scrollHandler, { passive: true, capture: true });
  }
  if (!state.keyHandler) {
    state.keyHandler = (e) => {
      if (e.key === 'Escape' && state.dialogOpen) {
        state.dialogOpen = false;
        render();
      }
    };
    window.addEventListener('keydown', state.keyHandler);
  }
  if (!state.pointerHandler) {
    state.pointerHandler = (e) => {
      if (!state.dialogOpen) return;
      const path = e.composedPath?.() || [];
      const inside = ['[data-wishbox-codex-capsule]', '[data-wishbox-codex-capsule-dialog]'].some((sel) => {
        const el = document.querySelector(sel);
        return el && (path.includes(el) || el.contains(e.target));
      });
      if (!inside) {
        state.dialogOpen = false;
        render();
      }
    };
    window.addEventListener('pointerdown', state.pointerHandler, true);
  }
  if (!state.observer) {
    state.observer = new MutationObserver((mutations) => {
      const relevant = mutations.some((m) => !m.target.closest?.(OWN_SELECTOR));
      if (relevant) state.scheduleRender();
    });
    state.observer.observe(document.documentElement, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['class', 'style', 'data-dictation-view', 'data-above-composer-conversation-id'],
    });
  }
  if (!state.watchdogTimer) {
    // 宿主机停止推送或异常退出超过 7 秒自动销毁 DOM，绝不残留僵尸胶囊
    state.watchdogTimer = window.setInterval(() => {
      if (Date.now() - (state.heartbeatAt || 0) > 7000) {
        destroyRoot();
      }
    }, 1500);
  }

  render();
  return {
    ok: true,
    threadId: state.threadId || null,
    refreshRequestToken: state.refreshRequestToken || null,
    capsuleVisible: Boolean(document.querySelector('[data-wishbox-codex-capsule]')),
  };
})()
