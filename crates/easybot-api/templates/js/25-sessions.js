// ─── Sessions Tab ──────────────────────────────

// 列表交互状态（排序 / 分组 / 过滤 / 多选）
// 会话多起来之后（几十上百个），「一屏一屏找」和「逐条点删除」都是重复劳动，
// 因此这里把三种能力放在同一行工具条上，状态保存在模块作用域（切标签页不丢）。
const sessionsView = {
  sort: 'recent',      // recent | oldest | name | platform | bot
  group: 'none',       // none | platform | bot
  platform: '',
  bot: '',
  search: '',
};
let sessionsCache = [];
const selectedSessions = new Set();
// 批量模式：只有点了「批量操作」才出现前导选框（平时保持列表干净）
let sessionsSelectMode = false;

/** 修改列表视图状态（排序/分组/过滤）。测试与外部调用走这里，避免直接改内部对象。 */
function setSessionsView(patch = {}) {
  Object.assign(sessionsView, patch);
  return sessionsView;
}

// 构造会话显示名称
// 优先用户自定义名，其次 chat_name（群名/频道名）、user_name（发送者昵称），最后根据 chat_type 构造回退
function getDisplayName(s) {
  if (s.custom_name) return s.custom_name;
  if (s.source?.chat_name) return s.source.chat_name;
  if (s.source?.user_name) return s.source.user_name;
  const labels = { 'Dm': '用户', 'Group': '群组', 'Channel': '频道', 'Thread': '话题' };
  const label = labels[s.source?.chat_type] || '聊天';
  return label + ' (' + s.chat_id + ')';
}

/** 会话所属的 bot 实例 id（路由身份；旧数据回退到 key 首段）。 */
function sessionBotIdOf(s) {
  return s.source?.bot_id || s.bot_id || String(s.key || '').split(':')[0] || '';
}

/** 按当前排序/分组/过滤设置算出生效列表。 */
function applySessionsView(sessions) {
  const search = sessionsView.search.trim().toLowerCase();
  let rows = sessions.filter(s => {
    if (sessionsView.platform && s.platform !== sessionsView.platform) return false;
    if (sessionsView.bot && sessionBotIdOf(s) !== sessionsView.bot) return false;
    if (!search) return true;
    const haystack = [
      s.key, getDisplayName(s), sessionBotIdOf(s), s.platform,
      s.source?.chat_type, s.last_message || '',
    ].join(' ').toLowerCase();
    return haystack.includes(search);
  });

  const nameOf = s => String(getDisplayName(s) || s.key || '');
  const comparators = {
    recent: (a, b) => (b.last_message_at || b.updated_at || 0) - (a.last_message_at || a.updated_at || 0),
    oldest: (a, b) => (a.last_message_at || a.updated_at || 0) - (b.last_message_at || b.updated_at || 0),
    name: (a, b) => nameOf(a).localeCompare(nameOf(b), 'zh-CN'),
    platform: (a, b) => String(a.platform).localeCompare(String(b.platform)) || nameOf(a).localeCompare(nameOf(b), 'zh-CN'),
    bot: (a, b) => sessionBotIdOf(a).localeCompare(sessionBotIdOf(b)) || nameOf(a).localeCompare(nameOf(b), 'zh-CN'),
  };
  rows = rows.slice().sort(comparators[sessionsView.sort] || comparators.recent);

  if (sessionsView.group === 'none') return [{ title: '', rows }];

  const buckets = new Map();
  for (const session of rows) {
    const key = sessionsView.group === 'platform' ? session.platform : sessionBotIdOf(session);
    if (!buckets.has(key)) buckets.set(key, []);
    buckets.get(key).push(session);
  }
  return [...buckets.entries()]
    .sort((a, b) => String(a[0]).localeCompare(String(b[0]), 'zh-CN'))
    .map(([title, bucketRows]) => ({ title, rows: bucketRows }));
}

/** 复制 session key 到剪贴板，带视觉反馈 */
function copyKey(el, key) {
  navigator.clipboard.writeText(key).then(() => {
    const orig = el.innerHTML;
    el.innerHTML = icon('check') + '已复制';
    el.style.color = 'var(--success, #22c55e)';
    setTimeout(() => {
      el.innerHTML = orig;
      el.style.color = '';
    }, 1200);
  }).catch(() => {});
}

