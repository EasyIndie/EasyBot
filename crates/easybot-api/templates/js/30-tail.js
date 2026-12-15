// ─── Tab 切换 ──────────────────────────────────
// ─── 标签页注册表 ──────────────────────────────
let currentTab = 'overview';

const tabRegistry = {
  overview:  { load: loadOverview,        refresh: async () => { const sys = await refreshSystemInfo(); await refreshOverviewStats(sys); }, cleanup: null },
  metrics:   { load: loadMetrics,         refresh: () => loadMetrics(true), cleanup: null },
  logs:      { load: startLogPolling,     refresh: null,               cleanup: stopLogPolling },
  bots:      { load: loadBots,            refresh: loadBots,            cleanup: null },
  config:    { load: loadConfig,          refresh: loadConfig,          cleanup: null },
  sessions:  { load: loadSessions,        refresh: () => loadSessions(true), cleanup: null },
  messages:  { load: loadMessages,        refresh: loadMessages,        cleanup: null },
  plugins:   { load: loadPlugins,         refresh: loadPlugins,        cleanup: null },
  rules:     { load: loadRules,           refresh: loadRules,          cleanup: null },
  apikeys:   { load: loadApiKeys,         refresh: loadApiKeys,        cleanup: closeDebugPanel },
  apidocs:   { load: loadApiDocs,         refresh: loadApiDocs,        cleanup: null },
};

// 从 URL hash 解析 tab 名（如 #/logs → "logs"），非法值返回 null
function tabFromHash() {
  const m = location.hash.match(/^#\/?([a-z]+)$/);
  return m && tabRegistry[m[1]] ? m[1] : null;
}

// fromHash=true 时表示由 hashchange 触发，避免再次写 hash 造成循环
function switchTab(name, fromHash) {
  if (!tabRegistry[name]) name = 'overview';
  // 清理旧标签页
  if (tabRegistry[currentTab]?.cleanup) tabRegistry[currentTab].cleanup();
  // 取消旧标签页的未完成请求
  tabControllers[currentTab]?.abort();
  // 更新 active 状态
  document.querySelectorAll('.tab-btn').forEach(b => {
    const active = b.dataset.tab === name;
    b.classList.toggle('active', active);
    b.setAttribute('aria-selected', String(active));
    b.tabIndex = active ? 0 : -1;   // roving tabindex（ARIA tabs 约定）
  });
  document.querySelectorAll('.tab-content').forEach(c => c.classList.toggle('active', c.id === 'tab-' + name));
  sessionStorage.setItem('easybot_admin_tab', name);
  currentTab = name;
  // 同步 URL hash（深链，可刷新/收藏/前进后退）
  if (!fromHash && tabFromHash() !== name) location.hash = '#/' + name;
  // 移动端：滚动激活标签到可视区
  const activeBtn = document.querySelector('.tab-btn.active');
  if (activeBtn) activeBtn.scrollIntoView({ behavior: 'smooth', inline: 'center', block: 'nearest' });
  // 加载新标签页
  if (tabRegistry[name]?.load) tabRegistry[name].load();
}
document.querySelectorAll('.tab-btn').forEach(b => b.addEventListener('click', () => switchTab(b.dataset.tab)));

// 浏览器前进/后退或手动改 hash 时同步
window.addEventListener('hashchange', () => {
  const name = tabFromHash();
  if (name && name !== currentTab) switchTab(name, true);
});

// 登录后恢复 tab：优先 URL hash，其次 sessionStorage，最后 overview
function restoreTab() {
  const fromHash = tabFromHash();
  const saved = sessionStorage.getItem('easybot_admin_tab');
  switchTab(fromHash || (saved && tabRegistry[saved] ? saved : 'overview'));
}

// 键盘导航：← → 方向键切换标签页
document.getElementById('tabs-bar').addEventListener('keydown', (e) => {
  if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
    e.preventDefault();
    const tabs = [...document.querySelectorAll('.tab-btn')];
    const idx = tabs.findIndex(b => b.classList.contains('active'));
    const next = e.key === 'ArrowRight' ? (idx + 1) % tabs.length : (idx - 1 + tabs.length) % tabs.length;
    tabs[next]?.focus();
    switchTab(tabs[next]?.dataset.tab);
  }
});
// ─── WebSocket 事件驱动 ────────────────────────
let ws = null;
let wsReconnectTimer = null;
let wsReconnectDelay = 1; // 指数退避起始秒数

