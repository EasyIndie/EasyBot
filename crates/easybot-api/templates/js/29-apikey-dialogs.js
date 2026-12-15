/* global debugWs, debugLog -- 定义在 28-apikeys.js（同一
   拼接脚本里的全局作用域），这里只使用不重新声明，否则会遮蔽那份状态。 */

// ─── 创建对话框（单页布局，模板 + 配置同一页面） ──

// 服务端角色模板与当前选中角色（仅本文件读写，避免跨文件赋值触发 CodeQL 未声明告警）
let activeKeyTemplates = [];
let selectedRole = null;

function buildPermHtml() {
  const permGroups = [
    { id: 'all', title: t('全部权限'), items: ['*'] },
    { id: 'messages', title: t('消息'), items: ['messagesread', 'messagessend'] },
    { id: 'platform', title: t('平台 / bot'), items: ['adaptersread', 'adaptersmanage'] },
    { id: 'config', title: t('配置'), items: ['configread', 'configwrite'] },
    { id: 'sessions', title: t('会话'), items: ['sessionsread', 'sessionsmanage'] },
    { id: 'plugins', title: t('插件'), items: ['pluginsread', 'pluginsmanage'] },
    { id: 'other', title: t('其他'), items: ['websocketconnect', 'apikeysmanage', 'metricsread', 'auditread'] },
  ];
  let html = '';
  for (const group of permGroups) {
    const dotColor = PERM_GROUP_COLORS[group.id] || '#6e7681';
    let itemsHtml = '';
    for (const p of group.items) {
      const starAttr = p === '*' ? 'data-action="star-permission"' : '';
      itemsHtml += `<label><input type="checkbox" class="perm-item" value="${p}" ${starAttr}><span>${p}</span></label>`;
    }
    html += `<div class="cg-group"><div class="cg-group-title"><span class="cg-dot" style="background:${dotColor}"></span>${group.title}</div><div class="cg-items">${itemsHtml}</div></div>`;
  }
  return html;
}

