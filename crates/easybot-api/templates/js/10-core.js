const LS_KEY = 'easybot_api_key';
// Privileged credentials remain in memory only. Reload requires a new login.
let apiKey = '';
// Admin authentication uses a short-lived, memory-only session returned by password login.

function setKey(k) { apiKey = k; }
function clearKey() { apiKey = ''; sessionStorage.removeItem(LS_KEY); }


/**
 * 把登录表单恢复到「可以输入密码并点击」的初始状态。
 *
 * 为什么需要单独一个函数：登录提交时按钮被置为 `disabled` + 「登录中…」，
 * 只有**失败**分支才复位；成功登录时浮层被隐藏，按钮就一直是「登录中…」。
 * 之后若回到登录页（退出登录、改密码后强制重登、会话过期），
 * 用户看到的是一个点不动的按钮，必须刷新页面才能登录。
 */
function resetLoginForm() {
  const btn = document.getElementById('login-btn');
  if (btn) {
    btn.disabled = false;
    btn.textContent = t('登录');
  }
  const input = document.getElementById('login-password');
  if (input) input.value = '';
  const err = document.getElementById('login-error');
  if (err) {
    err.style.display = 'none';
    err.className = 'login-error-msg';
    err.textContent = '';
  }
}

/**
 * 复制文本到剪贴板（兼容**非安全上下文**）。
 *
 * 关键点：`navigator.clipboard` 只在安全上下文可用（HTTPS 或 localhost）。
 * 管理后台经常通过 `http://192.168.x.x:18080` 在局域网访问，这时它是 `undefined`
 * —— 之前所有复制按钮都会直接提示「浏览器不支持剪贴板」并放弃。
 *
 * 回退顺序：
 * 1. 异步 Clipboard API（安全上下文，且需要用户手势）；
 * 2. `document.execCommand('copy')` + 临时 textarea（已废弃，但非安全上下文仍可用，
 *    主流浏览器都支持）；
 * 3. 都失败才 reject，让调用方提示用户手动选择。
 */
function copyTextToClipboard(text) {
  const value = String(text);
  if (navigator.clipboard?.writeText && window.isSecureContext) {
    return navigator.clipboard.writeText(value).catch(() => legacyCopyText(value));
  }
  return legacyCopyText(value);
}

/** 兼容路径：临时 textarea + 选中 + `execCommand('copy')`。 */
function legacyCopyText(text) {
  return new Promise((resolve, reject) => {
    const area = document.createElement('textarea');
    area.value = text;
    // 只读避免移动端弹键盘；固定定位到视口外避免页面跳动
    area.setAttribute('readonly', '');
    area.style.position = 'fixed';
    area.style.top = '-1000px';
    area.style.left = '-1000px';
    area.style.opacity = '0';
    document.body.appendChild(area);
    const previousFocus = document.activeElement;
    let ok = false;
    try {
      area.select();
      area.setSelectionRange(0, text.length);
      ok = document.execCommand('copy');
    } catch (_) {
      ok = false;
    } finally {
      area.remove();
      if (previousFocus && typeof previousFocus.focus === 'function') previousFocus.focus();
    }
    if (ok) resolve();
    else reject(new Error('execCommand copy rejected'));
  });
}

/**
 * 复制文本到剪贴板，并在按钮上给 1.2s 的「已复制」反馈。
 *
 * 复制值里可能带冒号（`bot_id:chat_id` 形式的 Target），所以不做任何改写：
 * 用户拿到的就是可以直接填进 `target` 字段的那一串。
 */
function copyWithFeedback(el, text, label = t('已复制')) {
  if (!el || text === undefined || text === null) return;
  const done = () => {
    const original = el.innerHTML;
    el.innerHTML = icon('check', { size: 12 }) + label;
    el.style.color = 'var(--success, #22c55e)';
    setTimeout(() => {
      el.innerHTML = original;
      el.style.color = '';
    }, 1200);
  };
  copyTextToClipboard(text).then(done).catch(() => {
    showToast(t('复制失败，请手动选择文本'), 'error');
  });
}

