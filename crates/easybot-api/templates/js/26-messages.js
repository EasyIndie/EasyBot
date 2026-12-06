// ─── Messages Tab ──────────────────────────────
let msgCursor = null;
let msgPlatform = '';
// 已加载的消息 ID 集合，防止事件重复追加
const loadedMsgIds = new Set();

// 增量追加（入站消息）：直接从 WebSocket 事件数据渲染，避免与 MessagePersister 缓冲写入竞争
function prependNewMessagesFromEvent(msg) {
  const data = msg.data;
  if (!data || !data.id) return;
  // StoredMessage 的 id 格式为 "inbound:<platform>:<msg.id>"，需匹配 loadedMsgIds 中的格式
  const storedId = 'inbound:' + data.platform + ':' + data.id;
  if (loadedMsgIds.has(storedId)) return;
  loadedMsgIds.add(storedId);
  const tbody = document.getElementById('msg-list');
  const tr = renderMessageRow({
    timestamp: data.timestamp,
    // 事件里的身份字段可能是 snake_case（落库结构）或 camelCase（适配器 payload）
    bot_id: data.bot_id || data.botId,
    platform: data.platform,
    chat_id: data.chat_id,
    text: data.text,
    role: 'User',
    raw_data: data,
  });
  tbody.insertBefore(tr, tbody.firstChild);
}

// 增量追加（出站消息）：通过 API 获取（出站消息已同步持久化，无竞争条件）
async function prependNewMessages() {
  try {
    const params = new URLSearchParams({ limit: '5' });
    if (msgPlatform) params.set('platform', msgPlatform);
    const botFilter = document.getElementById('msg-bot-filter')?.value?.trim();
    if (botFilter) params.set('bot', botFilter);
    const data = await api('/api/v1/messages?' + params.toString());
    if (!data.messages?.length) return;
    const tbody = document.getElementById('msg-list');
    // 从后往前遍历（API 返回最前的是最新的），跳过已存在的 ID
    for (let i = data.messages.length - 1; i >= 0; i--) {
      const m = data.messages[i];
      if (loadedMsgIds.has(m.id)) continue;
      loadedMsgIds.add(m.id);
      const tr = renderMessageRow(m);
      tbody.insertBefore(tr, tbody.firstChild);
    }
    // 更新 cursor 为最新的消息时间戳
    if (data.messages.length) msgCursor = data.messages[data.messages.length - 1].timestamp;
  } catch (_) { /* 静默 */ }
}

document.getElementById('msg-send-btn').addEventListener('click', async () => {
  const btn = document.getElementById('msg-send-btn');
  const target = document.getElementById('msg-target').value.trim();
  const text = document.getElementById('msg-text').value.trim();
  const parseMode = document.getElementById('msg-parse-mode').value;
  const result = document.getElementById('msg-send-result');
  if (!target || !text) { result.innerHTML = '<span class="error-msg">请输入 Target 和 Text</span>'; return; }
  if (!beginAction('message-send', btn, '发送中...')) return;
  result.innerHTML = '<span style="color:var(--text-muted)">' + icon('clock') + ' 正在发送...</span>';
  try {
    const data = await api('/api/v1/messages/send', { method: 'POST', body: { target, text, parseMode: parseMode || null } });
    result.innerHTML = '<span class="success-msg">' + icon('checkCircle') + ' 已发送 (id: ' + escapeHtml(String(data.messageId || '')) + ', status: ' + escapeHtml(String(data.status || '')) + ')</span>';
    showToast('消息已发送', 'success');
    document.getElementById('msg-text').value = '';
    prependNewMessages();
  } catch (e) {
    result.innerHTML = '<span class="error-msg">' + icon('xCircle') + ' 发送失败: ' + escapeHtml(e.message) + '</span>';
    showToast('发送失败: ' + e.message, 'error');
  } finally {
    endAction('message-send', btn);
  }
});
// Ctrl+Enter to send
document.getElementById('msg-text').addEventListener('keydown', e => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) document.getElementById('msg-send-btn').click(); });

document.getElementById('msg-bot-filter')?.addEventListener('change', () => {
  msgCursor = null;
  loadedMsgIds.clear();
  loadMessages();
});

/**
 * 填充 Messages 页的两个筛选下拉。
 *
 * 平台用共用组件（内置在前、插件在后）；bot 实例直接列 `bots.yaml` 里的 id ——
 * 「按 bot 过滤」原来是一个需要手打的文本框，多实例下没人记得住 id。
 */