function wsStatus(color, label) {
  let el = document.getElementById('ws-status');
  if (!el) {
    el = document.createElement('span');
    el.id = 'ws-status';
    el.title = t('WebSocket 状态');
    document.querySelector('.header .right')?.prepend(el);
  }
  el.style.cssText = `display:inline-flex;align-items:center;gap:4px;font-size:11px;color:${color};margin-right:8px`;
  el.innerHTML = `<span style="width:8px;height:8px;border-radius:50%;background:${color};display:inline-block"></span>${label}`;
}

function connectWebSocket() {
  disconnectWebSocket();
  if (!apiKey) { console.log('[WS] No API key, skipping'); return; }
  wsStatus('var(--text-muted)', 'connecting');
  try {
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const url = proto + '//' + location.host + '/api/v1/ws';
    console.log('[WS] Connecting to', logSafe(url));
    ws = new WebSocket(url);
    ws.onopen = () => {
      console.log('[WS] Connected, sending auth');
      ws.send(JSON.stringify({ token: apiKey }));
    };
    ws.onmessage = (e) => {
      try {
        const msg = JSON.parse(e.data);
        // WS 帧只作**诊断**：任何「是否已登录」的判断都必须由服务端对 Bearer 的
        // HTTP 校验结果决定（`api()` 收到 401 统一回登录框）。用 WS 消息内容
        // 直接驱动 showLogin() 等于让一条消息充当安全判断（CodeQL
        // js/user-controlled-bypass），所以这里只更新连接状态指示。
        if (msg.type === 'auth_ok') {
          wsReconnectDelay = 1; // 连接健康，重置指数退避
          wsStatus('var(--success)', 'connected');
          return;
        }
        if (msg.type === 'auth_failed') {
          wsStatus('var(--danger)', 'unauthenticated');
          // 路径是静态常量：让服务端用同一把 key 判一次，401 时由 api() 回登录框
          api('/api/v1/bots?limit=1').catch(() => {});
          return;
        }
        if (msg.type === 'ping') {
          ws.send(JSON.stringify({ type: 'pong' }));
          return;
        }
        if (msg.type !== 'event') {
          console.log('[WS] Non-event msg:', logSafe(msg.type));
          return;
        }
        console.log('[WS] Event received:', logSafe(msg.event), logSafe(msg.data));
        handleGatewayEvent(msg);
      } catch (err) {
        console.error('[WS] Parse/handle error:', logSafe(err && err.message || err), logSafe(e.data));
      }
    };
    ws.onerror = (err) => {
      console.error('[WS] Connection error', err);
      wsStatus('var(--danger)', 'error');
    };
    ws.onclose = (ev) => {
      console.log('[WS] Closed code=' + ev.code + ' reason=' + logSafe(ev.reason));
      wsStatus('var(--text-muted)', 'disconnected');
      if (apiKey) {
        const delay = wsReconnectDelay * 1000;
        console.log('[WS] Reconnecting in ' + wsReconnectDelay + 's...');
        wsReconnectDelay = Math.min(wsReconnectDelay * 2, 30);
        wsReconnectTimer = setTimeout(connectWebSocket, delay);
      }
    };
  } catch (err) {
    console.error('[WS] Creation failed:', err);
    wsStatus('var(--danger)', 'error');
  }
}

function disconnectWebSocket() {
  if (wsReconnectTimer) { clearTimeout(wsReconnectTimer); wsReconnectTimer = null; }
  if (ws) { ws.onclose = null; ws.close(); ws = null; }
  wsReconnectDelay = 1; // 重置指数退避
  console.log('[WS] Disconnected');
  wsStatus('var(--text-muted)', 'disconnected');
}

