// ─── 国际化（i18n）运行时 ──────────────────────────
// 设计：**msgid 模式**（与 gettext 一致）——源码里的中文原文就是键，
// 其他语言只提供「中文 → 译文」映射。这样源码始终可读，新增语言不需要
// 回头给每个字符串重新起英文 key，也就不会出现「key 与文案语义脱节」。
//
// 目录数据由 `build.rs` 在编译期把 `templates/i18n/*.json` 内联成
// `window.EASYBOT_I18N`（见 admin_layout.html 的 `__I18N_DATA__`），
// 因此**不产生额外网络请求**，也不依赖后端接口。
//
// 新增语言 = 往 `templates/i18n/` 放一个 `<BCP-47>.json`（含 `__meta`），
// 重新编译即可在右上角语言下拉里出现，无需改任何代码。

/** 内联目录（缺失时退化为「只有中文」，页面仍可用） */
const I18N_DATA = (typeof window !== 'undefined' && window.EASYBOT_I18N) || {
  defaultLocale: 'zh-CN',
  locales: ['zh-CN'],
  messages: { 'zh-CN': { __meta: { name: '简体中文', htmlLang: 'zh-CN' } } },
};

// 语言选择的持久化位置（localStorage）；跨标签页一致，刷新后保持
const I18N_STORAGE_KEY = 'easybot_locale';

/** 当前语言（BCP-47，如 `zh-CN` / `en-US`） */
let currentLocale = 'zh-CN';

/** 已注册语言列表 */
function i18nLocales() {
  return I18N_DATA.locales.slice();
}

/** 语言显示名（取自各目录的 `__meta.name`） */
function i18nLocaleName(locale) {
  const meta = I18N_DATA.messages[locale]?.__meta;
  return meta?.name || locale;
}

/** 是否支持某语言 */
function i18nHasLocale(locale) {
  return I18N_DATA.locales.includes(locale);
}

/**
 * 把 `zh-CN` / `zh` / `en-US,en;q=0.9` 之类归一化成目录里存在的语言。
 * 先精确匹配，再按主语言前缀匹配（`zh-TW` → `zh-CN`），都没有返回 null。
 */
function i18nNormalize(tag) {
  if (!tag) return null;
  const raw = String(tag).trim();
  if (!raw) return null;
  // Accept-Language 形式：取第一个（q 值最大的通常排最前）
  const first = raw.split(',')[0].trim().split(';')[0].trim();
  if (i18nHasLocale(first)) return first;
  const lower = first.toLowerCase();
  if (i18nHasLocale(lower)) return lower;
  const primary = lower.split('-')[0];
  for (const locale of I18N_DATA.locales) {
    if (locale.toLowerCase() === primary || locale.toLowerCase().split('-')[0] === primary) {
      return locale;
    }
  }
  return null;
}

/**
 * 决定初始语言，优先级：
 * 1. URL `?lang=`（可分享「英文界面」链接，并记住选择）
 * 2. localStorage（用户上次显式选择）
 * 3. 浏览器 `navigator.languages` / `navigator.language`
 * 4. 目录声明的默认语言
 */
function i18nDetectLocale() {
  let fromUrl = null;
  try {
    fromUrl = new URLSearchParams(location.search).get('lang');
  } catch (_) {
    fromUrl = null;
  }
  if (fromUrl) {
    const locale = i18nNormalize(fromUrl);
    if (locale) {
      try { localStorage.setItem(I18N_STORAGE_KEY, locale); } catch (_) { /* 隐私模式忽略 */ }
      return locale;
    }
  }
  try {
    const saved = i18nNormalize(localStorage.getItem(I18N_STORAGE_KEY));
    if (saved) return saved;
  } catch (_) { /* 隐私模式忽略 */ }
  const candidates = (navigator.languages && navigator.languages.length)
    ? navigator.languages
    : [navigator.language];
  for (const tag of candidates) {
    const locale = i18nNormalize(tag);
    if (locale) return locale;
  }
  return i18nHasLocale(I18N_DATA.defaultLocale) ? I18N_DATA.defaultLocale : I18N_DATA.locales[0];
}

