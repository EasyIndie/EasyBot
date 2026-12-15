// ─── API Key 管理 Tab ──────────────────────────

// 键是**稳定的 ASCII 分组 id**（不是文案）：语言切换后仍能查到颜色
const PERM_GROUP_COLORS = {
  all: "#d29922",
  messages: "#58a6ff",
  platform: "#3fb950",
  config: "#bc8cff",
  sessions: "#56d4dd",
  plugins: "#f2cc60",
  other: "#6e7681",
};

// 所有可用权限（与后端 Permission 枚举一致）
const ALL_PERMISSIONS = [
  "*", "messagesread", "messagessend", "adaptersread",
  "adaptersmanage", "configread", "configwrite",
  "sessionsread", "sessionsmanage", "websocketconnect", "apikeysmanage",
  "pluginsread", "pluginsmanage",
];

// 服务端角色模板 → 卡片（RBAC-lite；失败时回退本地场景模板 keyTemplates()）
let activeKeyTemplates = [];
let selectedRole = null;

function roleIcon(role) {
  switch (role) {
    case 'admin': return 'shield';
    case 'operator': return 'tool';
    case 'developer': return 'code';
    case 'viewer': return 'search';
    default: return 'key';
  }
}

function roleLabel(role) {
  switch (role) {
    case 'admin': return t('管理员');
    case 'operator': return t('运维');
    case 'developer': return t('开发者');
    case 'viewer': return t('只读');
    default: return String(role || '');
  }
}

function roleDescription(role) {
  switch (role) {
    case 'admin': return t('全部权限（等价于 *）');
    case 'operator': return t('日常运维：消息、会话、bot 与只读插件/系统信息');
    case 'developer': return t('集成开发：读写消息、读取会话与平台信息');
    case 'viewer': return t('只读访问：消息、会话、平台与系统信息');
    default: return '';
  }
}

async function loadKeyRoleTemplates() {
  try {
    const data = await api('/api/v1/api-keys/types');
    if (Array.isArray(data?.roles) && data.roles.length) {
      return data.roles.map(role => ({
        name: roleLabel(role.name),
        desc: roleDescription(role.name) || String(role.description || ''),
        icon: roleIcon(role.name),
        permissions: Array.isArray(role.permissions) ? role.permissions : [],
        role: role.name,
      })).concat([{
        name: t('自定义'),
        desc: t('自由组合需要的权限'),
        icon: 'edit',
        permissions: [],
        role: null,
      }]);
    }
  } catch (_) {
    // 回退本地模板（保持可用性）
  }
  return keyTemplates();
}

// 创建模板（函数：文案按当前语言取；服务端角色不可用时的回退）
function keyTemplates() {
  return [
  {
    name: t("客服机器人"),
    icon: "mail",
    desc: t("自动回复机器人，只接收用户消息"),
    permissions: ["messagessend", "websocketconnect"],
  },
  {
    name: t("监控告警"),
    icon: "bell",
    desc: t("监控连接状态，异常时告警"),
    permissions: ["adaptersread"],
  },
  {
    name: t("消息日志"),
    icon: "list",
    desc: t("消息发送记录归档"),
    permissions: ["messagesread"],
  },
  {
    name: t("会话跟踪"),
    icon: "user",
    desc: t("追踪完整对话流程"),
    permissions: ["messagesread", "messagessend", "sessionsread"],
  },
  {
    name: t("全功能"),
    icon: "rocket",
    desc: t("业务 API 的全权限开发调试"),
    permissions: ["*"],
  },
  {
    name: t("自定义"),
    icon: "edit",
    desc: t("自由组合需要的权限"),
    permissions: [],
  },
  ];
}

// 侧滑调试面板状态
let debugWs = null;
let debugLog = [];
const MAX_DEBUG_LOG = 200;
const TARGET_ACTIONS = ['inbound:read', 'messages:read', 'messages:send', 'sessions:read', 'sessions:manage'];
// Raw keys are only available when created and remain memory-only for this page lifecycle.
const sessionRawApiKeys = new Map();