function handleGatewayEvent(msg) {
  const evt = msg.event || '';
  console.log('[EVENT]', logSafe(evt), { currentTab });
  // Adapter 事件 → 刷新 Overview + 重新拉取列表。
  // 事件 payload 本身只携带 platform/health，不携带永久/瞬时分类与重试进度；
  // 重新拉取列表可让卡片正确区分"自动重连中"与"已永久停用"并显示重试信息。
  if (evt.startsWith('adapter.')) {
    if (currentTab === 'overview') refreshOverviewStats();
  }
  // 入站消息事件 → 直接渲染（避免与 MessagePersister 缓冲写入竞争）
  if (evt === 'message.inbound') {
    if (currentTab === 'overview') refreshOverviewStats();
    if (currentTab === 'sessions') tabRegistry.sessions.refresh();
    if (currentTab === 'messages') prependNewMessagesFromEvent(msg);
  }
  // 出站/失败/回调事件 → 通过 API 获取（已同步持久化，无竞争条件）
  if (evt === 'message.sent' || evt === 'message.failed' || evt === 'callback.received') {
    if (currentTab === 'overview') refreshOverviewStats();
    if (currentTab === 'sessions') tabRegistry.sessions.refresh();
    if (currentTab === 'messages') prependNewMessages();
  }
  // 配置变更 / Gateway 事件 → 刷新对应标签页
  if (evt === 'config.changed' && currentTab === 'config') tabRegistry.config.refresh();
  if ((evt === 'gateway.started' || evt === 'gateway.stopping') && currentTab === 'overview') refreshOverviewStats();
}


// ─── 登录 ──────────────────────────────────────
/**
 * 用 HttpOnly Cookie 里已有的管理会话恢复登录态。
 *
 * 为什么需要：管理会话只存**当前标签页内存**（刻意不落 localStorage），因此从文档页
 * 点「管理后台」打开新标签页时会落到登录框。`/admin/session` 用同浏览器共享的
 * HttpOnly Cookie 换回同一把 key —— 已登录的用户不必再输密码。
 */
async function restoreSessionFromCookie() {
  if (apiKey) return true;
  try {
    const res = await fetch('/admin/session', { credentials: 'same-origin', cache: 'no-store' });
    if (!res.ok) return false;
    const data = await res.json();
    if (!data || !data.key) return false;
    setKey(data.key);
    return true;
  } catch (_) {
    return false;
  }
}

function enterAdmin() {
  // 先释放密码框焦点（macOS Chrome 的 Secure Event Input 会禁用所有第三方输入法），
  // 再隐藏浮层；同时清空输入，避免密码在 DOM 里滞留。
  releaseSecureEventInput();
  const passwordInput = document.getElementById('login-password');
  if (passwordInput) passwordInput.value = '';
  document.getElementById('login-overlay').style.display = 'none';
  document.getElementById('logout-btn').style.display = 'block';
  const passwordBtn = document.getElementById('admin-password-btn');
  if (passwordBtn) passwordBtn.style.display = 'inline-flex';
  restoreTab();
  connectWebSocket();
}

function initAuth() {
  if (apiKey) {
    // 验证已有 key（复用 enterAdmin，避免两处各写一遍显示逻辑）
    api('/api/v1/bots?limit=1').then(enterAdmin).catch(() => showLogin());
    return;
  }
  // 没有内存 key：先看 Cookie 里有没有仍然有效的管理会话（跨标签页 / 从文档页跳来）
  restoreSessionFromCookie().then((restored) => {
    if (restored) {
      enterAdmin();
    } else {
      showLogin();
    }
  });
}

document.getElementById('login-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const password = document.getElementById('login-password').value;
  if (!password) return;
  const btn = document.getElementById('login-btn');
  const err = document.getElementById('login-error');
  err.style.display = 'none';
  err.className = 'login-error-msg';
  btn.disabled = true;
  btn.textContent = t('登录中...');
  try {
    const res = await fetch('/admin/login', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ password }),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data.error?.message || data.message || t('登录失败'));
    setKey(data.key);
    // 成功登录后立即复位按钮，避免下次回到登录页时停在「登录中…」
    resetLoginForm();
    enterAdmin();
  } catch (e) {
    clearKey();
    err.textContent = t('登录失败：') + e.message;
    err.style.display = 'block';
    err.classList.add('shake');
    setTimeout(() => err.classList.remove('shake'), 400);
    btn.disabled = false;
    btn.textContent = t('登录');
  }
});