/**
 * 日志脱敏：把来自服务端/URL 的值压成**单行**并截断。
 *
 * 目的有两个：
 * 1. devtools / 远端控制台里不会被值里夹带的换行、控制字符伪造出「另一行日志」
 *    （CodeQL `js/log-injection` 报的正是这类拼进 console 的污染值）；
 * 2. 事件负载可能很大，截断避免把整包 JSON 刷进控制台。
 */
function logSafe(value, max = 200) {
  let text;
  if (typeof value === 'string') {
    text = value;
  } else {
    try {
      text = JSON.stringify(value);
    } catch (_) {
      text = String(value);
    }
  }
  // 控制字符（含 \r \n \t \u0000-\u001f）与 DEL 一律替换成空格
  return String(text).replace(/[\u0000-\u001f\u007f]+/g, ' ').slice(0, max);
}

/**
 * 显式释放密码框焦点（macOS Chrome 的 Secure Event Input 问题）。
 *
 * 背景：macOS 上只要持有 Secure Event Input，**所有第三方输入法会系统级失效**。
 * Chrome 在密码框获得焦点时启用 SEI；若元素随后被隐藏（`display:none` 的浮层/
 * 弹窗）而没有触发 blur，Chrome 可能长期持有 SEI —— 表现就是「打开本页面后中文
 * 输入法不能用，关掉标签页才恢复」（EasyInputMethod 的 HANDOFF 记录过同样的现象，
 * ioreg 里能看到 `kCGSSessionSecureInputPID` 指向 Google Chrome）。
 *
 * 因此：所有「不再需要密码输入」的时机都调用本函数，而不是依赖隐式 blur。
 */
function releaseSecureEventInput() {
  const active = document.activeElement;
  if (!active) return;
  const tag = active.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA') {
    // 只对密码/敏感输入处理：普通输入框失焦会打断用户正在输入的内容
    if (tag === 'INPUT' && active.type !== 'password') return;
    active.blur();
  }
}

// 切到后台 / 窗口失焦时也释放：后台标签页留着密码框焦点是最容易踩的坑
document.addEventListener('visibilitychange', () => {
  if (document.hidden) releaseSecureEventInput();
});
window.addEventListener('blur', releaseSecureEventInput);

// ─── API 请求包装 ──────────────────────────────
function showLogin() {
  // 已显示登录框时不再重复重置（防止轮询 401 打断输入）
  const overlay = document.getElementById('login-overlay');
  if (overlay.style.display === 'flex') return;
  clearKey();
  sessionStorage.removeItem('easybot_admin_tab');
  disconnectWebSocket();
  stopLogPolling();
  overlay.style.display = 'flex';
  document.getElementById('logout-btn').style.display = 'none';
  resetLoginForm();
}

/**
 * 统一 API 调用。
 *
 * `body` 既接受**对象**（这里统一序列化），也接受**已序列化的字符串**
 * （调用方自己 `JSON.stringify` 过的）。
 *
 * 历史坑：早先这里无条件 `JSON.stringify(body)`，而部分调用点传的是已序列化
 * 字符串 → 双重编码，服务端报
 * `invalid type: string "{\"id\":...}", expected struct CreateBotRequest`。
 * 「创建/编辑 bot」「发送测试消息」「安装插件」都因此直接失败。
 */
async function api(path, opts = {}) {
  const { method = 'GET', body, signal } = opts;
  const headers = { 'Authorization': `Bearer ${apiKey}` };
  if (body) headers['Content-Type'] = 'application/json';
  const payload = (body === undefined || body === null)
    ? undefined
    : (typeof body === 'string' ? body : JSON.stringify(body));
  const res = await fetch(path, { method, headers, body: payload, signal });
  if (res.status === 401 && !path.includes('/admin/login')) {
    showLogin();
    throw new Error(t('未授权，请重新登录'));
  }
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch (_) { data = { message: text }; }
  if (!res.ok) {
    const info = data?.error;
    const raw = info?.message || data?.message || res.statusText;
    // 服务端结构化错误（code + details.messageKey/params）优先按当前语言翻译；
    // 旧版/无 details 时整句命中目录则翻译，否则原样展示（不吞掉服务端信息）。
    const err = new Error(tServer(raw, info?.details));
    err.status = res.status;
    err.code = info?.code;
    err.details = info?.details;
    err.rawMessage = raw;
    throw err;
  }
  return data;
}