// 路由身份 / Target 拼接的**唯一实现**在 04-targets.js（`routingBotId` / `targetIdOf` /
// `targetCatalog`）。这里只做兼容别名，避免老代码 import 失败。
function grantBotId(grant) { return routingBotId(grant); }

async function loadTargetCatalog(subjectId) {
  const [sessionResponse, grants] = await Promise.all([
    api('/api/v1/sessions'),
    subjectId
      ? api(`/api/v1/subjects/${encodeURIComponent(subjectId)}/target-grants`)
      : Promise.resolve([]),
  ]);
  const sessions = Array.isArray(sessionResponse.sessions) ? sessionResponse.sessions : [];
  const catalog = targetCatalog(sessions, grants);
  // 授权弹窗用 `key` 作为条目主键（历史命名），顺手映射，避免上层再改一遍
  const targets = catalog.map(entry => ({
    key: entry.target,
    botId: entry.botId,
    platform: entry.platform,
    chatId: entry.chatId,
    sessionName: entry.name,
    label: entry.label,
    searchText: entry.searchText,
    actions: entry.actions,
    granted: entry.granted,
  }));
  return { targets, grants };
}

function renderTargetPickerOptions(targets, options = {}) {
  const {
    inputType = 'checkbox',
    inputClass = 'target-picker-input',
    inputName = '',
    disableGranted = false,
    showGrantActions = false,
    emptyText = t('当前没有可用的活跃 Target'),
  } = options;
  if (!targets.length) return `<div class="target-picker-empty">${escapeHtml(emptyText)}</div>`;
  return targets.map(target => {
    const disabled = disableGranted && target.granted;
    const status = target.granted
      ? (showGrantActions ? tf`已配置 ${target.actions.join(', ')}` : t('已授权'))
      : (showGrantActions ? t('未配置授权') : '');
    return `<label class="target-picker-option${disabled ? ' is-disabled' : ''}" data-search="${escapeHtml(target.searchText)}">
      <input type="${inputType}" class="${escapeHtml(inputClass)}"${inputName ? ` name="${escapeHtml(inputName)}"` : ''} data-bot-id="${escapeHtml(target.botId)}" data-platform="${escapeHtml(target.platform)}" data-chat-id="${escapeHtml(target.chatId)}" data-grant-actions="${escapeHtml(target.actions.join(','))}"${disabled ? ' disabled' : ''}>
      <span class="target-picker-copy">
        <span class="target-picker-label">${escapeHtml(target.label)}</span>
        ${status ? `<span class="target-picker-status">${escapeHtml(status)}</span>` : ''}
      </span>
    </label>`;
  }).join('');
}

function bindTargetPicker(searchInput, list, onSelectionChange) {
  if (!searchInput || !list) return;
  searchInput.oninput = () => {
    const query = searchInput.value.trim().toLowerCase();
    list.querySelectorAll('.target-picker-option').forEach(option => {
      option.hidden = Boolean(query) && !option.dataset.search.includes(query);
    });
  };
  if (onSelectionChange) list.onchange = onSelectionChange;
}

function selectedTargetPickerValues(list, inputClass) {
  if (!list) return [];
  return [...list.querySelectorAll(`.${inputClass}:checked`)].map(input => ({
    // 路由身份：bot_id（老代码只认 platform，这里两者都带上，服务端优先 bot_id）
    bot_id: input.dataset.botId,
    platform: input.dataset.platform,
    chat_id: input.dataset.chatId,
    actions: input.dataset.grantActions ? input.dataset.grantActions.split(',') : [],
  }));
}