/**
 * 查一条译文。查找顺序：当前语言 → 默认语言 → 原文（msgid）。
 * 原文兜底保证「漏翻」只会退化成中文，不会显示密钥或空白。
 */
function i18nLookup(locale, key) {
  const table = I18N_DATA.messages[locale];
  if (!table) return undefined;
  const value = table[key];
  return typeof value === 'string' ? value : undefined;
}

/**
 * 占位符替换。
 * - `params` 是数组：`{0}` `{1}` 按位置替换（供标签模板 `tf` 用）
 * - `params` 是对象：`{name}` 按名替换
 * - 缺失的占位符原样保留，便于发现漏传参数
 */
function i18nFormat(message, params) {
  if (params === undefined || params === null) return message;
  if (Array.isArray(params)) {
    return message.replace(/\{(\d+)\}/g, (whole, index) => {
      const value = params[Number(index)];
      return value === undefined || value === null ? whole : String(value);
    });
  }
  if (typeof params === 'object') {
    return message.replace(/\{(\w+)\}/g, (whole, name) => {
      const value = params[name];
      return value === undefined || value === null ? whole : String(value);
    });
  }
  return message;
}

/**
 * 翻译。
 * @param {string} key 中文原文（msgid）
 * @param {any} [params] `{name}` 或位置数组
 * @returns {string}
 */
function t(key, params) {
  if (typeof key !== 'string' || key === '') return String(key ?? '');
  const translated = i18nLookup(currentLocale, key)
    ?? i18nLookup(I18N_DATA.defaultLocale, key)
    ?? key;
  return i18nFormat(translated, params);
}

/**
 * 标签模板形式：`tf`把 `${}` 插值拼成 `{0}` `{1}` 占位符再查表。
 * 用它表达「一句话里夹变量」的文案，翻译者能拿到整句上下文：
 *
 *   tf`共 ${n} 个实例`  →  msgid `共 {0} 个实例`  →  `{0} bots`
 *
 * 为什么不用 `` t(`共 ${n} 个实例`) ``：那样 msgid 在运行期就变成了
 * 「共 3 个实例」，永远查不到译文。
 */
function tf(strings) {
  const values = Array.prototype.slice.call(arguments, 1);
  let key = strings[0];
  for (let i = 0; i < values.length; i += 1) {
    key += '{' + i + '}' + strings[i + 1];
  }
  return t(key, values);
}

/**
 * 翻译一段 HTML：**只翻译文本节点**，标签、属性、空白结构原样保留。
 *
 * 这样目录里永远只有「人话」（如 `内存` → `Memory`），不会出现成片的 HTML；
 * 改样式/改结构也不会让译文失效。切分规则与 `i18n/extract.mjs` 的
 * `htmlTextNodes` 必须一致（测试会比对两边的键集合）。
 */