// 渲染单个 session 行（供初始渲染和增量更新复用）
function renderSessionRow(s) {
  const tr = document.createElement('tr');
  tr.setAttribute('data-session-key', s.key);
  const key = escapeHtml(String(s.key || ''));
  const botId = sessionBotIdOf(s);
  const selectCell = sessionsSelectMode
    ? `<td class="col-select"><input type="checkbox" class="session-select" ${
      selectedSessions.has(s.key) ? 'checked' : ''
    } aria-label="选择会话"></td>`
    : '';
  tr.innerHTML = `${selectCell}<td>
    <div style="font-weight:600;color:var(--text-primary)">${escapeHtml(String(getDisplayName(s) || ''))}</div>
    <div class="session-key-copy" style="margin-top:5px;font-size:11px;color:var(--text-faint);font-family:var(--font-mono);cursor:pointer" title="点击复制">${key}</div>
  </td>
    <td><span class="badge ${platformBadgeClass(s.platform)}">${escapeHtml(String(s.platform || ''))}</span>
      <div style="font-size:11px;color:var(--text-muted);font-family:var(--font-mono);margin-top:2px" title="bot 实例（路由身份）">${escapeHtml(String(botId))}</div>
    </td>
    <td><span class="badge ${chatTypeBadgeClass(s.source?.chat_type)}">${escapeHtml(String(s.source?.chat_type || '-'))}</span></td>
    <td style="max-width:260px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:12px;color:var(--text-secondary)" title="${escapeHtml(String(s.last_message || ''))}">${escapeHtml(String(s.last_message || '-'))}</td>
    <td style="font-size:12px;color:var(--text-muted)">${new Date(s.created_at).toLocaleString()}</td>
    <td>
      <button class="btn btn-sm session-rename">改名</button>
      <button class="btn btn-sm btn-danger session-delete">删除</button>
    </td>`;
  tr.querySelector('.session-select')?.addEventListener('change', event => {
    if (event.currentTarget.checked) selectedSessions.add(s.key);
    else selectedSessions.delete(s.key);
    syncSessionsSelection();
  });
  tr.querySelector('.session-key-copy').addEventListener('click', event => copyKey(event.currentTarget, s.key));
  tr.querySelector('.session-rename').addEventListener('click', event => renameSession(s, event.currentTarget));
  tr.querySelector('.session-delete').addEventListener('click', event => deleteSession(s.key, event.currentTarget));
  return tr;
}

/** 多选状态 → 工具条（计数、批量删除按钮可用性、全选框状态）。 */
function syncSessionsSelection() {
  if (!sessionsSelectMode) {
    selectedSessions.clear();
    return;
  }
  // 列表刷新后可能有 key 已不存在：以当前缓存为准收敛选择集
  const alive = new Set(sessionsCache.map(s => s.key));
  for (const key of [...selectedSessions]) {
    if (!alive.has(key)) selectedSessions.delete(key);
  }
  const total = document.querySelectorAll('#sessions-content tr[data-session-key]').length;
  const count = selectedSessions.size;
  const label = document.getElementById('sessions-selection-count');
  if (label) {
    label.textContent = count ? `已选 ${count} 个会话` : '';
    label.style.display = count ? 'inline' : 'none';
  }
  const batchBtn = document.getElementById('sessions-batch-delete');
  if (batchBtn) {
    batchBtn.disabled = count === 0;
    batchBtn.innerHTML = icon('trash', { size: 12 }) + (count ? `删除所选 (${count})` : '删除所选');
  }
  const all = document.getElementById('sessions-select-all');
  if (all) {
    const visible = [...document.querySelectorAll('#sessions-content input.session-select')];
    const checked = visible.filter(input => input.checked).length;
    all.checked = visible.length > 0 && checked === visible.length;
    all.indeterminate = checked > 0 && checked < visible.length;
  }
}