async function loadApiKeys() {
  const loading = document.getElementById('apikeys-loading');
  const content = document.getElementById('apikeys-content');
  const isFirstLoad = content.style.display === 'none';
  if (isFirstLoad) {
    loading.style.display = 'block';
    content.style.display = 'none';
  }

  try {
    const keys = await api('/api/v1/api-keys?limit=1000&offset=0');

    // 创建按钮在页头（整页级动作集中在一处，内容区只放数据）
    const actions = document.getElementById('apikeys-page-actions');
    if (actions && !actions.querySelector('#apikey-create-btn')) {
      actions.innerHTML = th`<button class="btn btn-primary" id="apikey-create-btn">${icon('plus', { size: 14 })}创建 API Key</button>`;
      actions.querySelector('#apikey-create-btn').addEventListener('click', showCreateDialog);
    }

    let html = '';
    if (!keys || !keys.length) {
      html += uiEmptyState({
        iconName: 'key',
        title: t('还没有 API Key'),
        description: t('创建一个 Key 供外部客户端调用；创建时明文只显示一次，之后只能查看前缀。'),
        actionHtml: '<button class="btn btn-sm" data-create-key-from-empty>' + icon('plus', { size: 12 }) + thc('创建第一个 Key</button>'),
      });
    } else {
      html += '<div class="table-wrapper"><table><thead><tr>' +
        thc('<th>名称</th><th>Key</th><th>权限</th><th>分钟配额</th><th>状态</th><th>创建时间</th><th class="col-actions">操作</th>') +
        '</tr></thead><tbody>';
      for (const k of keys) {
        const masked = String(k.prefix ? k.prefix + '****' : '****');
        const keyId = escapeHtml(String(k.id || ''));
        const keyName = escapeHtml(String(k.name || ''));
        const statusHtml = k.revoked
          ? thc('<span class="badge badge-red">已吊销</span>')
          : thc('<span class="badge badge-green">正常</span>');
        const roleHtml = k.role
          ? '<span class="badge badge-blue" style="margin-right:4px">' + escapeHtml(roleLabel(k.role)) + '</span>'
          : '';
        const permHtml = roleHtml + (k.permissions.includes('*')
          ? thc('<span class="badge badge-blue">全部</span>')
          : k.permissions.map(p => '<span class="badge badge-gray" style="margin:1px">' + escapeHtml(String(p)) + '</span>').join(''));
        const created = new Date(k.created_at).toLocaleString();
        // 图标在所有状态都保留（含 disabled），否则同一列按钮宽度会跳变
        const debugBtn = k.revoked
          ? '<button class="btn btn-sm" disabled>' + icon('search', { size: 12 }) + thc('调试</button>')
          : th`<button class="btn btn-sm api-key-action" data-action="debug" data-key-id="${keyId}">${icon('search', { size: 12 })}调试</button>`;
        const rotateBtn = k.revoked
          ? '<button class="btn btn-sm" disabled>' + icon('refresh', { size: 12 }) + thc('轮换</button>')
          : th`<button class="btn btn-sm api-key-action" data-action="rotate" data-key-id="${keyId}">${icon('refresh', { size: 12 })}轮换</button>`;
        const revokeBtn = k.revoked
          ? th`<button class="btn btn-sm btn-danger api-key-action" data-action="delete" data-key-id="${keyId}">${icon('trash', { size: 12 })}删除</button>`
          : th`<button class="btn btn-sm btn-danger api-key-action" data-action="revoke" data-key-id="${keyId}">${icon('ban', { size: 12 })}吊销</button>`;
        const grantsBtn = th`<button class="btn btn-sm api-key-action" data-action="grants" data-key-id="${keyId}" title="配置该 Key 可访问的平台/会话（Target 授权）">${icon('shield', { size: 12 })}授权</button>`;
        html += `<tr data-key-id="${keyId}">
          <td style="white-space:nowrap"><strong>${keyName}</strong></td>
          <td style="font-family:monospace;font-size:12px">${escapeHtml(masked)}</td>
          <td style="font-size:12px">${permHtml}</td>
          <td style="font-size:12px">${k.requests_per_minute ?? t('无限制')}</td>
          <td>${statusHtml}</td>
          <td style="font-size:12px;color:var(--text-muted)">${created}</td>
          <td class="col-actions"><div class="row-actions">${grantsBtn}${debugBtn}${rotateBtn}${revokeBtn}</div></td>
        </tr>`;
      }
      html += '</tbody></table></div>';
    }

    content.innerHTML = html;
    content.querySelector('[data-create-key-from-empty]')?.addEventListener('click', showCreateDialog);
    content.querySelectorAll('.api-key-action').forEach(button => {
      button.addEventListener('click', () => {
        const key = keys.find(item => String(item.id) === button.dataset.keyId);
        if (!key) return;
        if (button.dataset.action === 'grants') {
          showTargetGrantsDialog(key.subject_id, key.name);
        } else if (button.dataset.action === 'debug') {
          openDebugPanel(key);
        } else if (button.dataset.action === 'rotate') {
          showRotateKeyDialog(key);
        } else if (button.dataset.action === 'delete') {
          deleteApiKey(key.id, key.name, button);
        } else {
          revokeApiKey(key.id, key.name, button);
        }
      });
    });
    loading.style.display = 'none';
    content.style.display = 'block';

  } catch (e) {
    if (isFirstLoad) {
      loading.innerHTML = t('加载失败: ') + escapeHtml(e.message);
    } else {
      content.innerHTML = thc('<div class="error-msg" style="padding:12px">刷新失败: ') + escapeHtml(e.message) + '</div>';
    }
  }
}