async function showCreateDialog() {
  const modalKey = 'create-api-key';
  if (!beginModal(modalKey)) return;
  selectedRole = null;
  activeKeyTemplates = await loadKeyRoleTemplates();
  const overlay = document.createElement('div');
  overlay.className = 'modal-overlay';
  overlay.dataset.modalKey = modalKey;
  overlay.style.display = 'flex';

  let templateCards = activeKeyTemplates.map((tpl, i) => `
    <div class="template-card" data-idx="${i}" data-action="select-template">
      <div class="tpl-icon">${icon(tpl.icon, { size: 18 })}</div>
      <div class="tpl-name">${escapeHtml(tpl.name)}</div>
      <div class="tpl-desc">${escapeHtml(tpl.desc)}</div>
    </div>
  `).join('');

  overlay.innerHTML = th`
    <div class="modal-card" style="max-width:680px;max-height:90vh;overflow-y:auto">
      <div class="modal-header">
        <h3>${icon('key')} 创建 API Key</h3>
        <button class="modal-close" data-action="close-create">&times;</button>
      </div>
      <div style="padding:20px" id="create-form-area">
        <p style="color:var(--text-muted);margin-bottom:8px;font-size:13px">选择场景模板（点击快速填充配置）：</p>
        <div class="template-grid" id="template-list">${templateCards}</div>

        <div class="form-group">
          <label>名称 <span style="color:var(--danger)">*</span></label>
          <input type="text" id="create-key-name" placeholder="例如: 客服机器人">
        </div>

        <div class="form-group">
          <label>每分钟请求配额（留空表示不设置 Key 级配额）</label>
          <input type="number" id="create-key-rpm" min="1" max="1000000" placeholder="例如: 600">
        </div>

        <div class="form-group">
          <label>权限（选 <code>*</code> = 全部）</label>
          <div id="create-permissions" class="checkbox-grid">${buildPermHtml()}</div>
        </div>

        <button class="btn btn-primary" id="create-key-submit" data-action="submit-create" style="width:100%;margin-top:4px">${icon('check')} 创建 API Key</button>
      </div>

      <div id="create-result" style="display:none;padding:20px">
        <div style="text-align:center;padding:8px 0">
          <p style="margin-bottom:8px;color:var(--success)">${icon('checkCircle', { size: 32 })}</p>
          <p style="color:var(--text-muted);font-size:13px">API Key 创建成功！请立即复制并妥善保管。</p>
        </div>
        <div class="key-result-box">
          <div class="key-warn">${icon('alert', { size: 13 })} 密钥只显示一次，关闭后无法再次查看</div>
          <div class="key-value" id="create-result-key"></div>
          <div class="key-actions">
            <button class="btn btn-primary" data-action="copy-result-key">${icon('copy')} 复制密钥</button>
            <button class="btn" data-action="debug-with-new-key">${icon('search')} 调试验证</button>
          </div>
        </div>
        <div style="margin-top:12px;padding:12px;border:1px solid var(--border-muted);border-radius:8px;background:var(--bg-subtle)">
          <div style="font-size:13px;font-weight:600;margin-bottom:4px">下一步：配置 Target 授权</div>
          <div style="color:var(--text-muted);font-size:12px;margin-bottom:10px">API Key 只负责身份认证。当前 Subject 尚未授权任何平台或群组，客户端默认无法读取或发送业务数据。</div>
          <button class="btn btn-primary" data-action="grants-for-created-key">${icon('shield')} 配置 Target 授权</button>
        </div>
        <div style="display:flex;gap:8px;margin-top:8px">
          <button class="btn" data-action="reset-create" style="flex:1">${icon('refresh')} 再创建一个</button>
          <button class="btn" data-action="close-create-refresh" style="flex:1">完成</button>
        </div>
      </div>
    </div>
  `;

  document.body.appendChild(overlay);
  document.body.style.overflow = 'hidden';

  // 默认选中"自定义"（服务端角色列表里自定义在最后；回退模板是索引 5）
  const customIdx = activeKeyTemplates.findIndex(tpl => !tpl.role && tpl.name === t('自定义'));
  selectTemplate(customIdx >= 0 ? customIdx : activeKeyTemplates.length - 1);
  finishModal(modalKey);
}

// 当前选中的模板索引（-1 = 未选中）
let selectedTemplateIdx = -1;

function selectTemplate(idx) {
  selectedTemplateIdx = idx;
  const tpl = activeKeyTemplates[idx] || { name: '', desc: '', icon: 'key', permissions: [], role: null };
  selectedRole = tpl.role || null;

  // 高亮选中
  document.querySelectorAll('.template-card').forEach((c, i) => {
    c.classList.toggle('selected', i === idx);
  });

  // 隐藏结果区（如果之前创建过），显示表单区
  const resultArea = document.getElementById('create-result');
  const formArea = document.getElementById('create-form-area');
  if (resultArea) resultArea.style.display = 'none';
  if (formArea) formArea.style.display = 'block';

  // 填充名称（角色卡片不预填名称）
  const nameInput = document.getElementById('create-key-name');
  if (nameInput) nameInput.value = (!tpl.role && tpl.name !== t('自定义')) ? tpl.name : '';

  // 应用权限预设
  document.querySelectorAll('.perm-item').forEach(cb => {
    cb.checked = tpl.permissions.includes(cb.value);
    // 手动修改权限 → 退化为自定义（提交时走 permissions）
    cb.onchange = () => {
      if (selectedRole) {
        selectedRole = null;
        document.querySelectorAll('.template-card').forEach(c => c.classList.remove('selected'));
      }
    };
  });
  onStarPermissionChange(); // 同步 * 的禁用状态

  // 绑定创建提交
  const submitBtn = document.getElementById('create-key-submit');
  if (submitBtn) { submitBtn.onclick = submitCreateKey; submitBtn.disabled = false; submitBtn.innerHTML = icon('check') + ' ' + t('创建 API Key'); }
}