// AbortController 管理：切换标签页时取消未完成的请求
const tabControllers = {};
function getTabController(name) {
  tabControllers[name]?.abort();
  tabControllers[name] = new AbortController();
  return tabControllers[name].signal;
}

// 统一防重复提交与动态弹窗管理。
// 读操作可以并发，写操作和弹窗创建必须按业务键串行。
const pendingActions = new Set();
const openingModals = new Set();

function beginAction(key, button, busyText) {
  if (pendingActions.has(key)) return false;
  pendingActions.add(key);
  if (button) {
    button.disabled = true;
    if (busyText) {
      button.dataset.actionOriginalText = button.textContent;
      button.textContent = busyText;
    }
  }
  return true;
}

function endAction(key, button) {
  pendingActions.delete(key);
  if (button) {
    button.disabled = false;
    if (button.dataset.actionOriginalText) {
      button.textContent = button.dataset.actionOriginalText;
      delete button.dataset.actionOriginalText;
    }
  }
}

function beginModal(key) {
  if (openingModals.has(key) || document.querySelector(`[data-modal-key="${CSS.escape(key)}"]`)) return false;
  openingModals.add(key);
  return true;
}

function finishModal(key) {
  openingModals.delete(key);
}

// ─── 公共渲染工具 ──────────────────────────────

// 统一消息行渲染（纯函数 msgTypeLabel / *BadgeClass / escapeHtml 见 utils.js）

// 消息的路由身份解析见 04-targets.js 的 routingBotId()（唯一实现）。
function renderMessageRow(m) {
  const tr = document.createElement('tr');
  tr.style.cursor = 'pointer';
  const role = m.role || 'User';
  const typeLabel = msgTypeLabel(m.raw_data);
  const botId = messageBotId(m);
  tr.innerHTML = th`<td style="font-size:11px;color:var(--text-muted);white-space:nowrap">${new Date(m.timestamp).toLocaleTimeString()}</td>
    <td style="font-size:12px;font-family:var(--font-mono)" title="bot 实例（路由身份）">${escapeHtml(botId)}</td>
    <td><span class="badge ${platformBadgeClass(m.platform)}">${escapeHtml(String(m.platform || ''))}</span></td>
    <td style="font-size:12px">${escapeHtml(String(m.chat_id || ''))}</td>
    <td><span class="badge ${msgRoleBadgeClass(role)}">${escapeHtml(String(role))}</span></td>
    <td><span class="badge ${msgTypeBadgeClass(m.raw_data)}">${escapeHtml(String(typeLabel))}</span></td>
    <td style="font-size:12px;color:var(--text-muted);max-width:300px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${escapeHtml(String(m.text || '').substring(0, 80))}</td>
    <td><button class="btn btn-sm btn-reply" title="回复该会话">回复</button></td>`;
  tr.querySelector('.btn-reply').addEventListener('click', e => {
    e.stopPropagation();
    // 回复目标的**首段是 bot id**（路由身份），不是平台名。
    // 同平台多实例时用 platform 会投到错误实例或直接被拒（issue：接收正常、回复报错）。
    const target = botId + ':' + m.chat_id;
    document.getElementById('msg-target').value = target;
    const textarea = document.getElementById('msg-text');
    textarea.focus();
    textarea.scrollIntoView({ behavior: 'smooth', block: 'center' });
    showToast(t('已填充回复目标: ') + target, 'info');
  });
  tr.addEventListener('click', () => showDetailModal(t('消息详情'), m));
  return tr;
}

// （状态徽章 / 文本格式化纯函数见 utils.js）

// （平台/会话类型/角色徽章 class、进度条 HTML 见 utils.js）

// ─── Toast 通知 ──────────────────────────────
function showToast(message, type = 'info') {
  const container = document.getElementById('toast-container');
  const toast = document.createElement('div');
  toast.className = `toast toast-${type}`;
  toast.textContent = message;
  container.appendChild(toast);
  setTimeout(() => {
    toast.classList.add('removing');
    toast.addEventListener('animationend', () => toast.remove());
  }, 3000);
}