function showRotateKeyDialog(key) {
  const modalKey = `rotate-api-key:${key.id}`;
  if (!beginModal(modalKey)) return;
  const overlay = document.createElement('div');
  overlay.className = 'modal-overlay';
  overlay.dataset.modalKey = modalKey;
  overlay.style.display = 'flex';
  const defaultExpiry = new Date(Date.now() + 365 * 24 * 60 * 60 * 1000);
  defaultExpiry.setMinutes(defaultExpiry.getMinutes() - defaultExpiry.getTimezoneOffset());
  overlay.innerHTML = th`
    <div class="modal-card" style="max-width:520px">
      <div class="modal-header"><h3>${icon('refresh')} 轮换 API Key</h3><button class="modal-close">&times;</button></div>
      <div style="padding:16px">
        <p>将轮换 <strong>${escapeHtml(key.name)}</strong>（${escapeHtml(key.prefix || '')}****）。新 Key 继承相同 Subject、接口权限、配额和 Target 授权。</p>
        <label for="rotate-key-expiry">新 Key 过期时间</label>
        <input id="rotate-key-expiry" type="datetime-local" value="${defaultExpiry.toISOString().slice(0, 16)}" min="${new Date(Date.now() + 5*60*1000).toISOString().slice(0, 16)}" max="${new Date(Date.now() + 366*24*3600*1000).toISOString().slice(0, 16)}" style="width:100%;margin:6px 0 12px">
        <button class="btn btn-primary" id="rotate-key-submit">确认轮换</button>
        <div id="rotate-key-result" style="margin-top:12px"></div>
      </div>
    </div>`;
  document.body.appendChild(overlay);
  const close = () => { overlay.remove(); finishModal(modalKey); };
  overlay.querySelector('.modal-close').onclick = close;
  overlay.querySelector('#rotate-key-submit').onclick = async event => {
    const button = event.currentTarget;
    const actionKey = `api-key-rotate:${key.id}`;
    if (!beginAction(actionKey, button, t('轮换中...'))) return;
    try {
      const value = overlay.querySelector('#rotate-key-expiry').value;
      const expiresAt = new Date(value).getTime();
      if (!Number.isFinite(expiresAt)) throw new Error(t('请选择有效的过期时间'));
      const replacement = await api(`/api/v1/api-keys/${encodeURIComponent(key.id)}/rotate`, {
        method: 'POST',
        body: { expires_at: expiresAt },
      });
      if (replacement.id && replacement.key) sessionRawApiKeys.set(String(replacement.id), replacement.key);
      overlay.querySelector('#rotate-key-result').innerHTML = th`
        <div class="success-msg">${icon('checkCircle')} 轮换完成。旧 Key 已吊销，新 Key 仅显示一次：</div>
        <code style="display:block;word-break:break-all;padding:10px;margin:8px 0;background:var(--bg-tertiary);border-radius:6px">${escapeHtml(replacement.key)}</code>
        <button class="btn btn-sm" id="rotate-key-copy">复制新 Key</button>`;
      overlay.querySelector('#rotate-key-copy').onclick = () => {
        copyTextToClipboard(replacement.key).catch(() => {});
        showToast(t('新 Key 已复制'), 'success');
      };
      button.style.display = 'none';
      overlay.querySelector('#rotate-key-expiry').disabled = true;
      await loadApiKeys();
    } catch (error) {
      overlay.querySelector('#rotate-key-result').innerHTML = `<div class="error-msg">${icon('xCircle')} ${escapeHtml(error.message)}</div>`;
      endAction(actionKey, button);
    }
  };
}