function resetCreateForm() {
  document.getElementById('create-result').style.display = 'none';
  document.getElementById('create-form-area').style.display = 'block';
  const customIdx = activeKeyTemplates.findIndex(tpl => !tpl.role && tpl.name === t('自定义'));
  selectTemplate(customIdx >= 0 ? customIdx : activeKeyTemplates.length - 1);
}

function onStarPermissionChange() {
  const starChecked = document.querySelector('.perm-item[value="*"]')?.checked;
  document.querySelectorAll('.perm-item').forEach(cb => {
    if (cb.value !== '*') {
      cb.disabled = starChecked;
      if (starChecked) cb.checked = false;
    }
  });
}

async function openDebugWithNewKey() {
  if (!lastCreatedKeyId || !lastCreatedKey) {
    showToast(t('当前没有可调试的新 API Key'), 'error');
    return;
  }
  closeCreateDialog(false);
  if (currentTab !== 'apikeys') switchTab('apikeys');
  await loadApiKeys();
  const created = {
    id: lastCreatedKeyId,
    name: lastCreatedKeyName,
    prefix: lastCreatedKey.slice(0, 8),
    subject_id: lastCreatedSubjectId,
    permissions: lastCreatedPermissions,
  };
  await openDebugPanel(created);
}

let lastCreatedKeyId = '';
let lastCreatedKey = '';
let lastCreatedSubjectId = '';
let lastCreatedKeyName = '';
let lastCreatedPermissions = [];

async function submitCreateKey() {
  const name = document.getElementById('create-key-name').value.trim();
  if (!name) {
    document.getElementById('create-key-name').style.borderColor = 'var(--danger)';
    showToast(t('请输入名称'), 'error');
    return;
  }
  document.getElementById('create-key-name').style.borderColor = '';

  const permissions = [...document.querySelectorAll('.perm-item:checked')].map(cb => cb.value);
  if (!permissions.length) {
    showToast(t('请至少选择一个权限'), 'error');
    return;
  }
  const quotaInput = document.getElementById('create-key-rpm').value.trim();
  const requests_per_minute = quotaInput === '' ? null : Number(quotaInput);
  if (requests_per_minute !== null && (!Number.isInteger(requests_per_minute) || requests_per_minute < 1 || requests_per_minute > 1000000)) {
    showToast(t('每分钟请求配额必须是 1 到 1000000 之间的整数'), 'error');
    return;
  }

  const btn = document.getElementById('create-key-submit');
  if (!beginAction('api-key-create', btn, t('创建中...'))) return;

  try {
    const payload = { name, requests_per_minute };
    if (selectedRole) payload.role = selectedRole;
    else payload.permissions = permissions;
    const result = await api('/api/v1/api-keys', {
      method: 'POST',
      body: payload,
    });
    lastCreatedKeyId = result.id || '';
    lastCreatedKey = result.key || '';
    lastCreatedSubjectId = result.subject_id || '';
    lastCreatedKeyName = name;
    lastCreatedPermissions = Array.isArray(result.permissions) ? result.permissions : permissions;
    if (lastCreatedKeyId && lastCreatedKey) sessionRawApiKeys.set(lastCreatedKeyId, lastCreatedKey);
    document.getElementById('create-form-area').style.display = 'none';
    document.getElementById('create-result').style.display = 'block';
    document.getElementById('create-result-key').textContent = lastCreatedKey;
    endAction('api-key-create', btn);
  } catch (e) {
    showToast(t('创建失败: ') + e.message, 'error');
    endAction('api-key-create', btn);
  }
}

function openTargetGrantsForCreatedKey() {
  if (!lastCreatedSubjectId) {
    showToast(t('创建响应缺少 subject_id，无法配置 Target 授权'), 'error');
    return;
  }
  showTargetGrantsDialog(lastCreatedSubjectId, lastCreatedKeyName || t('新 API Key'));
}

