// ─── Bots Tab（bot 实例：bots.yaml 唯一真值 + 热生效；RFC-0002 §4.10） ───
// 与 Adapters 的分工：Adapters 按 transport 类型展示，Bots 按实例增删改查。

let botsPage = 0;
let botsPageSize = 50;
let botsTotal = 0;
let botsPlatformFilter = '';
let botsCache = [];

const BOT_PLATFORM_LABELS = {
  telegram: '✈️ Telegram',
  discord: '🎮 Discord',
  feishu: '📘 飞书',
  qq: '🐧 QQ',
  wechat: '💬 微信',
};

function botPlatformLabel(platform) {
  return BOT_PLATFORM_LABELS[platform] || ('🔌 ' + platform);
}

// 已注册的 transport 类型（下拉数据源）。
// 必须用 /bots/platforms（注册类型）而不是 /bots（实例）：后者在「一个 bot 都还没建」
// 时是空的，会导致「下拉无选项 → 建不了第一个 bot」的死锁。
let botPlatformTypes = null;

async function fetchBotPlatformTypes() {
  if (botPlatformTypes) return botPlatformTypes;
  const data = await api('/api/v1/bots/platforms');
  botPlatformTypes = (data.types || []).map(t => ({ platform: t.platform, displayName: t.display_name, instances: t.instances || 0 }));
  return botPlatformTypes;
}

// 填充「新建/编辑」下拉与顶部过滤栏；extraPlatforms = 当前 bot 的类型（可能插件已卸载）
async function ensureBotPlatformOptions(extraPlatforms = []) {
  const select = document.getElementById('bot-form-platform');
  const filter = document.getElementById('bots-platform-filter');
  try {
    const types = await fetchBotPlatformTypes();
    const platforms = Array.from(new Set([...types.map(t => t.platform), ...extraPlatforms])).sort();

    if (select && select.options.length === 0) {
      types.sort((a, b) => a.platform.localeCompare(b.platform)).forEach(t => {
        const opt = document.createElement('option');
        opt.value = t.platform;
        opt.textContent = t.displayName ? `${botPlatformLabel(t.platform)} · ${t.displayName}` : botPlatformLabel(t.platform);
        select.appendChild(opt);
      });
      // 当前 bot 的类型若已不在列表中（插件卸载），补一项，避免静默改成第一项
      extraPlatforms.forEach(p => {
        if (!select.querySelector(`option[value="${p}"]`)) {
          const opt = document.createElement('option');
          opt.value = p;
          opt.textContent = `${botPlatformLabel(p)}（未注册）`;
          opt.disabled = true;
          select.appendChild(opt);
        }
      });
    }
    if (filter) {
      platforms.forEach(p => {
        if (!filter.querySelector(`option[value="${p}"]`)) {
          const opt = document.createElement('option');
          opt.value = p;
          opt.textContent = botPlatformLabel(p);
          filter.appendChild(opt);
        }
      });
    }
  } catch (e) {
    console.warn('failed to load adapter types', e);
    const errEl = document.getElementById('bot-form-error');
    if (errEl && !errEl.textContent) {
      errEl.textContent = '无法获取已注册平台列表（' + (e.message || e) + '）；请确认网关在运行且已加载适配器。';
    }
  }
}

