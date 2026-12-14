// ─── Target（路由目标）唯一真值 ───────────────────────────────
// 为什么单独成文件：`bot:chat` 这一串在**六处**被拼出来（消息回复、消息页候选、
// 会话页、授权弹窗、调试面板、批量发送…），每处自己写一遍 `bot_id || platform`
// 就会出现「同一个会话在不同页面显示成不同 target」。v0.0.50 的调试面板就是典型：
// 它用 `bot_id || botId || platform` 解析会话，而 `/api/v1/sessions` 的路由身份在
// `source.bot_id` 与 `key` 首段里 —— 于是生成出 `discord:<chatId>` 这种**平台名当
// bot id** 的旧格式 target，模拟请求必然被判「target 首段必须是 bot id」。
//
// 规则（与后端 `Session::routing_id()` / `AdapterManager::resolve_target_bot_id()`
// 保持一致，改这里必须同时看后端）：
//
//   1. `bot_id`（消息、授权、BotItem 等已经带了路由身份的对象）
//   2. `botId`（WebSocket 事件用的是驼峰）
//   3. `source.bot_id`（`/api/v1/sessions` 的会话）
//   4. 会话 key 的首段（`key = botId:chatId[:threadId]`，旧数据没有 source.bot_id）
//   5. `platform`（RFC-0002 之前的旧数据：那时 bot id 就等于平台名）
//
// **禁止**在其它文件里再写一遍这个回退链；新增页面请直接用下面的函数。
// 守卫测试：`templates/tests/targets.test.js`。

/** Target 分隔符：`bot:chat`。后端 `parse_target()` 只按**第一个**冒号切分。 */
var TARGET_SEPARATOR = ':';

/**
 * 取任意「带路由身份的对象」的 bot 实例 id。
 *
 * 接受：消息、会话、授权（grant）、WS 事件 payload、BotItem。
 * 返回值保证是字符串（拿不到就返回 `''`，调用方据此跳过该条目）。
 */
function routingBotId(entity) {
  if (!entity) return '';
  const candidates = [
    entity.bot_id,
    entity.botId,
    entity.source && entity.source.bot_id,
  ];
  for (const candidate of candidates) {
    if (candidate) return String(candidate);
  }
  const fromKey = String(entity.key || '').split(TARGET_SEPARATOR)[0];
  if (fromKey) return fromKey;
  return entity.platform ? String(entity.platform) : '';
}

/**
 * 拼出可直接用于 `/messages/send` 的 `target`（= `bot_id:chat_id`）。
 *
 * `chat_id` 原样保留（飞书/QQ 的 id 里可能有 `-`、`@`、`_`，不做事先校验）；
 * 缺任一半时返回 `''`。
 */
function targetIdOf(entity) {
  if (!entity) return '';
  const botId = routingBotId(entity);
  const chatId = entity.chat_id ?? entity.chatId;
  if (!botId || chatId === undefined || chatId === null || chatId === '') return '';
  return `${botId}${TARGET_SEPARATOR}${chatId}`;
}

/** 兼容旧名字（消息 / 会话 / 授权三处曾各有一个同名函数）。 */
function messageBotId(m) { return routingBotId(m); }
function sessionBotIdOf(s) { return routingBotId(s); }

/**
 * Target 标签：`bot:chat · 会话名 · 平台`（平台与 bot 同名时不重复显示）。
 *
 * 统一标签是「多地不一致」最容易被用户看见的一面：调试面板、授权弹窗、
 * 消息候选如果各写一种拼法，用户会以为它们是不同的东西。
 */
function targetLabel(entry) {
  const target = entry.target || targetIdOf(entry);
  const platform = String(entry.platform || '');
  const name = String(entry.name || '');
  const parts = [target];
  if (name) parts.push(name);
  if (platform && platform !== entry.botId && platform !== entry.bot_id) parts.push(platform);
  return parts.join(' · ');
}

/**
 * 把「会话列表」与「某个 subject 的 Target 授权」合成一个 Target 目录。
 *
 * 为什么要并授权：用户配好授权但当前没有活跃会话时（机器人还没收到过消息），
 * 调试面板 / 发送页仍应能选到那个 Target —— 否则没法验证「这条授权到底生效没有」。
 *
 * 返回按 target 去重排序的数组，每项：
 * `{ target, botId, chatId, platform, name, label, searchText, actions, granted }`
 */
function targetCatalog(sessions, grants = []) {
  const map = new Map();

  const upsert = (entry) => {
    if (!entry.target) return;
    const existing = map.get(entry.target);
    if (!existing) {
      map.set(entry.target, entry);
      return;
    }
    // 会话带名字/平台，授权带 actions：两边合并，别互相覆盖
    existing.name = existing.name || entry.name;
    existing.platform = existing.platform || entry.platform;
    existing.actions = [...new Set([...existing.actions, ...entry.actions])];
    existing.granted = existing.granted || entry.granted;
  };

  const buildEntry = (botId, chatId, { platform = '', name = '', actions = [], granted = false } = {}) => ({
    target: `${botId}${TARGET_SEPARATOR}${chatId}`,
    botId,
    chatId: String(chatId),
    platform: String(platform || ''),
    name: String(name || ''),
    actions: [...new Set(actions)],
    granted: Boolean(granted) || actions.length > 0,
  });

  // label / searchText 必须**合并完再算**：授权条目通常先入目录，那时还没有会话名，
  // 提前算会把名字丢掉（用户看到的是 `bot:chat · discord`，找不到是哪个群）。
  const finalize = (entry) => {
    entry.label = targetLabel(entry);
    entry.searchText = `${entry.target} ${entry.botId} ${entry.chatId} ${entry.platform} ${entry.name} ${entry.actions.join(' ')}`.toLowerCase();
    return entry;
  };

  for (const grant of grants || []) {
    const botId = routingBotId(grant);
    if (!botId || !grant || !grant.chat_id) continue;
    upsert(buildEntry(botId, grant.chat_id, {
      platform: grant.platform,
      actions: Array.isArray(grant.actions) ? grant.actions : [],
      granted: true,
    }));
  }

  for (const session of sessions || []) {
    const target = targetIdOf(session);
    if (!target) continue;
    const botId = routingBotId(session);
    const name = session.custom_name || session.source?.chat_name || '';
    const actions = (grants || [])
      .filter(grant => (routingBotId(grant) === '*' || routingBotId(grant) === botId)
        && (grant.chat_id === '*' || grant.chat_id === session.chat_id))
      .flatMap(grant => (Array.isArray(grant.actions) ? grant.actions : []));
    upsert(buildEntry(botId, session.chat_id, {
      platform: session.platform || session.source?.platform,
      name,
      actions,
      granted: actions.length > 0,
    }));
  }

  return [...map.values()]
    .map(finalize)
    .sort((left, right) => left.target.localeCompare(right.target));
}

/**
 * 渲染 `<option>` 列表（原生 select 用）。
 *
 * @param {Array} catalog  `targetCatalog()` 的结果
 * @param {{includeEmpty?: boolean, emptyLabel?: string, selected?: string}} options
 */
function targetOptionsHtml(catalog, options = {}) {
  const { includeEmpty = false, emptyLabel = t('（可选）不校验 Target'), selected = '' } = options;
  const head = includeEmpty
    ? `<option value=""${selected ? '' : ' selected'}>${escapeHtml(emptyLabel)}</option>`
    : '';
  const body = (catalog || []).map(entry => {
    const isSelected = entry.target === selected ? ' selected' : '';
    return `<option value="${escapeHtml(entry.target)}"${isSelected}>${escapeHtml(entry.label)}</option>`;
  }).join('');
  return head + body;
}