function copyResultKey() {
  if (!lastCreatedKey) return;
  copyTextToClipboard(lastCreatedKey).catch(() => {});
  showToast(t('密钥已复制到剪贴板'), 'success');
}

function closeCreateDialog(refresh = true) {
  const overlay = document.querySelector('[data-modal-key="create-api-key"]');
  if (!overlay) return;
  overlay.remove();
  document.body.style.overflow = '';
  if (refresh) loadApiKeys(); // 退出时自动刷新列表
}

function closeCreateDialogAndRefresh() {
  closeCreateDialog();
}

// ─── 吊销 Key ──────────────────────────────────

async function revokeApiKey(id, name, button) {
  const actionKey = `api-key-revoke:${id}`;
  if (!beginAction(actionKey, button, t('处理中...'))) return;
  const isDev = name === 'dev';
  const msg = isDev
    ? tf`这是主管理 Key（${name}），确认吊销？此操作不可撤销！`
    : tf`确定吊销 Key [${name}]？此操作不可撤销！`;
  try {
    if (!(await confirmDialog(msg, { title: t('吊销 API Key'), danger: true, confirmText: t('吊销') }))) return;
    await api(`/api/v1/api-keys/${id}`, { method: 'DELETE' });
    sessionRawApiKeys.delete(String(id));
    showToast(tf`Key [${name}] 已吊销`, 'success');
    loadApiKeys();
  } catch (e) {
    showToast(t('吊销失败: ') + e.message, 'error');
  } finally {
    endAction(actionKey, button);
  }
}

async function deleteApiKey(id, name, button) {
  const actionKey = `api-key-purge:${id}`;
  if (!beginAction(actionKey, button, t('处理中...'))) return;
  try {
    if (!(await confirmDialog(tf`确定永久删除 Key [${name}]？此操作不可撤销！`, { title: t('永久删除'), danger: true, confirmText: t('删除') }))) return;
    await api(`/api/v1/api-keys/${id}/purge`, { method: 'DELETE' });
    sessionRawApiKeys.delete(String(id));
    showToast(tf`Key [${name}] 已永久删除`, 'success');
    loadApiKeys();
  } catch (e) {
    showToast(t('删除失败: ') + e.message, 'error');
  } finally {
    endAction(actionKey, button);
  }
}

// ─── 调试面板（内联在该 Key 行下方；不需要明文 Key）──────────────
//
// 设计要点（用户要求 2）：
// 1. **点在哪个条目就调试哪个**：面板插在该 `<tr>` 之后，而不是页面底部一个
//    游离的浮层 —— 面板与条目的关联必须一眼可见；
// 2. **不让用户填 Key**：明文只在创建时返回一次，历史 Key 服务端也不持有；
//    让用户把生产密钥粘进浏览器既是泄漏面也不可用。判定改由服务端模拟
//    （`POST /api/v1/api-keys/{id}/debug`），权限规则与真实鉴权同一张表；
// 3. **事件观察**用管理会话 + `as_key_id`：服务端改用被调试 Key 的
//    subject/权限过滤事件，所以「这个 Key 能收到什么」依然可验证。

const DEBUG_SIM_PATHS = [
  ['GET', '/api/v1/health'],
  ['GET', '/api/v1/sessions'],
  ['GET', '/api/v1/messages'],
  ['POST', '/api/v1/messages/send'],
  ['GET', '/api/v1/bots'],
  ['GET', '/api/v1/logs'],
  ['GET', '/api/v1/metrics'],
];

/** 当前调试的 Key id（面板同一时刻只开一个，避免多处日志串台）。 */
let activeDebugKeyId = '';

function closeDebugPanel() {
  debugDisconnect();
  const row = document.querySelector('tr.debug-row');
  if (row) row.remove();
  activeDebugKeyId = '';
  debugLog = [];
}