// ─── 修改管理后台密码 ──────────────────────────
function openAdminPasswordModal() {
  const modal = document.getElementById('admin-password-modal');
  if (!modal) return;
  for (const id of ['admin-password-current', 'admin-password-new', 'admin-password-confirm']) {
    const el = document.getElementById(id);
    if (el) el.value = '';
  }
  const error = document.getElementById('admin-password-error');
  if (error) error.textContent = '';
  modal.style.display = 'flex';
  document.body.style.overflow = 'hidden';
  document.getElementById('admin-password-current')?.focus();
}

function closeAdminPasswordModal() {
  const modal = document.getElementById('admin-password-modal');
  if (!modal) return;
  // 关闭前先 blur：隐藏 display:none 不保证触发 blur，
  // 而 macOS Chrome 会因此继续持有 Secure Event Input（第三方输入法全挂）
  releaseSecureEventInput();
  modal.style.display = 'none';
  document.body.style.overflow = '';
  for (const id of ['admin-password-current', 'admin-password-new', 'admin-password-confirm']) {
    const el = document.getElementById(id);
    if (el) el.value = '';
  }
}

async function submitAdminPassword(button) {
  const current = document.getElementById('admin-password-current').value;
  const next = document.getElementById('admin-password-new').value;
  const confirm = document.getElementById('admin-password-confirm').value;
  const errorEl = document.getElementById('admin-password-error');
  const fail = msg => { if (errorEl) errorEl.textContent = msg; };

  if (!current) return fail(t('请输入当前密码'));
  if (next.length < 8) return fail(t('新密码至少 8 个字符'));
  if (next !== confirm) return fail(t('两次输入的新密码不一致'));
  if (next === current) return fail(t('新密码不能与当前密码相同'));

  const key = 'admin:password';
  if (!beginAction(key, button, t('保存中…'))) return;
  try {
    await api('/api/v1/admin/password', {
      method: 'POST',
      body: { current_password: current, new_password: next },
    });
    closeAdminPasswordModal();
    showToast(t('密码已更新，请用新密码重新登录'), 'success');
    // 后端已注销所有管理会话：前端回到登录页（登录按钮必须可点，否则要刷新页面）
    clearKey();
    resetLoginForm();
    document.querySelectorAll('#ov-stats, #bots-content, #sessions-content').forEach(e => { e.innerHTML = ''; });
    setTimeout(showLogin, 600);
  } catch (e) {
    fail(e.message || t('修改失败'));
  } finally {
    endAction(key, button);
  }
}

document.getElementById('logout-btn').addEventListener('click', async () => {
  try { await api('/api/v1/admin/logout', { method: 'POST' }); } catch (_) { /* local logout still proceeds */ }
  clearKey();
  releaseSecureEventInput();
  // Reset tab contents
  document.querySelectorAll('#ov-stats, #bots-content, #sessions-content').forEach(e => e.innerHTML = '');
  showLogin();
});


// ─── Error monitoring ─────────────────────────
window.onerror = (msg, url, line, col, err) => {
  console.error('[Frontend Error]', msg, `at ${url}:${line}:${col}`, err?.stack || '');
};
window.addEventListener('unhandledrejection', e => {
  console.error('[Unhandled Promise]', e.reason?.message || e.reason, e.reason?.stack || '');
});

// ─── Initialize ────────────────────────────────
// 静态标记先本地化（布局里的 data-i18n*），再挂语言下拉，最后进入登录流程：
// 这样「已登录」页面上第一帧就是正确语言，不会有中英混排的闪烁。
applyStaticI18n();
initLocaleSwitcher();
document.getElementById('metrics-refresh').addEventListener('click', () => loadMetrics(true));
initAuth();

// 改密弹窗事件（元素在 DOM 末尾，脚本执行时已存在）
document.getElementById('admin-password-btn')?.addEventListener('click', openAdminPasswordModal);
document.getElementById('admin-password-close')?.addEventListener('click', closeAdminPasswordModal);
document.getElementById('admin-password-cancel')?.addEventListener('click', closeAdminPasswordModal);
document.getElementById('admin-password-modal')?.addEventListener('click', e => {
  if (e.target.id === 'admin-password-modal') closeAdminPasswordModal();
});
document.getElementById('admin-password-save')?.addEventListener('click', e => submitAdminPassword(e.currentTarget));
document.getElementById('admin-password-confirm')?.addEventListener('keydown', e => {
  if (e.key === 'Enter') submitAdminPassword(document.getElementById('admin-password-save'));
});