async function loadBots() {
  const loading = document.getElementById('bots-loading');
  const content = document.getElementById('bots-content');
  if (!loading || !content) return;
  try {
    loading.style.display = 'block';
    content.style.display = 'none';
    await ensureBotPlatformOptions();

    const params = new URLSearchParams({
      limit: String(botsPageSize),
      offset: String(botsPage * botsPageSize),
    });
    if (botsPlatformFilter) params.set('platform', botsPlatformFilter);
    const data = await api('/api/v1/bots?' + params.toString());
    const bots = data.bots || [];
    botsCache = bots;
    botsTotal = data.total || 0;

    content.innerHTML = renderBotsTable(bots);
    content.querySelectorAll('.bot-action').forEach(btn => {
      btn.addEventListener('click', () =>
        botAction(btn.dataset.bot, btn.dataset.action, btn));
    });
    content.querySelectorAll('.bot-edit').forEach(btn => {
      btn.addEventListener('click', () => openBotModal(btn.dataset.bot));
    });
    content.querySelectorAll('.bot-copy').forEach(btn => {
      btn.addEventListener('click', () => copyBot(btn.dataset.bot));
    });

    // 提示：已注册平台但还没有 bot（常见于刚从环境变量迁移上来）
    await renderBotHints(bots);

    const summary = document.getElementById('bots-summary');
    if (summary) {
      const connected = bots.filter(b => b.connected).length;
      summary.textContent = `共 ${botsTotal} 个实例（本页 ${bots.length}，已连接 ${connected}）`;
    }
    const pageLabel = document.getElementById('bots-page');
    if (pageLabel) {
      const from = botsTotal === 0 ? 0 : botsPage * botsPageSize + 1;
      const to = botsPage * botsPageSize + bots.length;
      pageLabel.textContent = `${from}–${to} / ${botsTotal}`;
    }
    const prev = document.getElementById('bots-prev');
    const next = document.getElementById('bots-next');
    if (prev) prev.disabled = botsPage === 0;
    if (next) next.disabled = (botsPage + 1) * botsPageSize >= botsTotal;

    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (e) {
    loading.textContent = '加载失败: ' + e.message;
    loading.style.display = 'block';
  }
}

function renderBotsTable(bots) {
  if (bots.length === 0) {
    return `<div class="card" style="text-align:center;color:var(--text-muted);padding:24px">
      还没有 bot。点击「➕ 新建 bot」创建第一个实例。
    </div>`;
  }
  const rows = bots.map(b => {
    const view = adapterStatusView(
      b.state, b.connected, b.health, b.permanent_failure, b.retry_attempt);
    const statusClass = view.cls;
    const statusText = view.text;
    const retry = b.retry_attempt > 0
      ? `<div style="font-size:11px;color:var(--warning)">重试 ${b.retry_attempt} 次</div>`
      : '';
    // 下次重试倒计时（原先在已删除的 Adapters 卡片里）
    const countdown = (typeof b.next_retry_in_ms === 'number' && b.next_retry_in_ms > 0)
      ? `<div class="retry-countdown" data-retry-until="${Date.now() + b.next_retry_in_ms}"
             style="font-size:11px;color:var(--warning)">下次 ${Math.ceil(b.next_retry_in_ms / 1000)}s 后重试</div>`
      : '';
    const errorHtml = b.last_error
      ? `<div style="font-size:11px;color:var(--danger);max-width:320px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" title="${escapeHtml(b.last_error)}">${escapeHtml(b.last_error)}</div>`
      : '';
    const enabledBadge = b.enabled
      ? '<span class="badge badge-green">已启用</span>'
      : '<span class="badge badge-gray">已停用</span>';
    const tokenBadge = b.token_configured
      ? '<span class="badge badge-blue">凭据已配置</span>'
      : '<span class="badge badge-yellow">无凭据</span>';
    return `<tr data-bot-row="${escapeHtml(b.id)}">
      <td>
        <div style="font-weight:600;color:var(--text-primary)">${escapeHtml(b.id)}</div>
        <div style="font-size:11px;color:var(--text-muted);font-family:var(--font-mono)">${escapeHtml(b.data_dir || '')}</div>
      </td>
      <td>${escapeHtml(botPlatformLabel(b.platform))}</td>
      <td><span class="badge ${statusClass}" title="${escapeHtml(view.title)}">${escapeHtml(statusText)}</span>${retry}${countdown}${errorHtml}</td>
      <td>
        <span class="muted-time" title="${b.last_message_at ? new Date(b.last_message_at).toLocaleString() : '从未收发消息'}">${escapeHtml(formatRelativeTime(b.last_message_at))}</span>
      </td>
      <td>${enabledBadge} ${tokenBadge}</td>
      <td><div class="row-actions">
        <button class="btn btn-sm bot-action" data-bot="${escapeHtml(b.id)}" data-action="start" ${b.connected ? 'disabled' : ''}>启动</button>
        <button class="btn btn-sm bot-action" data-bot="${escapeHtml(b.id)}" data-action="stop" ${b.connected ? '' : 'disabled'}>停止</button>
        <button class="btn btn-sm bot-edit" data-bot="${escapeHtml(b.id)}">编辑</button>
        <button class="btn btn-sm bot-copy" data-bot="${escapeHtml(b.id)}" title="以相同平台新建一个实例">复制</button>
        <button class="btn btn-sm btn-danger bot-action" data-bot="${escapeHtml(b.id)}" data-action="delete">删除</button>
      </div></td>
    </tr>`;
  }).join('');
  return `<div class="table-wrapper"><table>
    <thead><tr><th>Bot ID</th><th>平台</th><th>状态</th><th>最近消息</th><th>配置</th><th>操作</th></tr></thead>
    <tbody>${rows}</tbody>
  </table></div>`;
}

// 复制 bot：同平台新建实例，凭据留空由用户填（多租户常见操作）
async function copyBot(id) {
  const src = botsCache.find(b => b.id === id);
  if (!src) return;
  const suggested = `${src.platform}-copy`;
  const newId = await openDialog({
    title: `复制 bot「${id}」`,
    message: `将创建同平台（${src.platform}）的新实例。\n凭据需要单独填写（不会复制原 bot 的 token）。`,
    inputValue: suggested,
    confirmText: '创建',
  });
  if (!newId) return;
  try {
    await api('/api/v1/bots', {
      method: 'POST',
      body: JSON.stringify({
        id: newId.trim(),
        platform: src.platform,
        enabled: false, // 无凭据先不启动，避免立即进入失败态
      }),
    });
    showToast(`已创建 ${newId}（未启用；补凭据后启用）`, 'success');
    await loadBots();
    openBotModal(newId.trim());
  } catch (e) {
    showToast('复制失败: ' + e.message, 'error');
  }
}

// 启停/删除（删除走确认对话框；会话/消息按 TTL 保留）
async function botAction(id, action, button) {
  const key = `bot:${action}:${id}`;
  if (!beginAction(key, button)) return;
  try {
    if (action === 'delete') {
      const ok = await openDialog({
        title: '删除 bot',
        message: `确认删除 bot「${id}」？\n\n实例会立即停止，定义会从 bots.yaml 移除。\n历史会话与消息按 TTL 保留，不会级联删除。`,
        confirmText: '删除',
        danger: true,
      });
      if (!ok) return;
      await api('/api/v1/bots/' + encodeURIComponent(id), { method: 'DELETE' });
      showToast(`已删除 bot ${id}`, 'success');
    } else if (action === 'start') {
      await api(`/api/v1/bots/${encodeURIComponent(id)}/start`, { method: 'POST' });
      showToast(`已请求启动 ${id}（连接中）`, 'info');
    } else if (action === 'stop') {
      await api(`/api/v1/bots/${encodeURIComponent(id)}/stop`, { method: 'POST' });
      showToast(`已停止 ${id}`, 'success');
    }
    await loadBots();
  } catch (e) {
    showToast('操作失败: ' + e.message, 'error');
  } finally {
    endAction(key, button);
  }
}

// 生成一个未被占用的 bot id（大小写不敏感查重，与后端一致）。
// 规则：<platform> → <platform>-2 → <platform>-3 …（跳过已占用的）
function suggestBotId(platform, existingIds) {
  if (!platform) return '';
  const used = new Set((existingIds || []).map(id => id.toLowerCase()));
  if (!used.has(platform.toLowerCase())) return platform;
  for (let n = 2; n < 1000; n++) {
    const candidate = `${platform}-${n}`;
    if (!used.has(candidate.toLowerCase())) return candidate;
  }
  return `${platform}-${Date.now().toString(36)}`;
}

// 拉取全部 bot id（建议功能需要跨页的完整列表；失败则退回当前页缓存）
async function fetchAllBotIds() {
  try {
    const data = await api('/api/v1/bots?limit=500');
    return (data.bots || []).map(b => b.id);
  } catch {
    return botsCache.map(b => b.id);
  }
}

async function applySuggestedBotId() {
  const select = document.getElementById('bot-form-platform');
  const input = document.getElementById('bot-form-id');
  if (!select || !input || input.disabled) return;
  const ids = await fetchAllBotIds();
  input.value = suggestBotId(select.value, ids);
  input.focus();
  input.select();
}

// Bots 页「下次重试」倒计时走秒（1s；仅 Bots 标签激活时）
setInterval(() => {
  const tab = document.getElementById('tab-bots');
  if (!tab || !tab.classList.contains('active')) return;
  document.querySelectorAll('[data-retry-until]').forEach(el => {
    const until = Number(el.dataset.retryUntil || 0);
    if (!until) return;
    const remain = until - Date.now();
    el.textContent = remain <= 0 ? '即将重试…' : `下次 ${Math.ceil(remain / 1000)}s 后重试`;
  });
}, 1000);

// 打开新建/编辑弹窗；id 为空 = 新建
async function openBotModal(id) {
  const modal = document.getElementById('bot-modal');
  if (!modal) return;
  const bot = id ? botsCache.find(b => b.id === id) : null;
  await ensureBotPlatformOptions(bot ? [bot.platform] : []);

  document.getElementById('bot-modal-title').textContent = bot ? `编辑 bot：${bot.id}` : '新建 bot';
  const idInput = document.getElementById('bot-form-id');
  idInput.value = bot ? bot.id : '';
  idInput.disabled = !!bot; // 路由身份不可改（会话 key/target 前缀）
  const platformSelect = document.getElementById('bot-form-platform');
  if (bot) {
    platformSelect.value = bot.platform;
  } else if (platformSelect.options.length > 0) {
    platformSelect.selectedIndex = 0;
    // 新建时默认给一个不冲突的 id，用户可直接改
    if (!idInput.value) {
      const ids = await fetchAllBotIds();
      idInput.value = suggestBotId(platformSelect.value, ids);
    }
  }
  document.getElementById('bot-form-token').value = '';
  document.getElementById('bot-form-token').placeholder = bot && bot.token_configured
    ? '已配置（留空 = 保持不变）'
    : '留空 = 不设置；建议填写 ${TELEGRAM_BOT_TOKEN}';
  document.getElementById('bot-form-clear-token').checked = false;
  // 「清空已有凭据」只对编辑有意义；新建时隐藏整行
  const clearRow = document.getElementById('bot-form-clear-token-row');
  if (clearRow) clearRow.style.display = bot ? '' : 'none';
  document.getElementById('bot-form-base-url').value = '';
  document.getElementById('bot-form-data-dir').value = bot ? (bot.data_dir || '') : '';
  document.getElementById('bot-form-enabled').checked = bot ? !!bot.enabled : true;
  document.getElementById('bot-form-error').textContent = '';
  modal.dataset.botId = bot ? bot.id : '';
  modal.style.display = 'flex';
  document.body.style.overflow = 'hidden';
}

function closeBotModal() {
  const modal = document.getElementById('bot-modal');
  if (!modal) return;
  modal.style.display = 'none';
  delete modal.dataset.botId;
  document.body.style.overflow = '';
}

async function saveBotModal(button) {
  const modal = document.getElementById('bot-modal');
  const editingId = modal.dataset.botId || '';
  const id = document.getElementById('bot-form-id').value.trim();
  const platform = document.getElementById('bot-form-platform').value;
  const token = document.getElementById('bot-form-token').value;
  const clearToken = document.getElementById('bot-form-clear-token').checked;
  const baseUrl = document.getElementById('bot-form-base-url').value.trim();
  const dataDir = document.getElementById('bot-form-data-dir').value.trim();
  const enabled = document.getElementById('bot-form-enabled').checked;
  const errorEl = document.getElementById('bot-form-error');

  const fail = msg => { errorEl.textContent = msg; };
  if (!editingId && !id) return fail('请填写 Bot ID');
  if (!platform) return fail('请选择平台');

  const payload = { enabled };
  if (token) payload.token = token;
  if (clearToken) payload.clearToken = true;
  if (baseUrl) payload.baseUrl = baseUrl;
  if (dataDir) payload.dataDir = dataDir;

  const key = `bot:save:${editingId || id}`;
  if (!beginAction(key, button, '保存中…')) return;
  try {
    if (editingId) {
      await api('/api/v1/bots/' + encodeURIComponent(editingId), {
        method: 'PATCH',
        body: JSON.stringify(payload),
      });
      showToast(`已更新 ${editingId}`, 'success');
    } else {
      await api('/api/v1/bots', {
        method: 'POST',
        body: JSON.stringify({ id, platform, ...payload }),
      });
      showToast(`已创建 ${id}（连接中）`, 'success');
    }
    closeBotModal();
    await loadBots();
  } catch (e) {
    fail(e.message || '保存失败');
  } finally {
    endAction(key, button);
  }
}

// 事件绑定（本文件在所有 tab 脚本之后、tail 之前执行）
document.addEventListener('DOMContentLoaded', () => {
  document.getElementById('bot-form-id-suggest')?.addEventListener('click', () => {
    void applySuggestedBotId();
  });
  document.getElementById('bot-form-platform')?.addEventListener('change', async (e) => {
    const idInput = document.getElementById('bot-form-id');
    // 只在「新建 + id 为空」时自动填；已填内容（含编辑态）不动
    if (idInput && !idInput.disabled && !idInput.value.trim()) {
      const ids = await fetchAllBotIds();
      idInput.value = suggestBotId(e.target.value, ids);
    }
  });

  const newBtn = document.getElementById('bots-new-btn');
  if (newBtn) newBtn.addEventListener('click', () => openBotModal(''));
  const refresh = document.getElementById('bots-refresh');
  if (refresh) refresh.addEventListener('click', () => loadBots());
  const filter = document.getElementById('bots-platform-filter');
  if (filter) filter.addEventListener('change', () => {
    botsPlatformFilter = filter.value;
    botsPage = 0;
    loadBots();
  });
  const prev = document.getElementById('bots-prev');
  if (prev) prev.addEventListener('click', () => {
    if (botsPage > 0) { botsPage -= 1; loadBots(); }
  });
  const next = document.getElementById('bots-next');
  if (next) next.addEventListener('click', () => {
    if ((botsPage + 1) * botsPageSize < botsTotal) { botsPage += 1; loadBots(); }
  });
  const cancel = document.getElementById('bot-form-cancel');
  if (cancel) cancel.addEventListener('click', closeBotModal);
  const save = document.getElementById('bot-form-save');
  if (save) save.addEventListener('click', () => saveBotModal(save));
});


// ── 提示卡：已注册平台没有对应 bot 时引导创建 ─────────────────
async function renderBotHints(bots) {
  const hint = document.getElementById('bots-hint');
  if (!hint) return;
  try {
    const typesData = await api('/api/v1/bots/platforms');
    const registered = (typesData.types || []).map(t => t.platform);
    const configured = new Set(bots.map(b => b.platform));
    const missing = registered.filter(p => !configured.has(p));
    if (missing.length === 0) {
      hint.style.display = 'none';
      return;
    }
    hint.style.display = 'block';
    hint.innerHTML = `<div class="card" style="border-color:var(--warning);margin-bottom:12px">
      <div style="font-size:13px;color:var(--text-secondary)">
        💡 检测到 <strong>${missing.length}</strong> 个已注册但没有 bot 实例的平台：
        ${missing.map(p => `<code>${escapeHtml(p)}</code>`).join('、')}
        。<br>
        <span style="font-size:12px;color:var(--text-muted)">
          自 v0.0.48 起必须显式创建 bot（不再"设了环境变量就自动启用"）。
          点「➕ 新建 bot」选择平台即可；token 建议写 <code>${'$'}{'${VAR}'}</code> 引用。
        </span>
      </div>
    </div>`;
  } catch {
    hint.style.display = 'none';
  }
}

// ── 批量导入：粘贴 bots.yaml 片段 / YAML 数组 ───────────────────
function openImportModal() {
  const modal = document.getElementById('bots-import-modal');
  if (!modal) return;
  document.getElementById('bots-import-text').value = '';
  document.getElementById('bots-import-error').textContent = '';
  document.getElementById('bots-import-progress').textContent = '';
  modal.style.display = 'flex';
  document.body.style.overflow = 'hidden';
}

function closeImportModal() {
  const modal = document.getElementById('bots-import-modal');
  if (!modal) return;
  modal.style.display = 'none';
  document.body.style.overflow = '';
}

// 极简 YAML 解析：只支持本页需要的形状（顶层 bots: 列表 或 直接列表），
// 每条记录是 key: value 的扁平映射。避免为了一个导入框引入 YAML 库。
function parseBotsYaml(text) {
  const lines = text.split(/\r?\n/);
  const bots = [];
  let current = null;
  let sawBotsKey = false;
  for (const raw of lines) {
    const line = raw.replace(/\t/g, '  ');
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    if (/^bots\s*:\s*$/.test(trimmed)) { sawBotsKey = true; continue; }
    if (/^version\s*:/.test(trimmed)) continue;

    const itemMatch = trimmed.match(/^-\s*(.*)$/);
    if (itemMatch) {
      if (current) bots.push(current);
      current = {};
      const rest = itemMatch[1].trim();
      if (rest) parsePair(rest, current);
      continue;
    }
    if (!current) {
      // 顶层直接是 key: value（视为一条 bot）
      current = {};
    }
    parsePair(trimmed, current);
  }
  if (current) bots.push(current);
  void sawBotsKey;
  return bots.filter(b => Object.keys(b).length > 0);
}

function parsePair(text, target) {
  const idx = text.indexOf(':');
  if (idx <= 0) return;
  const key = text.slice(0, idx).trim();
  let value = text.slice(idx + 1).trim();
  if (value.length >= 2 && ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'")))) {
    value = value.slice(1, -1);
  }
  if (value === 'true' || value === 'false') {
    target[key] = value === 'true';
  } else if (value !== '') {
    target[key] = value;
  }
}

async function runImport(button) {
  const errorEl = document.getElementById('bots-import-error');
  const progressEl = document.getElementById('bots-import-progress');
  errorEl.textContent = '';
  const text = document.getElementById('bots-import-text').value;
  const parsed = parseBotsYaml(text);
  if (parsed.length === 0) {
    errorEl.textContent = '没有解析到任何 bot 定义（需要 id 与 platform）';
    return;
  }
  const key = 'bots:import';
  if (!beginAction(key, button, '导入中…')) return;
  let ok = 0;
  const failures = [];
  for (const [i, bot] of parsed.entries()) {
    progressEl.textContent = `进度 ${i + 1}/${parsed.length}`;
    if (!bot.id || !bot.platform) {
      failures.push(`第 ${i + 1} 条缺少 id 或 platform`);
      continue;
    }
    try {
      await api('/api/v1/bots', {
        method: 'POST',
        body: JSON.stringify({
          id: bot.id,
          platform: bot.platform,
          enabled: bot.enabled !== false,
          token: bot.token,
          tokenFile: bot.tokenFile || bot.token_file,
          baseUrl: bot.baseUrl || bot.base_url,
          dataDir: bot.dataDir || bot.data_dir,
        }),
      });
      ok += 1;
    } catch (e) {
      failures.push(`${bot.id}: ${e.message}`);
    }
  }
  endAction(key, button);
  progressEl.textContent = `完成：成功 ${ok} / ${parsed.length}`;
  if (failures.length) {
    errorEl.textContent = failures.join('\n');
  } else {
    closeImportModal();
    showToast(`已导入 ${ok} 个 bot`, 'success');
  }
  await loadBots();
}

// 绑定导入按钮
document.addEventListener('DOMContentLoaded', () => {
  document.getElementById('bots-import-btn')?.addEventListener('click', openImportModal);
  document.getElementById('bots-import-cancel')?.addEventListener('click', closeImportModal);
  const runBtn = document.getElementById('bots-import-run');
  if (runBtn) runBtn.addEventListener('click', () => runImport(runBtn));
});