function debugDisconnect() {
  if (debugWs) {
    debugWs.onclose = null;
    debugWs.close();
    debugWs = null;
  }
  const statusEl = document.getElementById('debug-status');
  const connectBtn = document.getElementById('debug-connect-btn');
  const disconnectBtn = document.getElementById('debug-disconnect-btn');
  if (statusEl) { statusEl.textContent = t('● 未开始'); statusEl.style.color = 'var(--text-muted)'; }
  if (connectBtn) connectBtn.disabled = false;
  if (disconnectBtn) disconnectBtn.disabled = true;
}

function debugAddLog(type, data) {
  const container = document.getElementById('debug-log-container');
  if (!container) return;
  const time = new Date().toLocaleTimeString();
  let typeColor = 'var(--text-muted)';
  if (type === 'message.inbound' || type === 'message.sent') typeColor = 'var(--success)';
  else if (type === 'message.failed') typeColor = 'var(--danger)';
  else if (type.startsWith('adapter.')) typeColor = 'var(--accent)';
  else if (type === 'system') typeColor = 'var(--accent)';
  else if (type === 'error') typeColor = 'var(--danger)';
  const dataStr = typeof data === 'object' ? JSON.stringify(data) : String(data);
  debugLog.push({ time, type, data: dataStr, typeColor });
  if (debugLog.length > MAX_DEBUG_LOG) debugLog.shift();
  debugRenderLog(container);
}

function debugRenderLog(container) {
  const filterText = document.getElementById('debug-filter')?.value?.toLowerCase() || '';
  const filtered = filterText
    ? debugLog.filter(l => l.type.toLowerCase().includes(filterText) || l.data.toLowerCase().includes(filterText))
    : debugLog;
  container.innerHTML = filtered.map(l =>
    `<div class="dbg-log-entry">
      <span class="dbg-time">${l.time}</span>
      <span class="dbg-type" style="color:${l.typeColor}">${escapeHtml(l.type)}</span>
      <span class="dbg-data">${escapeHtml(l.data)}</span>
    </div>`
  ).join('') || thc('<div class="dbg-empty">还没有事件（先点「开始观察」）</div>');
  container.scrollTop = container.scrollHeight;
}

function debugFilterLog() {
  const container = document.getElementById('debug-log-container');
  if (container) debugRenderLog(container);
}

function debugClearLog() {
  debugLog = [];
  const container = document.getElementById('debug-log-container');
  if (container) container.innerHTML = thc('<div class="dbg-empty">日志已清空</div>');
}