async function showTargetGrantsDialog(subjectId, keyName) {
  const modalKey = `target-grants:${subjectId}`;
  if (!beginModal(modalKey)) return;
  try {
    const { targets: availableTargets, grants } = await loadTargetCatalog(subjectId);
    const grantedTargets = new Set(availableTargets.filter(target => target.granted).map(target => target.key));
    const targetOptions = renderTargetPickerOptions(availableTargets, {
      inputClass: 'grant-target-checkbox',
      disableGranted: true,
      emptyText: t('当前没有可选的活跃 Target，请先建立会话。'),
    });
    const overlay = document.createElement('div');
    overlay.className = 'modal-overlay target-grants-modal';
    overlay.dataset.modalKey = modalKey;
    overlay.style.display = 'flex';
    const rows = renderTargetGrantRows(grants);
    overlay.innerHTML = th`
      <div class="modal-card target-grants-card">
        <div class="modal-header"><h3>${icon('shield')} Target 授权</h3><button class="modal-close">&times;</button></div>
        <div class="target-grants-body">
          <p style="color:var(--text-muted);font-size:13px">授权属于 Subject <code>${escapeHtml(subjectId)}</code>，不属于 API Key；轮换 Key 不会改变这些授权。调用方填的是 <code>bot_id:chat_id</code>，可点「复制 Target」直接取。</p>
          <section class="target-grants-section">
            <h4>已授权 Target</h4>
            <div class="table-wrapper target-grants-current"><table><thead><tr><th>Bot ID</th><th>Chat ID</th><th>平台</th><th>Actions</th><th>操作</th></tr></thead><tbody>${rows}</tbody></table></div>
          </section>
          <section class="target-grants-section">
            <h4>添加授权</h4>
            <label for="grant-target-search">从现有活跃 Target 中选择（可多选）</label>
            <input id="grant-target-search" type="search" placeholder="搜索 Bot ID、平台、Chat ID 或会话名称...">
            <div id="grant-target-options" class="target-picker-list">
            ${targetOptions}
            </div>
            <div class="target-picker-help">仅展示当前已建立的活跃会话；已授权 Target 会被标记并禁用。</div>
            <div class="target-action-list">
              ${TARGET_ACTIONS.map(action => `<label><input type="checkbox" class="target-action" value="${action}" checked> ${action}</label>`).join('')}
            </div>
            <button class="btn btn-primary" id="target-grant-create">添加授权</button>
          </section>
        </div>
      </div>`;
    document.body.appendChild(overlay);
    overlay.querySelector('.modal-close').onclick = () => overlay.remove();
    bindTargetPicker(
      overlay.querySelector('#grant-target-search'),
      overlay.querySelector('#grant-target-options'),
    );
    overlay.querySelector('#target-grant-create').onclick = async event => {
      const button = event.currentTarget;
      const actionKey = `target-grant-create:${subjectId}`;
      if (!beginAction(actionKey, button, t('添加中...'))) return;
      try {
        const targets = selectedTargetPickerValues(
          overlay.querySelector('#grant-target-options'),
          'grant-target-checkbox',
        );
        const actions = [...overlay.querySelectorAll('.target-action:checked')].map(input => input.value);
        const uniqueTargets = [...new Map(targets
          .filter(target => target.bot_id && target.chat_id)
          .map(target => [`${target.bot_id}:${target.chat_id}`, target]))
          .values()];
        const newTargets = uniqueTargets.filter(target => !grantedTargets.has(`${target.bot_id}:${target.chat_id}`));
        if (!newTargets.length || !actions.length) {
          endAction(actionKey, button);
          return showToast(t('请选择至少一个新 Target，并选择 action'), 'error');
        }
        for (const target of newTargets) {
          await api(`/api/v1/subjects/${encodeURIComponent(subjectId)}/target-grants`, {method:'POST', body:{...target, actions}});
        }
        endAction(actionKey, button);
        showToast(tf`${keyName} 已添加 ${newTargets.length} 个 Target 授权`, 'success');
        await refreshTargetGrantsDialog(overlay, subjectId, keyName);
      } catch (e) {
        endAction(actionKey, button);
        showToast(t('创建授权失败: ') + e.message, 'error');
      }
    };
    bindTargetGrantDeleteButtons(overlay, subjectId, keyName);
  } catch (e) {
    showToast(t('加载 Target 授权失败: ') + e.message, 'error');
  } finally {
    finishModal(modalKey);
  }
}