/** 渲染工具条（排序 / 分组 / 过滤 / 多选 / 批量删除）。 */
function renderSessionsToolbar() {
  const bar = document.getElementById('sessions-toolbar');
  if (!bar) return;
  const sortOptions = [
    ['recent', '最近活跃'],
    ['oldest', '最早活跃'],
    ['name', '名称'],
    ['platform', '平台'],
    ['bot', 'Bot 实例'],
  ];
  bar.innerHTML = `
    <div class="toolbar-row">
      <input type="search" id="sessions-search" class="toolbar-input search-input"
             placeholder="搜索名称 / 会话 key / chat id" value="${escapeHtml(sessionsView.search)}"
             autocomplete="off" aria-label="搜索会话">
      <select id="sessions-platform-filter" class="toolbar-select" title="按平台过滤" aria-label="按平台过滤">
        <option value="">所有平台</option>
      </select>
      <select id="sessions-bot-filter" class="toolbar-select" title="按 bot 实例过滤" aria-label="按 bot 实例过滤">
        <option value="">所有 bot 实例</option>
      </select>
      <select id="sessions-group" class="toolbar-select" title="分组方式" aria-label="分组方式">
        <option value="none">不分组</option>
        <option value="platform">按平台分组</option>
        <option value="bot">按 bot 实例分组</option>
      </select>
      <select id="sessions-sort" class="toolbar-select" title="排序方式" aria-label="排序方式">
        ${sortOptions.map(([value, label]) => `<option value="${value}">${label}</option>`).join('')}
      </select>
      <span class="toolbar-spacer"></span>
      ${sessionsSelectMode ? `
        <span id="sessions-selection-count" class="toolbar-selection"></span>
        <button class="btn btn-sm btn-danger" id="sessions-batch-delete" disabled>${icon('trash', { size: 12 })}删除所选</button>
        <button class="btn btn-sm" id="sessions-select-exit">退出批量</button>
      ` : `
        <button class="btn btn-sm" id="sessions-select-enter">${icon('check', { size: 12 })}批量操作</button>
      `}
    </div>`;
  document.getElementById('sessions-group').value = sessionsView.group;
  document.getElementById('sessions-sort').value = sessionsView.sort;

  document.getElementById('sessions-search').addEventListener('input', event => {
    sessionsView.search = event.currentTarget.value;
    renderSessionsTable(sessionsCache);
  });
  document.getElementById('sessions-group').addEventListener('change', event => {
    sessionsView.group = event.currentTarget.value;
    renderSessionsTable(sessionsCache);
  });
  document.getElementById('sessions-sort').addEventListener('change', event => {
    sessionsView.sort = event.currentTarget.value;
    renderSessionsTable(sessionsCache);
  });
  document.getElementById('sessions-platform-filter').addEventListener('change', event => {
    sessionsView.platform = event.currentTarget.value;
    renderSessionsTable(sessionsCache);
  });
  document.getElementById('sessions-bot-filter').addEventListener('change', event => {
    sessionsView.bot = event.currentTarget.value;
    renderSessionsTable(sessionsCache);
  });
  document.getElementById('sessions-batch-delete')?.addEventListener('click', event => {
    batchDeleteSessions(event.currentTarget);
  });
  document.getElementById('sessions-select-enter')?.addEventListener('click', () => {
    sessionsSelectMode = true;
    selectedSessions.clear();
    renderSessionsToolbar();
    renderSessionsTable(sessionsCache);
  });
  document.getElementById('sessions-select-exit')?.addEventListener('click', () => {
    sessionsSelectMode = false;
    selectedSessions.clear();
    renderSessionsToolbar();
    renderSessionsTable(sessionsCache);
  });
}

/** 用当前数据刷新工具条里的平台/bot 下拉（数据来自已加载会话 + bots.yaml）。 */
async function refreshSessionFilters() {
  try {
    const types = await fetchPlatformTypes();
    fillPlatformSelect(document.getElementById('sessions-platform-filter'), {
      types,
      allLabel: '所有平台',
    });
    const platformSelect = document.getElementById('sessions-platform-filter');
    if (platformSelect) platformSelect.value = sessionsView.platform;

    const botSelect = document.getElementById('sessions-bot-filter');
    if (botSelect) {
      // 会话里出现过的 bot（含已删除实例的历史会话）+ 当前配置的实例
      const ids = new Set(sessionsCache.map(sessionBotIdOf).filter(Boolean));
      const botsData = await api('/api/v1/bots?limit=500&offset=0').catch(() => ({ bots: [] }));
      for (const bot of botsData.bots || []) ids.add(bot.id);
      botSelect.innerHTML = '<option value="">所有 bot 实例</option>';
      for (const id of [...ids].sort((a, b) => String(a).localeCompare(String(b)))) {
        const option = document.createElement('option');
        option.value = id;
        option.textContent = id;
        botSelect.appendChild(option);
      }
      botSelect.value = sessionsView.bot;
    }
  } catch (_) { /* 过滤只是辅助 */ }
}