/** 打开调试面板：插在该 Key 所在行**下方**（不需要明文 Key）。 */
async function openDebugPanel(key) {
  const id = String(key.id);
  const row = document.querySelector(`tr[data-key-id="${CSS.escape(id)}"]`);
  if (!row) return;

  // 已在该行打开 → 收起（再次点击是自然的「关闭」手势）
  if (activeDebugKeyId === id && row.nextElementSibling?.classList.contains('debug-row')) {
    closeDebugPanel();
    return;
  }
  closeDebugPanel();
  activeDebugKeyId = id;

  const permissions = Array.isArray(key.permissions) ? key.permissions : [];
  const permissionLabel = permissions.includes('*')
    ? t('全部接口权限')
    : (permissions.join(', ') || t('无接口权限'));
  const masked = key.prefix ? key.prefix + '****' : '****';

  const debugRow = document.createElement('tr');
  debugRow.className = 'debug-row';
  debugRow.dataset.debugKey = id;
  debugRow.innerHTML = th`<td colspan="7">
    <div class="debug-panel" id="debug-panel">
      <div class="dbg-header">
        <div>
          <h3>${icon('search')} 调试 · ${escapeHtml(String(key.name || ''))}</h3>
          <div class="dbg-meta">${escapeHtml(masked)} · Subject <code>${escapeHtml(String(key.subject_id || ''))}</code> · 接口权限：${escapeHtml(permissionLabel)}</div>
          <div class="dbg-meta dbg-meta-hint">${icon('info', { size: 11 })} 调试由服务端模拟鉴权（状态 / 接口权限 / Target 授权 / 配额），不需要也不能在这里输入 Key 明文。</div>
        </div>
        <button class="modal-close" data-action="close-debug" aria-label="关闭调试面板">&times;</button>
      </div>
      <div class="dbg-section">
        <div class="dbg-section-title">${icon('flask', { size: 12 })} 请求模拟</div>
        <div class="dbg-sim-row">
          <select id="debug-method" class="toolbar-select">
            ${['GET', 'POST', 'PUT', 'DELETE'].map(m => `<option value="${m}">${m}</option>`).join('')}
          </select>
          <input id="debug-path" list="debug-path-options" class="toolbar-input" value="/api/v1/messages/send" autocomplete="off" spellcheck="false">
          <datalist id="debug-path-options">
            ${DEBUG_SIM_PATHS.map(([m, p]) => `<option value="${p}">${m} ${p}</option>`).join('')}
          </datalist>
          <select id="debug-target-select" class="toolbar-select">
            <option value="">（可选）不校验 Target</option>
          </select>
          <button class="btn btn-sm btn-primary" data-action="debug-simulate">${icon('play', { size: 12 })}模拟</button>
        </div>
        <div id="debug-sim-result" class="dbg-sim-result"></div>
      </div>
      <div class="dbg-section">
        <div class="dbg-section-title">该 Key 会收到的事件（实时，按它的授权过滤）</div>
        <div class="dbg-toolbar">
          <button class="btn btn-sm btn-primary" id="debug-connect-btn" data-action="debug-connect">${icon('link', { size: 12 })}开始观察</button>
          <button class="btn btn-sm" id="debug-disconnect-btn" data-action="debug-disconnect" disabled>${icon('stop', { size: 12 })}停止</button>
          <button class="btn btn-sm" data-action="debug-clear-log">${icon('trash', { size: 12 })}清空</button>
          <span id="debug-status" class="dbg-status">● 未开始</span>
        </div>
        <input type="text" id="debug-filter" placeholder="筛选事件..." data-input-action="debug-filter" class="toolbar-input" style="width:100%;margin:8px 0">
        <div class="dbg-log" id="debug-log-container">
          <div class="dbg-empty">还没有事件（先点「开始观察」）</div>
        </div>
      </div>
    </div>
  </td>`;
  row.after(debugRow);
  debugRow.scrollIntoView({ block: 'nearest', behavior: 'smooth' });

  await debugLoadTargets();
}

/**
 * Target 下拉：仅供「模拟请求」附带 target（校验 Target 授权）。
 *
 * 目录 = **活跃会话 ∪ 该 Key 的授权**，与授权弹窗共用 `targetCatalog()`：
 * - 只列会话的话，「已授权但机器人还没收到过消息」的 Target 选不到，
 *   而这恰恰是最需要验证的场景；
 * - 自己拼 `${botId}:${chatId}` 曾经用错 bot id 解析（把 platform 当 bot id），
 *   生成 `discord:<chatId>` 这种会被服务端拒绝的旧格式 Target。
 */
async function debugLoadTargets() {
  const select = document.getElementById('debug-target-select');
  if (!select) return;
  const keyId = activeDebugKeyId;
  const current = select.value;
  try {
    const [sessionData, keyList] = await Promise.all([
      api('/api/v1/sessions'),
      api('/api/v1/api-keys'),
    ]);
    const sessions = Array.isArray(sessionData.sessions) ? sessionData.sessions : [];
    const rows = Array.isArray(keyList) ? keyList : [];
    const key = rows.find(item => String(item.id) === String(keyId));
    const subjectId = key?.subject_id;
    const grants = subjectId
      ? await api(`/api/v1/subjects/${encodeURIComponent(subjectId)}/target-grants`).catch(() => [])
      : [];
    const catalog = targetCatalog(sessions, Array.isArray(grants) ? grants : []);
    select.innerHTML = targetOptionsHtml(catalog, {
      includeEmpty: true,
      emptyLabel: t('（可选）不校验 Target'),
      selected: current,
    });
    if (!catalog.length) {
      select.title = t('当前没有活跃会话，也没有已授权的 Target');
    } else {
      select.title = tf`可选 Target ${catalog.length} 个（活跃会话 + 已授权）`;
    }
  } catch (_) { /* Target 只是可选项 */ }
}