// Target 的完整标识：`bot_id:chat_id`，与 `/messages/send` 的 target 字段完全一致
// （实现见 04-targets.js `targetIdOf`，这里只保留函数名方便阅读）
function grantTargetId(grant) {
  return targetIdOf(grant);
}

function renderTargetGrantRows(grants) {
  return grants.length ? grants.map(grant => {
    const target = grantTargetId(grant);
    return th`
    <tr>
      <td><code>${escapeHtml(grantBotId(grant))}</code></td>
      <td><code>${escapeHtml(grant.chat_id)}</code></td>
      <td>${escapeHtml(grant.platform || '-')}</td>
      <td>${grant.actions.map(action => `<span class="badge badge-gray">${escapeHtml(action)}</span>`).join(' ')}</td>
      <td><div class="row-actions">
        <button class="btn btn-sm btn-ghost target-grant-copy" data-target="${escapeHtml(target)}" title="复制 ${escapeHtml(target)}（可直接用于 target 字段）">${icon('copy', { size: 12 })}复制 Target</button>
        <button class="btn btn-sm btn-danger target-grant-delete" data-id="${escapeHtml(grant.id)}">删除</button>
      </div></td>
    </tr>`;
  }).join('') : thc('<tr><td colspan="5" style="color:var(--text-muted)">当前 Subject 没有 Target 授权，不会接收或访问任何会话数据。</td></tr>');
}

function bindTargetGrantDeleteButtons(overlay, subjectId, keyName) {
  // 复制 Target 标识（`bot_id:chat_id`）：用户不用再自己拼 bot 与 chat，也不会拼错分隔符
  overlay.querySelectorAll('.target-grant-copy').forEach(button => {
    button.onclick = () => copyWithFeedback(button, button.dataset.target);
  });
  overlay.querySelectorAll('.target-grant-delete').forEach(button => button.onclick = async () => {
    const actionKey = `target-grant-delete:${subjectId}:${button.dataset.id}`;
    if (!beginAction(actionKey, button, t('删除中...'))) return;
    if (!(await confirmDialog(t('删除后对应客户端将立即失去访问权限，确认继续？'), { title: t('删除 Target 授权'), danger: true, confirmText: t('删除') }))) {
      endAction(actionKey, button);
      return;
    }
    try {
      await api(`/api/v1/subjects/${encodeURIComponent(subjectId)}/target-grants/${encodeURIComponent(button.dataset.id)}`, {method:'DELETE'});
      endAction(actionKey, button);
      await refreshTargetGrantsDialog(overlay, subjectId, keyName);
    } catch (e) {
      endAction(actionKey, button);
      showToast(t('删除授权失败: ') + e.message, 'error');
    }
  });
}

async function refreshTargetGrantsDialog(overlay, subjectId, keyName) {
  if (!overlay?.isConnected) return;
  const { targets, grants } = await loadTargetCatalog(subjectId);
  const tbody = overlay.querySelector('.target-grants-current tbody');
  const list = overlay.querySelector('#grant-target-options');
  const search = overlay.querySelector('#grant-target-search');
  if (!tbody || !list || !search) return;
  tbody.innerHTML = renderTargetGrantRows(grants);
  list.innerHTML = renderTargetPickerOptions(targets, {
    inputClass: 'grant-target-checkbox',
    disableGranted: true,
    emptyText: t('当前没有可选的活跃 Target，请先建立会话。'),
  });
  search.value = '';
  bindTargetPicker(search, list);
  bindTargetGrantDeleteButtons(overlay, subjectId, keyName);
}