async function refreshMessageFilters() {
  try {
    const [types, botsData] = await Promise.all([
      fetchPlatformTypes(),
      api('/api/v1/bots?limit=500&offset=0').catch(() => ({ bots: [] })),
    ]);
    fillPlatformSelect(document.getElementById('msg-platform-filter'), {
      types,
      allLabel: '所有平台',
    });
    const botSelect = document.getElementById('msg-bot-filter');
    if (botSelect) {
      const previous = botSelect.value;
      botSelect.innerHTML = '<option value="">所有 bot 实例</option>';
      const bots = (botsData.bots || []).slice().sort((a, b) => String(a.id).localeCompare(String(b.id)));
      for (const bot of bots) {
        const option = document.createElement('option');
        option.value = bot.id;
        option.textContent = `${bot.id} · ${botPlatformLabel(bot.platform)}`;
        botSelect.appendChild(option);
      }
      if (previous && bots.some(bot => bot.id === previous)) botSelect.value = previous;
    }
  } catch (_) { /* 筛选只是辅助 */ }
}
document.getElementById('msg-platform-filter').addEventListener('change', () => {
  msgPlatform = document.getElementById('msg-platform-filter').value;
  msgCursor = null;
  loadedMsgIds.clear();
  loadMessages();
});
document.getElementById('msg-refresh').addEventListener('click', () => { msgCursor = null; loadedMsgIds.clear(); loadMessages(); });
document.getElementById('msg-load-more').addEventListener('click', () => { loadMessages(true); });

// 填充 Target 候选（datalist）：直接给会话 key（`botId:chatId`），
// 手写 target 的首段最容易写成平台名 —— 多实例下会被服务端拒绝。
async function refreshTargetOptions() {
  const list = document.getElementById('msg-target-options');
  if (!list) return;
  try {
    const data = await api('/api/v1/sessions');
    const sessions = Array.isArray(data.sessions) ? data.sessions : [];
    list.innerHTML = [...new Map(sessions
      .filter(session => session.key && session.chat_id)
      .map(session => [session.key, session]))
      .values()]
      .map(session => {
        const name = session.custom_name || session.source?.chat_name || '';
        const label = name ? `${session.key} · ${name}` : session.key;
        return `<option value="${escapeHtml(String(session.key))}">${escapeHtml(String(label))}</option>`;
      })
      .join('');
  } catch (_) { /* 候选只是辅助，失败不影响手工输入 */ }
}

async function loadMessages(append = false) {
  const loading = document.getElementById('messages-loading');
  const content = document.getElementById('messages-content');

  // 非追加模式：重置分页游标和去重集合（避免 prependNewMessages 等事件处理器
  // 设置的游标导致初始加载查询旧数据甚至空列表）
  if (!append) {
    msgCursor = null;
    loadedMsgIds.clear();
  }

  // 使用 AbortController 管理请求生命周期，切换标签页时取消未完成请求
  const signal = getTabController('messages');

  try {
    if (!append) { loading.style.display = 'block'; content.style.display = 'none'; }
    const params = new URLSearchParams({ limit: '20' });
    if (msgPlatform) params.set('platform', msgPlatform);
    const botFilter = document.getElementById('msg-bot-filter')?.value?.trim();
    if (botFilter) params.set('bot', botFilter);
    if (msgCursor) params.set('before', msgCursor);
    const data = await api('/api/v1/messages?' + params.toString(), { signal });
    refreshTargetOptions();
    refreshMessageFilters();
    const tbody = document.getElementById('msg-list');
    if (!append) tbody.innerHTML = '';
    for (const m of data.messages) {
      if (m.id) loadedMsgIds.add(m.id);
      tbody.appendChild(renderMessageRow(m));
    }
    document.getElementById('msg-load-more').style.display = data.has_more ? 'inline-block' : 'none';
    if (data.messages.length) msgCursor = data.messages[data.messages.length - 1].timestamp;
    if (!append) { loading.style.display = 'none'; content.style.display = 'block'; }
  } catch (e) {
    // 忽略 AbortError（标签页切换导致的取消），避免显示错误信息
    if (e.name === 'AbortError') return;
    if (!append) loading.innerHTML = '加载失败: ' + escapeHtml(e.message);
  }
}