/** 模拟一次请求：由服务端按真实鉴权规则判定，无副作用。 */
async function debugSimulate(button) {
  if (!activeDebugKeyId) return;
  const method = document.getElementById('debug-method')?.value || 'GET';
  const path = document.getElementById('debug-path')?.value?.trim() || '/api/v1/health';
  const target = document.getElementById('debug-target-select')?.value || '';
  const resultEl = document.getElementById('debug-sim-result');
  if (!resultEl) return;
  if (!beginAction('debug-simulate', button, t('判定中...'))) return;
  try {
    const data = await api(`/api/v1/api-keys/${encodeURIComponent(activeDebugKeyId)}/debug`, {
      method: 'POST',
      body: {
        method,
        path,
        target: target || null,
        action: target ? 'messages:send' : null,
      },
    });
    const verdict = data.allowed
      ? th`<span class="dbg-verdict ok">${icon('checkCircle', { size: 13 })} 会被放行</span>`
      : th`<span class="dbg-verdict bad">${icon('xCircle', { size: 13 })} 会被拒绝</span>`;
    const rows = (data.checks || []).map(check => `
      <div class="dbg-check ${check.ok ? 'ok' : 'bad'}">
        <span class="dbg-check-icon">${icon(check.ok ? 'checkCircle' : 'xCircle', { size: 12 })}</span>
        <span class="dbg-check-name">${escapeHtml(check.name)}</span>
        <span class="dbg-check-detail">${escapeHtml(check.detail)}</span>
      </div>`).join('');
    resultEl.innerHTML = `
      <div class="dbg-verdict-row">
        ${verdict}
        <code>${escapeHtml(method.toUpperCase())} ${escapeHtml(path)}</code>
        ${data.required_permission ? th`<span class="dbg-meta">需要权限 <code>${escapeHtml(data.required_permission)}</code></span>` : thc('<span class="dbg-meta">该路径不需要接口权限</span>')}
      </div>
      ${rows}`;
    debugAddLog('system', tf`模拟 ${method.toUpperCase()} ${path}${target ? ' → ' + target : ''}：${data.allowed ? t('放行') : t('拒绝')}`);
  } catch (error) {
    resultEl.innerHTML = `<div class="error-msg">${icon('xCircle', { size: 12 })} ${escapeHtml(error.message)}</div>`;
  } finally {
    endAction('debug-simulate', button);
  }
}

/**
 * 开始观察事件流：用**管理会话自己的** apiKey 连接，并声明 `as_key_id`，
 * 服务端改用被调试 Key 的 subject/权限/Target 授权过滤事件。
 * 因此不需要（也不应该）把被调试 Key 的明文交给浏览器。
 */
