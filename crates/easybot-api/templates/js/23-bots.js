// ─── Bots Tab（bot 实例：bots.yaml 唯一真值 + 热生效；RFC-0002 §4.10） ───
// 与 Adapters 的分工：Adapters 按 transport 类型展示，Bots 按实例增删改查。

let botsPage = 0;
let botsPageSize = 50;
let botsTotal = 0;
let botsPlatformFilter = '';
let botsCache = [];
// Bot ID 是否仍处于「自动跟随平台」状态：用户手动输入过就不再自动改。
let botIdAuto = true;
// 跨页的完整 id 列表（建议/查重需要看到全部；拉一次缓存）
let allBotIdsCache = null;

// 各平台的凭据形态（**这是唯一真值**：弹窗字段、导入说明、示例都由它生成）。
//
// 为什么不能让用户自己猜：
// - Telegram / Discord 只要一个 Bot Token；
// - 飞书 / QQ 要 AppID + AppSecret 两段（AppSecret 走 `token` 字段，AppID 走 `extra.app_id`）；
// - 微信个人号没有可填的凭据，靠扫码登录。
const BOT_CREDENTIAL_SPECS = {
  telegram: {
    appId: false,
    tokenLabel: 'Bot Token',
    tokenPlaceholder: '123456789:AA...',
    hint: '在 Telegram 里找 <b>@BotFather</b> → <code>/newbot</code>，拿到的整串 token。',
  },
  discord: {
    appId: false,
    tokenLabel: 'Bot Token',
    tokenPlaceholder: 'MTAx...',
    hint: 'Discord Developer Portal → 应用 → <b>Bot</b> → Reset Token；并开启 <b>Message Content Intent</b>。',
  },
  feishu: {
    appId: true,
    appIdLabel: 'App ID',
    appIdPlaceholder: 'cli_xxxxxxxxxxxx',
    tokenLabel: 'App Secret',
    tokenPlaceholder: '飞书应用的 App Secret',
    hint: '飞书开放平台 → 开发者后台 → 你的应用 → 凭证与基础信息（App ID + App Secret）。',
  },
  qq: {
    appId: true,
    appIdLabel: 'App ID',
    appIdPlaceholder: '102345678',
    tokenLabel: 'App Secret',
    tokenPlaceholder: 'QQ 机器人的 AppSecret',
    hint: 'QQ 开放平台 → 机器人 → 开发设置（AppID + AppSecret；旧的静态 Bot Token 已不可用）。',
  },
  wechat: {
    appId: false,
    noCredentials: true,
    hint: '微信个人号用扫码登录：保存并启用后，按服务端日志里打印的二维码扫码即可，这里不用填。',
  },
};

// 未知平台（插件）按通用单个 token 处理
const DEFAULT_CREDENTIAL_SPEC = {
  appId: false,
  tokenLabel: 'Token',
  tokenPlaceholder: '凭据',
  hint: '按插件文档填写该平台要求的凭据。',
};

function botCredentialSpec(platform) {
  return BOT_CREDENTIAL_SPECS[platform] || DEFAULT_CREDENTIAL_SPEC;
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
        opt.textContent = botPlatformOptionLabel(t.platform, t.displayName);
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
      errEl.textContent = '无法获取已注册平台列表（' + (e.message || e) + '）；请确认网关在运行、且该平台的内置支持或插件已加载。';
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
    // 空态里的行动按钮（避免用户还要回到顶部找工具栏）
    content.querySelectorAll('.bot-login').forEach(btn => {
      btn.addEventListener('click', () => openLoginModal(btn.dataset.bot));
    });
    content.querySelector('[data-action="new-bot"]')?.addEventListener('click', () => openBotModal(''));
    content.querySelector('[data-action="import-bot"]')?.addEventListener('click', openImportModal);

    // 提示：已注册平台但还没有 bot（常见于刚从环境变量迁移上来）
    await renderBotHints(bots);

    const pager = botsPagerState(botsTotal, botsPage, botsPageSize, bots.length);
    const connected = bots.filter(b => b.connected).length;
    const summary = document.getElementById('bots-summary');
    if (summary) {
      summary.textContent = botsTotal === 0
        ? pager.range
        : `共 ${botsTotal} 个实例 · ${pager.range} · 已连接 ${connected}`;
    }
    const pageLabel = document.getElementById('bots-page');
    if (pageLabel) pageLabel.textContent = pager.label;
    const prev = document.getElementById('bots-prev');
    const next = document.getElementById('bots-next');
    if (prev) prev.disabled = pager.prevDisabled;
    if (next) next.disabled = pager.nextDisabled;

    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (e) {
    loading.textContent = '加载失败: ' + e.message;
    loading.style.display = 'block';
  }
}