function translateHtmlText(html) {
  const cjk = /[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/;
  const translateValue = (value) => {
    const core = value.trim();
    if (!core || !cjk.test(core)) return value;
    // 用函数替换：译文里的 $ 不会被当成替换模式
    return value.replace(core, () => t(core));
  };
  // 1) 文本节点：`>`（或字符串开头）之后、`<`（或字符串结尾）之前
  let out = html.replace(/(>|^)([^<]*)(?=<|$)/g, (whole, prefix, text) => {
    // 片段可能是「标签中间被插值截断的半截」（如 `">卸载</button>`）：
    // 跳过最后一个 `>` 之前的标签残留（残留里含中文则不动），与提取器一致
    let body = text;
    if (!prefix) {
      const lastClose = body.lastIndexOf('>');
      if (lastClose >= 0 && !cjk.test(body.slice(0, lastClose))) {
        prefix = body.slice(0, lastClose + 1);
        body = body.slice(lastClose + 1);
      }
    }
    if (!cjk.test(body)) return whole;
    // 含 `="` 的片段是标签残留（如 ` title="复制 `），属性值由第 2 步处理
    if (/=["']/.test(body)) return whole;
    return prefix + translateValue(body);
  });
  // 2) 可见属性值（title / placeholder / aria-label / alt）同样是给用户看的文案
  out = out.replace(/(\s(?:title|placeholder|aria-label|alt)=(["']))((?:(?!\2).)*)/g,
    (whole, head, quote, value) => head + translateValue(value));
  return out;
}

/** 标签模板形式：`th` 用于含 HTML 的模板，按文本节点翻译 */
function th(strings) {
  const values = Array.prototype.slice.call(arguments, 1);
  let out = '';
  for (let i = 0; i < strings.length; i += 1) {
    out += translateHtmlText(strings[i]);
    if (i < values.length) out += String(values[i]);
  }
  return out;
}

/** 普通字符串形式的 HTML 片段（如 `'<div>...' + x + '...'` 拼接） */
function thc(html) {
  return translateHtmlText(String(html));
}

/**
 * 静态标记本地化：布局里用属性声明，不用内联脚本。
 *
 * - `data-i18n`           → textContent
 * - `data-i18n-html`      → innerHTML（文中含 `<code>`/`<strong>` 等标记时用）
 * - `data-i18n-title` / `data-i18n-placeholder` / `data-i18n-aria-label` /
 *   `data-i18n-alt` / `data-i18n-content` → 对应属性
 */
function applyStaticI18n(root) {
  const scope = root || document;
  const each = (selector, fn) => scope.querySelectorAll(selector).forEach(fn);
  each('[data-i18n]', el => { el.textContent = t(el.getAttribute('data-i18n')); });
  each('[data-i18n-html]', el => { el.innerHTML = t(el.getAttribute('data-i18n-html')); });
  for (const [attr, target] of [
    ['data-i18n-title', 'title'],
    ['data-i18n-placeholder', 'placeholder'],
    ['data-i18n-aria-label', 'aria-label'],
    ['data-i18n-alt', 'alt'],
    ['data-i18n-content', 'content'],
  ]) {
    each('[' + attr + ']', el => { el.setAttribute(target, t(el.getAttribute(attr))); });
  }
  // `<html lang>` 与 `<title>`：影响屏幕阅读器、搜索引擎与「页面翻译」提示
  const htmlLang = I18N_DATA.messages[currentLocale]?.__meta?.htmlLang || currentLocale;
  document.documentElement.setAttribute('lang', htmlLang);
  if (document.title) document.title = t(document.title);
}

/**
 * 切换语言。动态渲染出来的文案是「渲染时翻译」的，为了让屏幕上已经存在的
 * 内容一致地换语言，切换后整页重新加载（静态标记 + 所有视图都会重建）。
 * 不做局部重渲染是为了避免「某个视图忘了重渲染」造成的中英混排。
 */
function setLocale(locale) {
  if (!i18nHasLocale(locale) || locale === currentLocale) return;
  try { localStorage.setItem(I18N_STORAGE_KEY, locale); } catch (_) { /* ignore */ }
  location.reload();
}

/** 极简 HTML 转义（本文件要先于 00-utils.js 可用，不能依赖 escapeHtml） */
function i18nEscape(text) {
  return String(text).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

/** 语言下拉的 HTML（header 里用；选项来自目录，新增语言自动出现） */
function localeOptionsHtml() {
  return i18nLocales().map(locale => (
    '<option value="' + i18nEscape(locale) + '"' + (locale === currentLocale ? ' selected' : '') + '>'
    + i18nEscape(i18nLocaleName(locale)) + '</option>'
  )).join('');
}

/** 把语言下拉挂到 header（元素由布局提供：`#locale-select`） */
function initLocaleSwitcher() {
  const select = document.getElementById('locale-select');
  if (!select) return;
  select.innerHTML = localeOptionsHtml();
  select.setAttribute('aria-label', t('界面语言'));
  select.addEventListener('change', (e) => setLocale(e.target.value));
}

currentLocale = i18nDetectLocale();