function debugConnect() {
  if (!activeDebugKeyId) return;
  const statusEl = document.getElementById('debug-status');
  const connectBtn = document.getElementById('debug-connect-btn');
  const disconnectBtn = document.getElementById('debug-disconnect-btn');
  if (!statusEl || !connectBtn || !disconnectBtn) return;

  debugDisconnect();
  statusEl.textContent = t('● 连接中...');
  statusEl.style.color = 'var(--accent)';
  connectBtn.disabled = true;

  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const url = proto + '//' + location.host + '/api/v1/ws';
  try {
    debugWs = new WebSocket(url);
    debugWs.onopen = () => {
      // as_key_id：以被调试 Key 的视角接收事件（管理权限已覆盖全部 Target，不提权）
      debugWs.send(JSON.stringify({ token: apiKey, as_key_id: activeDebugKeyId }));
    };
    debugWs.onmessage = e => {
      try {
        const msg = JSON.parse(e.data);
        if (msg.type === 'auth_ok') {
          statusEl.textContent = msg.debug_as_key ? tf`● 观察中：${msg.debug_as_key.name || msg.debug_as_key.id}` : t('● 已连接');
          statusEl.style.color = 'var(--success)';
          disconnectBtn.disabled = false;
          debugAddLog('system', t('开始按该 Key 的授权接收事件'));
          return;
        }
        if (msg.type === 'auth_failed') {
          statusEl.textContent = t('● 观察失败');
          statusEl.style.color = 'var(--danger)';
          debugAddLog('error', t('观察失败: ') + (msg.message || t('未知原因')));
          debugDisconnect();
          return;
        }
        if (msg.type === 'ping') {
          debugWs.send(JSON.stringify({ type: 'pong' }));
          return;
        }
        if (msg.type === 'event') debugAddLog(msg.event, msg.data);
      } catch (err) {
        debugAddLog('error', t('解析错误: ') + err.message);
      }
    };
    debugWs.onerror = () => {
      statusEl.textContent = t('● 连接错误');
      statusEl.style.color = 'var(--danger)';
      debugAddLog('error', t('WebSocket 连接错误'));
      connectBtn.disabled = false;
    };
    debugWs.onclose = () => {
      statusEl.textContent = t('● 未开始');
      statusEl.style.color = 'var(--text-muted)';
      connectBtn.disabled = false;
      disconnectBtn.disabled = true;
      debugWs = null;
    };
  } catch (err) {
    statusEl.textContent = t('● 创建失败');
    statusEl.style.color = 'var(--danger)';
    connectBtn.disabled = false;
    debugAddLog('error', t('创建 WebSocket 失败: ') + err.message);
  }
}

// （escapeHtml 见 utils.js）

// ─── 事件委托（CSP：不允许 inline `on*=`）────────────────────────
//
// 背景：这些弹窗是运行时用 innerHTML 拼出来的，过去直接写 `onclick="fn()"`。
// `script-src` 去掉 `'unsafe-inline'` 后浏览器会**拒绝执行**内联事件属性，
// 于是按钮全部失灵（而且不报错到页面，只在 console 里留一条 CSP violation）。
// 现在统一用 `data-action` / `data-input-action` + document 级委托：
//   - 动态插入的节点不需要重新绑定；
//   - 事件处理器清单集中在一处，便于审查（CSP 收紧的前提是这里没有 eval 风格调用）。
const DIALOG_ACTIONS = {
  'select-template': el => selectTemplate(Number(el.dataset.idx)),
  'close-create': () => closeCreateDialog(),
  'submit-create': () => submitCreateKey(),
  'copy-result-key': () => copyResultKey(),
  'debug-with-new-key': () => openDebugWithNewKey(),
  'grants-for-created-key': () => openTargetGrantsForCreatedKey(),
  'reset-create': () => resetCreateForm(),
  'close-create-refresh': () => closeCreateDialogAndRefresh(),
  'close-debug': () => closeDebugPanel(),
  'debug-simulate': el => debugSimulate(el),
  'debug-connect': () => debugConnect(),
  'debug-disconnect': () => debugDisconnect(),
  'debug-clear-log': () => debugClearLog(),
  'star-permission': () => onStarPermissionChange(),
};

const DIALOG_INPUT_ACTIONS = {
  'debug-filter': () => debugFilterLog(),
};

document.addEventListener('click', event => {
  const target = event.target.closest('[data-action]');
  if (!target) return;
  const handler = DIALOG_ACTIONS[target.dataset.action];
  if (handler) handler(target, event);
});

for (const type of ['input', 'change']) {
  document.addEventListener(type, event => {
    const target = event.target.closest('[data-input-action]');
    if (!target) return;
    const handler = DIALOG_INPUT_ACTIONS[target.dataset.inputAction];
    if (handler) handler(target, event);
  });
}