// 渲染完整的 sessions 表格骨架 + 所有行
function renderSessionsTable(sessions) {
  const content = document.getElementById('sessions-content');
  if (!content) return;
  if (!sessions.length) {
    content.innerHTML = uiEmptyState({
      iconName: 'chat',
      title: '暂无活跃会话',
      description: '有用户给 bot 发消息后，会话会出现在这里。',
    });
    syncSessionsSelection();
    return;
  }
  const groups = applySessionsView(sessions);
  const wrapper = document.createElement('div');
  wrapper.className = 'table-wrapper';
  const table = document.createElement('table');
  const selectHeader = sessionsSelectMode
    ? '<th class="col-select"><input type="checkbox" id="sessions-select-all" aria-label="全选"></th>'
    : '';
  table.innerHTML = `<thead><tr>
      ${selectHeader}
      <th>名称</th><th>平台 / Bot</th><th>类型</th><th>最近消息</th><th>创建时间</th><th>操作</th>
    </tr></thead>`;
  const tbody = document.createElement('tbody');
  let visible = 0;
  for (const group of groups) {
    if (group.title) {
      const header = document.createElement('tr');
      header.className = 'group-row';
      header.innerHTML = `<td colspan="${sessionsSelectMode ? 7 : 6}">${escapeHtml(group.title)} · ${group.rows.length} 个会话</td>`;
      tbody.appendChild(header);
    }
    for (const session of group.rows) {
      tbody.appendChild(renderSessionRow(session));
      visible += 1;
    }
  }
  if (!visible) {
    const row = document.createElement('tr');
    row.innerHTML = `<td colspan="${sessionsSelectMode ? 7 : 6}" class="table-empty">没有符合筛选条件的会话</td>`;
    tbody.appendChild(row);
  }
  table.appendChild(tbody);
  wrapper.appendChild(table);
  content.innerHTML = '';
  content.appendChild(wrapper);

  const selectAll = document.getElementById('sessions-select-all');
  if (selectAll) {
    selectAll.addEventListener('change', event => {
      const checkboxes = [...document.querySelectorAll('#sessions-content input.session-select')];
      for (const checkbox of checkboxes) {
        checkbox.checked = event.currentTarget.checked;
        const key = checkbox.closest('tr')?.getAttribute('data-session-key');
        if (!key) continue;
        if (event.currentTarget.checked) selectedSessions.add(key);
        else selectedSessions.delete(key);
      }
      syncSessionsSelection();
    });
  }
  syncSessionsSelection();
}

// 增量更新 sessions 表格：只增删变化行，保持现有行不动（避免闪烁）
function updateSessionsTable(sessions) {
  const content = document.getElementById('sessions-content');
  const tbody = content.querySelector('tbody');
  if (!tbody) { renderSessionsTable(sessions); return; }

  const newKeys = new Set(sessions.map(s => s.key));
  const existingRows = tbody.querySelectorAll('tr[data-session-key]');
  const existingKeys = new Set();

  // 移除不再存在的行
  existingRows.forEach(row => {
    const key = row.getAttribute('data-session-key');
    if (!newKeys.has(key)) {
      row.remove();
    } else {
      existingKeys.add(key);
    }
  });

  // 添加新行
  sessions.forEach(s => {
    if (!existingKeys.has(s.key)) {
      tbody.appendChild(renderSessionRow(s));
    }
  });
  syncSessionsSelection();
}

