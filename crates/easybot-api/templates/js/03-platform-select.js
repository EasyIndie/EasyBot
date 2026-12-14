// ─── 平台选择器（共用组件）────────────────────────────────────
// 为什么抽出来：Bots / Messages / Sessions 三处都要「按平台筛选」，
// 三处各写一遍就会有三种排序、三种标签、三种「插件平台是否排后面」的行为。
//
// 排序规则（用户要求）：**内置平台在前，插件扩展平台排到后面**，
// 组内按名称排序。`/api/v1/bots/platforms` 的 `plugin` 字段是判据 ——
// 它就是「这个 transport 类型来自插件」，不需要前端自己维护名单。

// 用 `var` 而不是 `let`：这些状态要跨脚本文件（23-bots.js / 26-messages.js…）读写。
// 生产环境所有 JS 拼在同一个 <script> 里（无差别），但 jsdom 测试是逐文件 eval，
// `let` 只在本次 eval 的词法作用域内 —— Cross-file 读取会 ReferenceError。
var platformTypesCache = null;
/** 最近一次拉取失败的原因（成功时置 null）。供页面区分「没有平台」与「拉不到平台」。 */
var platformTypesError = null;

/** 拉取已注册的 transport 类型（缓存一次；失败返回空数组并记录原因）。 */
async function fetchPlatformTypes() {
  if (platformTypesCache) return platformTypesCache;
  try {
    const data = await api('/api/v1/bots/platforms');
    platformTypesError = null;
    platformTypesCache = (data.types || []).map(item => ({
      platform: item.platform,
      displayName: item.display_name,
      instances: item.instances || 0,
      plugin: item.plugin || null,
    }));
  } catch (error) {
    // 不缓存失败结果：网络恢复后下一次调用应该能拿到真实列表
    platformTypesError = error;
    return [];
  }
  return platformTypesCache;
}

/** 平台展示名：内置走中文标签，插件用注册名（去掉 easybot- 前缀更短）。 */
function platformOptionLabel(item) {
  if (!item) return '';
  if (!item.plugin) return botPlatformOptionLabel(item.platform, item.displayName);
  return item.displayName || botPlatformLabel(item.platform);
}

/**
 * 排序：内置平台（`plugin == null`）优先，插件平台在后；组内按 label 排序。
 * 额外传入的、未注册的平台（插件被卸载但实例还在）排最后一组。
 */
function sortPlatformTypes(types, extraPlatforms = []) {
  const known = new Set(types.map(item => item.platform));
  const rows = types.map(item => ({ ...item, label: platformOptionLabel(item) }));
  for (const platform of extraPlatforms) {
    if (known.has(platform)) continue;
    rows.push({ platform, label: botPlatformLabel(platform), plugin: null, unregistered: true });
  }
  const group = item => (item.unregistered ? 2 : item.plugin ? 1 : 0);
  // 组内按平台 id 排序（而不是展示名）：平台 id 是稳定的 ASCII，跨 ICU 实现一致；
  // 用中文展示名排序会让「Telegram / 微信」的先后取决于运行时的 collation 表。
  rows.sort((a, b) => group(a) - group(b) || a.platform.localeCompare(b.platform));
  return rows;
}

/**
 * 填充一个平台 `<select>`。
 *
 * @param {HTMLSelectElement|null} select
 * @param {{types?: Array, extraPlatforms?: string[], allLabel?: string, keepValue?: boolean,
 *          disabledMissing?: boolean, placeholder?: string}} options
 */
function fillPlatformSelect(select, options = {}) {
  if (!select) return;
  const {
    types = platformTypesCache || [],
    extraPlatforms = [],
    allLabel = '',
    keepValue = true,
    disabledMissing = false,
    placeholder = '',
  } = options;
  const previous = keepValue ? select.value : '';
  select.innerHTML = '';

  if (allLabel) {
    const option = document.createElement('option');
    option.value = '';
    option.textContent = allLabel;
    select.appendChild(option);
  }
  if (placeholder && !allLabel) {
    const option = document.createElement('option');
    option.value = '';
    option.textContent = placeholder;
    option.disabled = true;
    select.appendChild(option);
  }

  for (const item of sortPlatformTypes(types, extraPlatforms)) {
    const option = document.createElement('option');
    option.value = item.platform;
    option.textContent = item.unregistered
      ? tf`${item.label}（未注册）`
      : (item.plugin ? tf`${item.label} · 插件` : item.label);
    if (item.unregistered && disabledMissing) option.disabled = true;
    select.appendChild(option);
  }

  // 遍历比对而不是选项选择器（值里可能带引号），
  // CSS.escape 也不是所有环境都有（jsdom/旧浏览器）。
  if (previous && [...select.options].some(option => option.value === previous)) {
    select.value = previous;
  }
}

/**
 * 为多个 `<select>` 一次性填充（同一个数据源，避免每处各拉一次 API）。
 * @param {Array<{select: HTMLSelectElement|null, allLabel?: string, keepValue?: boolean,
 *                disabledMissing?: boolean, placeholder?: string}>} targets
 */
async function fillPlatformSelects(targets, extraPlatforms = []) {
  const types = await fetchPlatformTypes();
  for (const target of targets) {
    fillPlatformSelect(target.select, { types, extraPlatforms, ...target });
  }
  return types;
}