// 翻页状态（纯函数，便于单测）：页码文案 + 统计文案 + 按钮禁用。
// 页码用「当页 / 总页数」，统计用「共 N · 第 a–b 条 · 已连接 c」，
// 两者分列翻页区左右两侧，避免挤在按钮中间导致对不齐。
function botsPagerState(total, page, pageSize, pageCount) {
  const pages = Math.max(1, Math.ceil(total / pageSize));
  const from = total === 0 ? 0 : page * pageSize + 1;
  const to = page * pageSize + (pageCount || 0);
  return {
    pages,
    label: `${page + 1} / ${pages}`,
    range: total === 0 ? '共 0 个实例' : `第 ${from}–${to} 条`,
    prevDisabled: page === 0,
    nextDisabled: (page + 1) * pageSize >= total,
  };
}

function renderBotsTable(bots) {
  if (bots.length === 0) {
    return uiEmptyState({
      iconName: 'bot',
      title: '还没有 bot',
      description: '点击上方「新建 bot」创建第一个实例，或用「批量导入」一次粘贴多个平台。',
      actionHtml: `<div class="ui-empty-actions">
        ${uiButton({ label: '新建 bot', icon: 'plus', variant: 'primary', dataset: { action: 'new-bot' } })}
        ${uiButton({ label: '批量导入', icon: 'upload', dataset: { action: 'import-bot' } })}
      </div>`,
    });
  }
  const rows = bots.map(b => {
    const view = adapterStatusView(
      b.state, b.connected, b.health, b.permanent_failure, b.retry_attempt);
    const retry = b.retry_attempt > 0
      ? `<div class="cell-sub cell-warn">重试 ${b.retry_attempt} 次</div>`
      : '';
    // 下次重试倒计时（原先在已删除的 Adapters 卡片里）
    const countdown = (typeof b.next_retry_in_ms === 'number' && b.next_retry_in_ms > 0)
      ? `<div class="cell-sub cell-warn retry-countdown" data-retry-until="${Date.now() + b.next_retry_in_ms}">下次 ${Math.ceil(b.next_retry_in_ms / 1000)}s 后重试</div>`
      : '';
    const errorHtml = b.last_error
      ? `<div class="cell-sub cell-error" title="${escapeHtml(b.last_error)}">${escapeHtml(b.last_error)}</div>`
      : '';
    const enabledBadge = b.enabled
      ? '<span class="badge badge-green">已启用</span>'
      : '<span class="badge badge-gray">已停用</span>';
    // 微信没有「可填的凭据」：状态由扫码登录决定，不能因为它没 token 就显示「待扫码」。
    const isWechat = b.platform === 'wechat';
    const tokenBadge = renderCredentialBadge(b, isWechat);

    const toggle = b.connected
      ? uiButton({ label: '停止', icon: 'stop', size: 'sm', dataset: { bot: b.id, action: 'stop' }, className: 'bot-action' })
      : uiButton({ label: '启动', icon: 'play', size: 'sm', dataset: { bot: b.id, action: 'start' }, className: 'bot-action', disabled: false });

    // 微信需要扫码：未连接时直接给一个入口，用户不用去翻日志
    const loginBtn = (b.platform === 'wechat' && !b.connected)
      ? uiButton({
        label: '扫码登录',
        icon: 'qr',
        size: 'sm',
        variant: 'primary',
        dataset: { bot: b.id },
        className: 'bot-login',
        title: '在网页上显示登录二维码',
      })
      : '';

    const actions = [
      loginBtn,
      toggle,
      uiButton({ label: '修复', icon: 'tool', size: 'sm', dataset: { bot: b.id, action: 'repair' }, className: 'bot-action', title: '重读配置并重新连接（改了凭据/卡住时用）' }),
      uiButton({ label: '编辑', icon: 'edit', size: 'sm', dataset: { bot: b.id }, className: 'bot-edit' }),
      uiButton({ label: '复制', icon: 'copy', size: 'sm', dataset: { bot: b.id }, className: 'bot-copy', title: '以相同平台新建一个实例' }),
      uiButton({ label: '删除', icon: 'trash', size: 'sm', variant: 'danger', dataset: { bot: b.id, action: 'delete' }, className: 'bot-action' }),
    ].join('');

    return `<tr data-bot-row="${escapeHtml(b.id)}">
      <td>
        <div class="cell-title">${escapeHtml(b.id)}</div>
        <div class="cell-mono">${escapeHtml(b.data_dir || '')}</div>
      </td>
      <td>${platformHtml(b.platform)}</td>
      <td><span class="badge ${view.cls}" title="${escapeHtml(view.title)}">${escapeHtml(view.text)}</span>${retry}${countdown}${errorHtml}</td>
      <td>
        <span class="muted-time" title="${b.last_message_at ? new Date(b.last_message_at).toLocaleString() : '从未收发消息'}">${escapeHtml(formatRelativeTime(b.last_message_at))}</span>
      </td>
      <td>${enabledBadge} ${tokenBadge}</td>
      <td class="col-actions"><div class="row-actions">${actions}</div></td>
    </tr>`;
  }).join('');
  return `<div class="table-wrapper"><table>
    <thead><tr><th>Bot ID</th><th>平台</th><th>状态</th><th>最近消息</th><th>配置</th><th class="col-actions">操作</th></tr></thead>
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
      body: {
        id: newId.trim(),
        platform: src.platform,
        enabled: false, // 无凭据先不启动，避免立即进入失败态
      },
    });
    showToast(`已创建 ${newId}（未启用；补凭据后启用）`, 'success');
    invalidateBotIdCache();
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
      invalidateBotIdCache();
    } else if (action === 'start') {
      await api(`/api/v1/bots/${encodeURIComponent(id)}/start`, { method: 'POST' });
      showToast(`已请求启动 ${id}（连接中）`, 'info');
    } else if (action === 'stop') {
      await api(`/api/v1/bots/${encodeURIComponent(id)}/stop`, { method: 'POST' });
      showToast(`已停止 ${id}`, 'success');
    } else if (action === 'repair') {
      // 重读磁盘配置 → 重启；失败原因（缺凭据/被平台拒绝）直接显示
      await api(`/api/v1/bots/${encodeURIComponent(id)}/repair`, { method: 'POST' });
      showToast(`已重新连接 ${id}`, 'success');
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
async function fetchAllBotIds(force = false) {
  if (allBotIdsCache && !force) return allBotIdsCache;
  try {
    const data = await api('/api/v1/bots?limit=500');
    allBotIdsCache = (data.bots || []).map(b => b.id);
    return allBotIdsCache;
  } catch {
    return botsCache.map(b => b.id);
  }
}

// bot 列表变更后让 id 缓存失效（新建/删除/导入/清理都会改集合）
function invalidateBotIdCache() {
  allBotIdsCache = null;
}

async function applySuggestedBotId() {
  const select = document.getElementById('bot-form-platform');
  const input = document.getElementById('bot-form-id');
  if (!select || !input || input.disabled) return;
  const ids = await fetchAllBotIds();
  input.value = suggestBotId(select.value, ids);
  botIdAuto = true;
  input.focus();
  input.select();
}

// 按平台渲染凭据字段：该平台不需要的字段直接隐藏（不留下会误导人的空输入框）。
// 凭据来源（token_source）→ 界面文案。
// 「凭据已配置」不够用：用户需要知道密钥到底在哪 —— 托管文件、自己的 tokenFile、
// 环境变量，还是（不推荐的）明文写在 bots.yaml 里。
const CREDENTIAL_SOURCE_LABELS = {
  managed: { text: '凭据·托管', title: '由 EasyBot 托管：{config_dir}/secrets/bot-<id>.token（0600）' },
  file: { text: '凭据·文件', title: '来自你自己的 tokenFile（路径见 bots.yaml）；EasyBot 只读不改' },
  env: { text: '凭据·环境变量', title: '配置里是 ${VAR} 引用，值来自环境变量或 secrets/*.secret 文件' },
  inline: { text: '凭据·配置内', title: '明文写在 bots.yaml（建议改到 secrets/ 或环境变量）' },
};

function renderCredentialBadge(bot, isWechat) {
  if (!bot.token_configured) {
    if (isWechat) {
      return bot.connected
        ? '<span class="badge badge-blue">已扫码登录</span>'
        : '<span class="badge badge-yellow">待扫码登录</span>';
    }
    return '<span class="badge badge-yellow">缺凭据</span>';
  }
  const source = CREDENTIAL_SOURCE_LABELS[bot.token_source] || CREDENTIAL_SOURCE_LABELS.managed;
  return `<span class="badge badge-blue" title="${escapeHtml(source.title)}">${escapeHtml(source.text)}</span>`;
}

// 凭据字段说明：换了会发生什么（编辑弹窗内展示）
function credentialSourceHint(bot) {
  if (!bot) return '';
  const source = bot.token_source || 'none';
  if (source === 'managed') {
    return '当前凭据由 EasyBot 托管（secrets/bot-<id>.token）。在下面填写新值会覆盖它。';
  }
  if (source === 'file') {
    return '当前凭据来自你自己的 tokenFile（bots.yaml 里的路径）。在这里填写新值会改用托管文件'
      + '（原文件保持不动，可随时改回去）；想直接替换原文件，请改文件后点「修复」。';
  }
  if (source === 'env') {
    return '当前凭据来自环境变量（${VAR}）。在这里填写新值会覆盖为托管文件。';
  }
  return '';
}

function renderBotCredentialFields(platform, bot) {
  const spec = botCredentialSpec(platform);
  const appIdGroup = document.getElementById('bot-form-app-id-group');
  const tokenGroup = document.getElementById('bot-form-token-group');
  const tokenInput = document.getElementById('bot-form-token');
  const appIdInput = document.getElementById('bot-form-app-id');
  const tokenLabel = document.getElementById('bot-form-token-label');
  const appIdLabel = document.getElementById('bot-form-app-id-label');
  const hint = document.getElementById('bot-form-credential-hint');
  const note = document.getElementById('bot-form-credential-note');
  const title = document.getElementById('bot-form-credential-title');
  const clearRow = document.getElementById('bot-form-clear-token-row');
  if (!tokenGroup || !tokenInput) return;

  const needsCredentials = !spec.noCredentials;
  if (title) title.style.display = needsCredentials ? '' : 'none';
  tokenGroup.style.display = needsCredentials ? '' : 'none';
  if (appIdGroup) appIdGroup.style.display = spec.appId ? '' : 'none';

  if (tokenLabel) tokenLabel.textContent = spec.tokenLabel || 'Token';
  tokenInput.placeholder = bot && bot.token_configured
    ? '已保存 · 留空表示保持不变'
    : (spec.tokenPlaceholder || '');
  tokenInput.value = '';

  if (appIdInput) {
    appIdInput.value = bot && bot.app_id ? bot.app_id : '';
    appIdInput.placeholder = spec.appIdPlaceholder || '';
  }
  if (appIdLabel) appIdLabel.textContent = spec.appIdLabel || 'App ID';

  if (hint) {
    hint.style.display = needsCredentials ? '' : 'none';
    // 编辑既有实例时，先说清「当前凭据从哪来、换了会发生什么」
    const sourceHint = needsCredentials ? credentialSourceHint(bot) : '';
    hint.innerHTML = needsCredentials
      ? `${spec.hint || ''}${sourceHint ? `<div class="credential-source-hint">${escapeHtml(sourceHint)}</div>` : ''}`
      : '';
  }
  if (note) {
    note.innerHTML = needsCredentials
      ? ''
      : uiNote({ tone: 'info', iconName: 'info', html: escapeHtml(spec.hint || '') });
  }

  // 「清除已保存的凭据」只在编辑且已有凭据时才有意义
  if (clearRow) {
    const show = !!bot && needsCredentials && (bot.token_configured || !!bot.app_id);
    clearRow.style.display = show ? '' : 'none';
    if (!show) document.getElementById('bot-form-clear-token').checked = false;
  }
}

function botFormCredentialValues() {
  return {
    token: document.getElementById('bot-form-token')?.value.trim() || '',
    appId: document.getElementById('bot-form-app-id')?.value.trim() || '',
    clearToken: !!document.getElementById('bot-form-clear-token')?.checked,
  };
}

// 新建时把 Bot ID 同步成「当前平台的建议值」（用户手改过就不再自动覆盖）
async function syncBotIdWithPlatform(force = false) {
  const select = document.getElementById('bot-form-platform');
  const input = document.getElementById('bot-form-id');
  if (!select || !input || input.disabled) return;
  if (!force && !botIdAuto) return;
  const ids = await fetchAllBotIds();
  input.value = suggestBotId(select.value, ids);
  botIdAuto = true;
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
async function openBotModal(id, presetPlatform) {
  const modal = document.getElementById('bot-modal');
  if (!modal) return;
  const bot = id ? botsCache.find(b => b.id === id) : null;
  await ensureBotPlatformOptions(bot ? [bot.platform] : []);

  document.getElementById('bot-modal-title').textContent = bot ? `编辑 ${bot.id}` : '新建 bot';
  const subtitle = document.getElementById('bot-modal-subtitle');
  if (subtitle) {
    subtitle.textContent = bot
      ? `${bot.platform} · 修改后立即写入 bots.yaml`
      : 'bots.yaml 中的一个独立实例；保存后立即生效';
  }
  const idInput = document.getElementById('bot-form-id');
  idInput.value = bot ? bot.id : '';
  idInput.disabled = !!bot; // 路由身份不可改（会话 key/target 前缀）
  const platformSelect = document.getElementById('bot-form-platform');
  if (bot) {
    platformSelect.value = bot.platform;
    botIdAuto = false;
  } else {
    if (presetPlatform && platformSelect.querySelector(`option[value="${presetPlatform}"]`)) {
      platformSelect.value = presetPlatform;
    } else if (platformSelect.options.length > 0 && !platformSelect.value) {
      platformSelect.selectedIndex = 0;
    }
    // 新建：默认给一个不冲突的 id，并随平台切换自动跟随
    botIdAuto = true;
    await syncBotIdWithPlatform(true);
  }
  renderBotCredentialFields(platformSelect.value, bot);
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
  const { token, appId, clearToken } = botFormCredentialValues();
  const enabled = document.getElementById('bot-form-enabled').checked;
  const errorEl = document.getElementById('bot-form-error');
  const spec = botCredentialSpec(platform);
  const bot = editingId ? botsCache.find(item => item.id === editingId) : null;

  const fail = msg => { errorEl.textContent = msg; };
  errorEl.textContent = '';
  if (!editingId && !id) return fail('请填写 Bot ID');
  if (!/^[a-z0-9_-]{1,32}$/.test(id) && !editingId) {
    return fail('Bot ID 只能包含小写字母、数字、- 和 _，长度 1–32');
  }
  if (!platform) return fail('请选择平台');
  // 新建时按平台校验必填项（编辑时留空 = 保持不变）
  if (!editingId && !spec.noCredentials) {
    if (spec.appId && !appId) return fail(`请填写 ${spec.appIdLabel || 'App ID'}`);
    if (!token) return fail(`请填写 ${spec.tokenLabel || 'Token'}`);
  }
  if (spec.appId && !appId && !editingId) return fail('请填写 App ID');

  const payload = { enabled };
  if (token) payload.token = token;
  if (clearToken) payload.clear_token = true;
  if (spec.appId && appId) payload.app_id = appId;

  const key = `bot:save:${editingId || id}`;
  if (!beginAction(key, button, '保存中…')) return;
  try {
    if (editingId) {
      await api('/api/v1/bots/' + encodeURIComponent(editingId), {
        method: 'PATCH',
        body: payload,
      });
      showToast(`已更新 ${editingId}`, 'success');
    } else {
      await api('/api/v1/bots', {
        method: 'POST',
        body: { id, platform, ...payload },
      });
      showToast(`已创建 ${id}（连接中）`, 'success');
    }
    closeBotModal();
    invalidateBotIdCache();
    await loadBots();
    // 微信实例需要扫码：直接打开二维码，省得用户去翻日志
    if (!editingId && platform === 'wechat' && enabled) {
      await openLoginModal(id);
    }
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
  const idInput = document.getElementById('bot-form-id');
  // 用户手动改过 id → 不再自动跟随平台
  idInput?.addEventListener('input', () => { botIdAuto = false; });
  document.getElementById('bot-form-platform')?.addEventListener('change', async (e) => {
    if (idInput?.disabled) return; // 编辑态：平台与 id 都不可改
    renderBotCredentialFields(e.target.value, null);
    await syncBotIdWithPlatform();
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
  document.getElementById('bot-modal-close')?.addEventListener('click', closeBotModal);
  // 点遮罩空白处关闭（与其它弹窗一致）
  document.getElementById('bot-modal')?.addEventListener('click', e => {
    if (e.target.id === 'bot-modal') closeBotModal();
  });
  const save = document.getElementById('bot-form-save');
  if (save) save.addEventListener('click', () => saveBotModal(save));
});


// ── 提示卡：已注册平台没有对应 bot 时引导创建 ─────────────────
// 「不再提示」记住的平台集合（按用户浏览器；换了插件仍会提示新的平台）
const BOTS_HINT_DISMISS_KEY = 'easybot_bots_hint_dismissed';

function dismissedHintPlatforms() {
  try {
    const raw = localStorage.getItem(BOTS_HINT_DISMISS_KEY);
    const parsed = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.map(String) : []);
  } catch {
    return new Set();
  }
}

function dismissHintPlatforms(platforms) {
  try {
    const all = dismissedHintPlatforms();
    platforms.forEach(p => all.add(p));
    localStorage.setItem(BOTS_HINT_DISMISS_KEY, JSON.stringify([...all]));
  } catch { /* 隐私模式/禁用 localStorage：本次隐藏即可 */ }
}

async function renderBotHints(bots) {
  const hint = document.getElementById('bots-hint');
  if (!hint) return;
  try {
    const typesData = await api('/api/v1/bots/platforms');
    const types = typesData.types || [];
    const configured = new Set(bots.map(b => b.platform));
    const dismissed = dismissedHintPlatforms();
    const missing = types
      .filter(t => !configured.has(t.platform) && !dismissed.has(t.platform))
      .map(t => ({ platform: t.platform, plugin: t.plugin || null }));
    if (missing.length === 0) {
      hint.style.display = 'none';
      return;
    }

    hint.style.display = 'block';
    const chips = missing.map(item => uiButton({
      label: botPlatformLabel(item.platform),
      icon: 'plus',
      size: 'sm',
      variant: 'ghost',
      className: 'bot-quick-create',
      dataset: { platform: item.platform },
      title: item.plugin ? `由插件 ${item.plugin} 提供` : '内置平台',
    })).join('');

    // 说清「为什么这个平台会出现在这里」：内置 vs 插件
    const describes = missing.map(item => item.plugin
      ? `<code>${escapeHtml(item.platform)}</code>（插件 <b>${escapeHtml(item.plugin)}</b>）`
      : `<code>${escapeHtml(item.platform)}</code>`).join('、');

    hint.innerHTML = uiNote({
      tone: 'info',
      iconName: 'info',
      className: 'bots-hint-note',
      html: `<div>这些平台已就绪但还没有 bot 实例：${describes}。</div>
        <div class="hint-sub">新建一个该平台的 bot 即可使用（插件的凭据要求以插件文档为准）；
        不需要的话可以忽略或点「不再提示」。</div>
        <div class="hint-actions">${chips}
          <button class="btn btn-sm" type="button" id="bots-hint-dismiss">不再提示</button>
        </div>`,
    });
    hint.querySelectorAll('.bot-quick-create').forEach(btn => {
      btn.addEventListener('click', () => openBotModal('', btn.dataset.platform));
    });
    hint.querySelector('#bots-hint-dismiss')?.addEventListener('click', () => {
      dismissHintPlatforms(missing.map(item => item.platform));
      hint.style.display = 'none';
    });
  } catch {
    hint.style.display = 'none';
  }
}

// ── 批量导入：粘贴 bots.yaml 片段 / YAML 数组 ───────────────────
// 示例覆盖**全部内置平台**：用户最常问的就是「我这个平台该填哪几行」。
// 凭据用占位值，导入前替换成真实值即可（不是 ${VAR} 引用，页面上不要求懂环境变量）。
const BOTS_IMPORT_SAMPLE = `bots:
  # Telegram：只要 Bot Token（@BotFather → /newbot）
  - id: telegram
    platform: telegram
    token: 123456789:AAxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx

  # Discord：只要 Bot Token（Developer Portal → Bot → Reset Token）
  - id: discord
    platform: discord
    token: MTAxXXXXXXXXXXXXXXXXXXXXXX.XXXXXX.XXXXXXXXXXXXXXXXXXXXXXXXXXX

  # 飞书：App ID + App Secret
  - id: feishu
    platform: feishu
    app_id: cli_xxxxxxxxxxxxxxxx
    token: XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX
    enabled: true

  # QQ：App ID + App Secret（旧静态 Bot Token 已不可用）
  - id: qq
    platform: qq
    app_id: "102345678"
    token: XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX
    enabled: true

  # 微信个人号：没有可填的凭据，启用后按日志二维码扫码登录
  - id: wechat
    platform: wechat
    enabled: false`;

function openImportModal() {
  const modal = document.getElementById('bots-import-modal');
  if (!modal) return;
  document.getElementById('bots-import-text').value = '';
  document.getElementById('bots-import-error').textContent = '';
  document.getElementById('bots-import-progress').textContent = '';
  modal.style.display = 'flex';
  document.body.style.overflow = 'hidden';
  document.getElementById('bots-import-text')?.focus();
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
    errorEl.textContent = '没有解析到任何 bot 定义（每条至少需要 id 与 platform）';
    return;
  }
  const overwrite = !!document.getElementById('bots-import-overwrite')?.checked;

  const key = 'bots:import';
  if (!beginAction(key, button, '导入中…')) return;

  // 先拿现有 id 集合，用于「跳过 / 覆盖」判定（避免每个条目都靠 409 试错）
  let existing = new Set();
  try {
    existing = new Set((await fetchAllBotIds(true)).map(id => id.toLowerCase()));
  } catch { /* 拉不到就退回「按 409 记失败」 */ }

  let created = 0;
  let updated = 0;
  let skipped = 0;
  const failures = [];
  for (const [i, bot] of parsed.entries()) {
    progressEl.textContent = `进度 ${i + 1}/${parsed.length}`;
    if (!bot.id || !bot.platform) {
      failures.push(`第 ${i + 1} 条缺少 id 或 platform`);
      continue;
    }
    if (!/^[a-z0-9_-]{1,32}$/.test(String(bot.id))) {
      failures.push(`${bot.id}: Bot ID 只能包含小写字母、数字、- 和 _（1–32 位）`);
      continue;
    }
    const spec = botCredentialSpec(bot.platform);
    const appId = bot.app_id || bot.appId || '';
    // 兼容写法：app_secret / appSecret / secret 都视为该平台的「主凭据」
    const secret = bot.token || bot.app_secret || bot.appSecret || bot.secret || '';
    if (!spec.noCredentials) {
      if (spec.appId && !appId) {
        failures.push(`${bot.id}: ${bot.platform} 需要 app_id`);
        continue;
      }
      if (!secret && !existing.has(String(bot.id).toLowerCase())) {
        failures.push(`${bot.id}: ${bot.platform} 需要 ${spec.tokenLabel || 'token'}（首次导入不能为空）`);
        continue;
      }
    }

    const payload = {
      platform: bot.platform,
      enabled: bot.enabled !== false,
    };
    if (secret) payload.token = secret;
    if (spec.appId && appId) payload.app_id = String(appId);

    const exists = existing.has(String(bot.id).toLowerCase());
    if (exists && !overwrite) {
      skipped += 1;
      continue;
    }
    try {
      if (exists) {
        await api('/api/v1/bots/' + encodeURIComponent(bot.id), {
          method: 'PATCH',
          body: payload,
        });
        updated += 1;
      } else {
        await api('/api/v1/bots', {
          method: 'POST',
          body: { id: bot.id, ...payload },
        });
        created += 1;
      }
    } catch (e) {
      failures.push(`${bot.id}: ${e.message}`);
    }
  }
  endAction(key, button);
  invalidateBotIdCache();

  const parts = [`新建 ${created}`];
  if (updated) parts.push(`覆盖 ${updated}`);
  if (skipped) parts.push(`跳过（已存在）${skipped}`);
  progressEl.textContent = `完成：${parts.join(' · ')} / 共 ${parsed.length} 条`;
  if (failures.length) {
    errorEl.textContent = failures.join('\n');
  } else {
    showToast(
      skipped
        ? `已导入 ${created + updated} 个 bot（跳过 ${skipped} 个已存在）`
        : `已导入 ${created + updated} 个 bot`,
      'success',
    );
    if (!skipped) closeImportModal();
  }
  await loadBots();
}

// ── 扫码登录（微信）：二维码画在页面上，用户不用看日志 ─────────
let botLoginTimer = null;
let botLoginPolling = false;

const LOGIN_STATUS_VIEW = {
  idle: { cls: 'badge-gray', text: '等待二维码' },
  waiting: { cls: 'badge-yellow', text: '等待扫码' },
  scanned: { cls: 'badge-blue', text: '已扫码，请在手机上确认' },
  expired: { cls: 'badge-yellow', text: '二维码已过期，正在刷新' },
  confirmed: { cls: 'badge-green', text: '登录成功' },
  failed: { cls: 'badge-red', text: '登录失败' },
};

function stopLoginPolling() {
  if (botLoginTimer) clearInterval(botLoginTimer);
  botLoginTimer = null;
  botLoginPolling = false;
}

async function refreshLoginModal(manual = false) {
  const id = document.getElementById('bot-login-modal')?.dataset.botId;
  if (!id) return;
  const qrBox = document.getElementById('bot-login-qr');
  const statusEl = document.getElementById('bot-login-status');
  const hintEl = document.getElementById('bot-login-hint');
  const errorEl = document.getElementById('bot-login-error');
  if (errorEl) errorEl.textContent = '';

  try {
    if (manual) {
      // 「重新获取二维码」= 让适配器重建一次登录流程
      await api(`/api/v1/bots/${encodeURIComponent(id)}/repair`, { method: 'POST' });
    }
    const data = await api(`/api/v1/bots/${encodeURIComponent(id)}/login`);
    const view = LOGIN_STATUS_VIEW[data.status] || LOGIN_STATUS_VIEW.waiting;
    if (statusEl) {
      statusEl.className = `badge ${view.cls}`;
      statusEl.textContent = view.text;
    }
    if (hintEl) hintEl.textContent = data.hint || '';
    if (qrBox) {
      if (data.qr_svg) {
        // 服务端渲染的 SVG（已转义，内容只来自本服务）
        qrBox.innerHTML = data.qr_svg;
      } else if (data.content) {
        qrBox.innerHTML = `<div class="login-qr-fallback">${escapeHtml(data.content)}</div>`;
      } else {
        qrBox.innerHTML = `<div class="login-qr-placeholder">${icon('qr', { size: 44 })}<div>暂无二维码，点下方「重新获取二维码」</div></div>`;
      }
    }

    if (data.status === 'confirmed') {
      stopLoginPolling();
      showToast('微信登录成功，正在连接…', 'success');
      await loadBots();
    } else if (data.status === 'failed') {
      stopLoginPolling();
    }
  } catch (e) {
    if (errorEl) errorEl.textContent = '获取登录状态失败: ' + (e.message || e);
    stopLoginPolling();
  }
}

async function openLoginModal(botId) {
  const modal = document.getElementById('bot-login-modal');
  if (!modal) return;
  modal.dataset.botId = botId;
  const title = document.getElementById('bot-login-title');
  if (title) title.textContent = `扫码登录：${botId}`;
  modal.style.display = 'flex';
  document.body.style.overflow = 'hidden';
  stopLoginPolling();
  await refreshLoginModal();
  // 2s 轮询一次，直到确认/失败/关闭
  botLoginPolling = true;
  botLoginTimer = setInterval(() => {
    if (!botLoginPolling) return;
    void refreshLoginModal();
  }, 2000);
}

function closeLoginModal() {
  const modal = document.getElementById('bot-login-modal');
  if (!modal) return;
  stopLoginPolling();
  modal.style.display = 'none';
  delete modal.dataset.botId;
  document.body.style.overflow = '';
}

// ── 清理：先 dry-run 预览，再按同一选项执行 ─────────────────────
function openCleanupModal() {
  const modal = document.getElementById('bots-cleanup-modal');
  if (!modal) return;
  document.getElementById('bots-cleanup-error').textContent = '';
  modal.style.display = 'flex';
  document.body.style.overflow = 'hidden';
  void previewCleanup();
}

function closeCleanupModal() {
  const modal = document.getElementById('bots-cleanup-modal');
  if (!modal) return;
  modal.style.display = 'none';
  document.body.style.overflow = '';
}

function cleanupOptions(dryRun) {
  return {
    dry_run: dryRun,
    disabled: !!document.getElementById('bots-cleanup-disabled')?.checked,
    missing_credentials: !!document.getElementById('bots-cleanup-missing')?.checked,
  };
}

const CLEANUP_REASON_LABELS = {
  disabled: '已停用',
  missing_credentials: '缺凭据',
};

async function previewCleanup() {
  const preview = document.getElementById('bots-cleanup-preview');
  const errorEl = document.getElementById('bots-cleanup-error');
  const runBtn = document.getElementById('bots-cleanup-run');
  if (!preview) return;
  preview.innerHTML = '<div class="cleanup-loading">正在检查…</div>';
  errorEl.textContent = '';
  try {
    const report = await api('/api/v1/bots/cleanup', {
      method: 'POST',
      body: cleanupOptions(true),
    });
    const candidates = report.candidates || [];
    if (candidates.length === 0) {
      preview.innerHTML = uiNote({
        tone: 'success',
        iconName: 'checkCircle',
        html: '没有可清理的实例：所有 bot 都已启用且凭据齐全。',
      });
      if (runBtn) runBtn.disabled = true;
      return;
    }
    const rows = candidates.map(c => `<tr>
        <td><span class="cell-title">${escapeHtml(c.id)}</span></td>
        <td>${platformHtml(c.platform)}</td>
        <td><span class="badge badge-yellow">${escapeHtml(CLEANUP_REASON_LABELS[c.reason] || c.reason)}</span></td>
      </tr>`).join('');
    preview.innerHTML = `${uiNote({
      tone: 'warning',
      iconName: 'alert',
      html: `将删除 <b>${candidates.length}</b> 个实例（定义从 bots.yaml 移除，会话/消息按 TTL 保留）。`,
    })}
      <div class="table-wrapper cleanup-table"><table>
        <thead><tr><th>Bot ID</th><th>平台</th><th>原因</th></tr></thead>
        <tbody>${rows}</tbody>
      </table></div>`;
    if (runBtn) runBtn.disabled = false;
  } catch (e) {
    preview.innerHTML = '';
    errorEl.textContent = '检查失败: ' + (e.message || e);
    if (runBtn) runBtn.disabled = true;
  }
}

async function runCleanup(button) {
  const errorEl = document.getElementById('bots-cleanup-error');
  const preview = document.getElementById('bots-cleanup-preview');
  errorEl.textContent = '';
  const key = 'bots:cleanup';
  if (!beginAction(key, button, '清理中…')) return;
  try {
    const report = await api('/api/v1/bots/cleanup', {
      method: 'POST',
      body: cleanupOptions(false),
    });
    invalidateBotIdCache();
    showToast(`已清理 ${report.removed} 个实例`, 'success');
    if (preview) preview.innerHTML = '';
    closeCleanupModal();
    await loadBots();
  } catch (e) {
    errorEl.textContent = '清理失败: ' + (e.message || e);
  } finally {
    endAction(key, button);
  }
}

// 绑定导入按钮
document.addEventListener('DOMContentLoaded', () => {
  document.getElementById('bots-import-btn')?.addEventListener('click', openImportModal);
  document.getElementById('bots-import-cancel')?.addEventListener('click', closeImportModal);
  document.getElementById('bots-import-close')?.addEventListener('click', closeImportModal);
  document.getElementById('bots-import-modal')?.addEventListener('click', e => {
    if (e.target.id === 'bots-import-modal') closeImportModal();
  });
  document.getElementById('bots-import-sample')?.addEventListener('click', () => {
    const text = document.getElementById('bots-import-text');
    if (!text) return;
    if (text.value.trim() && !window.confirm('替换当前内容为示例？')) return;
    text.value = BOTS_IMPORT_SAMPLE;
    text.focus();
  });
  document.getElementById('bots-import-clear')?.addEventListener('click', () => {
    const text = document.getElementById('bots-import-text');
    if (text) {
      text.value = '';
      text.focus();
    }
  });
  const runBtn = document.getElementById('bots-import-run');
  if (runBtn) runBtn.addEventListener('click', () => runImport(runBtn));

  // ── 扫码登录 ──────────────────────────────────────────────
  document.getElementById('bot-login-close')?.addEventListener('click', closeLoginModal);
  document.getElementById('bot-login-done')?.addEventListener('click', closeLoginModal);
  document.getElementById('bot-login-modal')?.addEventListener('click', e => {
    if (e.target.id === 'bot-login-modal') closeLoginModal();
  });
  document.getElementById('bot-login-refresh')?.addEventListener('click', () => {
    void refreshLoginModal(true);
    botLoginTimer = setInterval(() => { void refreshLoginModal(); }, 2000);
  });

  // ── 清理 ──────────────────────────────────────────────────
  document.getElementById('bots-cleanup-btn')?.addEventListener('click', openCleanupModal);
  document.getElementById('bots-cleanup-close')?.addEventListener('click', closeCleanupModal);
  document.getElementById('bots-cleanup-cancel')?.addEventListener('click', closeCleanupModal);
  document.getElementById('bots-cleanup-modal')?.addEventListener('click', e => {
    if (e.target.id === 'bots-cleanup-modal') closeCleanupModal();
  });
  for (const id of ['bots-cleanup-disabled', 'bots-cleanup-missing']) {
    document.getElementById(id)?.addEventListener('change', () => { void previewCleanup(); });
  }
  document.getElementById('bots-cleanup-run')?.addEventListener('click', event => {
    void runCleanup(event.currentTarget);
  });
});