async function loadSessions(isRefresh) {
  const loading = document.getElementById('sessions-loading');
  const content = document.getElementById('sessions-content');
  try {
    if (!isRefresh) {
      loading.style.display = 'block';
      content.style.display = 'none';
    }
    const data = await api('/api/v1/sessions');
    sessionsCache = Array.isArray(data.sessions) ? data.sessions : [];
    renderSessionsToolbar();
    if (!isRefresh) {
      renderSessionsTable(sessionsCache);
      loading.style.display = 'none';
      content.style.display = 'block';
    } else {
      // 刷新时保留排序/分组/过滤（否则一刷新就跳回默认顺序，用户会以为筛选没生效）
      renderSessionsTable(sessionsCache);
    }
    refreshSessionFilters();
  } catch (e) {
    if (!isRefresh) {
      loading.innerHTML = '加载失败: ' + escapeHtml(e.message);
    }
  }
}

async function deleteSession(key, button) {
  const actionKey = `session-delete:${key}`;
  if (!beginAction(actionKey, button, '删除中...')) return;
  if (!(await confirmDialog('确定删除会话 ' + key + ' ？该会话的消息也会一并删除。'))) {
    endAction(actionKey, button);
    return;
  }
  try {
    const data = await api('/api/v1/sessions/' + encodeURIComponent(key), { method: 'DELETE' });
    selectedSessions.delete(key);
    sessionsCache = sessionsCache.filter(session => session.key !== key);
    renderSessionsTable(sessionsCache);
    const removed = data?.deleted_messages ? `（同时删除 ${data.deleted_messages} 条消息）` : '';
    showToast('已删除会话' + removed, 'success');
  } catch (e) {
    showToast('删除失败: ' + e.message, 'error');
  } finally {
    endAction(actionKey, button);
  }
}

/** 批量删除当前勾选的会话（一次请求；服务端逐条复用单条删除的语义）。 */
async function batchDeleteSessions(button) {
  const keys = [...selectedSessions];
  if (!keys.length) return;
  const actionKey = 'session-batch-delete';
  if (!beginAction(actionKey, button, '删除中...')) return;
  if (!(await confirmDialog(`确定删除选中的 ${keys.length} 个会话？这些会话的消息也会一并删除。`))) {
    endAction(actionKey, button);
    return;
  }
  try {
    const data = await api('/api/v1/sessions/batch-delete', {
      method: 'POST',
      body: { keys },
    });
    const skipped = new Set((data.skipped || []).map(item => item.key));
    for (const key of keys) {
      if (!skipped.has(key)) selectedSessions.delete(key);
    }
    sessionsCache = sessionsCache.filter(session => !(keys.includes(session.key) && !skipped.has(session.key)));
    renderSessionsTable(sessionsCache);
    const detail = data.deleted_messages ? `，删除 ${data.deleted_messages} 条消息` : '';
    showToast(`已删除 ${data.deleted} 个会话${detail}`, skipped.size ? 'warning' : 'success');
    if (skipped.size) {
      showToast(`${skipped.size} 个会话未删除（授权不足或已不存在）`, 'warning');
    }
  } catch (e) {
    showToast('批量删除失败: ' + e.message, 'error');
  } finally {
    endAction(actionKey, button);
    syncSessionsSelection();
  }
}

// 会话改名：非空自定义名覆盖展示；清空则撤销自定义名，回退自动推导链
async function renameSession(session, button) {
  const key = session.key;
  const actionKey = `session-rename:${key}`;
  if (!beginAction(actionKey, button, '保存中...')) return;
  const input = await promptDialog('会话改名', session.custom_name || '', { message: '留空并确定 = 恢复自动名称' });
  if (input === null) { endAction(actionKey, button); return; }
  const trimmed = input.trim();
  try {
    const data = await api('/api/v1/sessions/' + encodeURIComponent(key), {
      method: 'PUT',
      body: { custom_name: trimmed }
    });
    if (data.session) {
      sessionsCache = sessionsCache.map(item => (item.key === key ? data.session : item));
      renderSessionsTable(sessionsCache);
    }
    showToast(trimmed ? '已更新会话名称' : '已恢复自动名称', 'success');
  } catch (e) {
    showToast('改名失败: ' + e.message, 'error');
  } finally {
    endAction(actionKey, button);
  }
}

// 页头「刷新」：保留当前排序/分组/过滤（loadSessions(true) 不重排）
document.getElementById('sessions-refresh')?.addEventListener('click', async event => {
  const button = event.currentTarget;
  if (!beginAction('sessions-refresh', button, '刷新中...')) return;
  try {
    await loadSessions(true);
  } finally {
    endAction('sessions-refresh', button);
  }
});