// ─── Modal 详情弹窗 ───────────────────────────
function showDetailModal(title, data) {
  document.getElementById('modal-title').textContent = title;
  document.getElementById('modal-body').textContent = typeof data === 'string' ? data : JSON.stringify(data, null, 2);
  document.getElementById('detail-modal').style.display = 'flex';
  document.body.style.overflow = 'hidden';
}
function closeModal() {
  // 通用弹窗里可能有 type=password 的输入（如 bot token）；
  // 关闭前显式 blur，避免 macOS Chrome 继续持有 Secure Event Input
  releaseSecureEventInput();
  document.getElementById('detail-modal').style.display = 'none';
  document.body.style.overflow = '';
}

// ─── 通用确认 / 输入对话框（替代原生 confirm/prompt，可样式化可测试）───
// 返回值：confirm 模式 → Promise<boolean>；prompt 模式 → Promise<string|null>（取消为 null）
function openDialog({ title, message, inputValue, confirmText = t('确定'), danger = false }) {
  return new Promise(resolve => {
    const overlay = document.createElement('div');
    overlay.className = 'modal-overlay';
    overlay.dataset.modalKey = 'dialog';
    overlay.style.display = 'flex';
    const isPrompt = inputValue !== undefined;
    const inputHtml = isPrompt
      ? `<input type="text" id="dialog-input" value="${escapeHtml(inputValue)}" style="width:100%;margin-top:12px">`
      : '';
    overlay.innerHTML = th`
      <div class="modal-card" style="max-width:440px">
        <div class="modal-header"><h3>${escapeHtml(title)}</h3></div>
        <div style="padding:16px 20px">
          <div style="font-size:13px;line-height:1.7;color:var(--text-secondary);white-space:pre-wrap">${escapeHtml(message || '')}</div>
          ${inputHtml}
        </div>
        <div style="display:flex;justify-content:flex-end;gap:8px;padding:12px 20px;border-top:1px solid var(--border-muted)">
          <button class="btn" data-dialog="cancel">取消</button>
          <button class="btn ${danger ? 'btn-danger' : 'btn-primary'}" data-dialog="ok">${escapeHtml(confirmText)}</button>
        </div>
      </div>`;
    document.body.appendChild(overlay);
    const input = overlay.querySelector('#dialog-input');
    const okBtn = overlay.querySelector('[data-dialog="ok"]');
    const finish = value => {
      overlay.remove();
      document.removeEventListener('keydown', onKey);
      resolve(value);
    };
    const ok = () => finish(isPrompt ? (input ? input.value : '') : true);
    const cancel = () => finish(isPrompt ? null : false);
    const onKey = e => {
      if (e.key === 'Escape') cancel();
      else if (e.key === 'Enter' && document.activeElement !== overlay.querySelector('[data-dialog="cancel"]')) ok();
    };
    overlay.querySelector('[data-dialog="cancel"]').onclick = cancel;
    okBtn.onclick = ok;
    overlay.addEventListener('click', e => { if (e.target === overlay) cancel(); });
    document.addEventListener('keydown', onKey);
    (input || okBtn).focus();
    if (input) input.select();
  });
}

function confirmDialog(message, opts = {}) {
  return openDialog({ title: opts.title || t('确认操作'), message, confirmText: opts.confirmText, danger: opts.danger });
}

function promptDialog(title, initialValue = '', opts = {}) {
  return openDialog({ title, message: opts.message || '', inputValue: initialValue, confirmText: opts.confirmText });
}

// ESC 关闭 + 点击遮罩关闭
document.addEventListener('keydown', e => { if (e.key === 'Escape') { closeCreateDialog(); closeModal(); } });
document.getElementById('detail-modal').addEventListener('click', e => { if (e.target === e.currentTarget) closeModal(); });
// 关闭按钮：CSP 收紧后不能再写 inline onclick，这里绑定一次
document.getElementById('modal-close')?.addEventListener('click', closeModal);


