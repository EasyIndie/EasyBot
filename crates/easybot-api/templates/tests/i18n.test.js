// 国际化（i18n）守门测试
//
// 四条不变量：
//  1. 目录可解析、每个语言都有 `__meta`（语言下拉的显示名来自这里）
//  2. **每条中文文案都有英文译文**（源码里的 msgid ⊆ en-US.json），且目录里
//     没有源码中已不存在的僵尸键（防拼写漂移导致「看着有译文其实永远不生效」）
//  3. 源码里的中文字面量**必须**经过 t() / tf / th / thc —— 漏包裹 = 永远不翻译
//  4. 运行时语义正确（占位符、HTML 文本节点、属性、语言探测与回退）
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { extract } from '../i18n/extract.mjs';

const i18nDir = fileURLToPath(new URL('../i18n/', import.meta.url));
const jsDir = fileURLToPath(new URL('../js/', import.meta.url));
const layoutPath = fileURLToPath(new URL('../admin_layout.html', import.meta.url));
const docsLayoutPath = fileURLToPath(new URL('../docs_layout.html', import.meta.url));

const localeFiles = readdirSync(i18nDir).filter(f => f.endsWith('.json'));
const catalogs = Object.fromEntries(
  localeFiles.map(f => [f.replace(/\.json$/, ''), JSON.parse(readFileSync(i18nDir + f, 'utf8'))]),
);
const enCatalog = catalogs['en-US'];

// 00-i18n.js 自己就是翻译层（兜底目录里必然有中文），不参与「必须被包裹」的检查
const SKIP_FILES = new Set(['00-i18n.js']);

/** 源码里所有需要翻译的 msgid（JS 字面量 + 布局里的 data-i18n*） */
function sourceKeys() {
  const keys = new Map(); // key -> 出处
  for (const file of readdirSync(jsDir).filter(f => f.endsWith('.js')).sort()) {
    if (SKIP_FILES.has(file)) continue;
    const source = readFileSync(jsDir + file, 'utf8');
    for (const lit of extract(source).literals) {
      if (!lit.keys) continue;
      for (const key of lit.keys) if (!keys.has(key)) keys.set(key, `js/${file}`);
    }
  }
  for (const [path, name] of [[layoutPath, 'admin_layout.html'], [docsLayoutPath, 'docs_layout.html']]) {
    const html = readFileSync(path, 'utf8');
    for (const m of html.matchAll(/data-i18n(?:-[a-z-]+)?=(?:"([^"]*)"|'([^']*)')/g)) {
      const value = (m[1] ?? m[2])
        .replace(/&quot;/g, '"').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');
      if (!keys.has(value)) keys.set(value, name);
    }
  }
  return keys;
}

describe('语言目录', () => {
  it('至少包含 zh-CN 与 en-US', () => {
    expect(Object.keys(catalogs).sort()).toEqual(['en-US', 'zh-CN']);
  });

  it('每个语言都有 __meta.name（语言下拉的显示名）', () => {
    for (const [locale, catalog] of Object.entries(catalogs)) {
      expect(catalog.__meta, `${locale} 缺少 __meta`).toBeTruthy();
      expect(typeof catalog.__meta.name, `${locale} 缺少 __meta.name`).toBe('string');
    }
  });

  it('所有译文都是字符串（不允许对象/数组/数字）', () => {
    for (const [locale, catalog] of Object.entries(catalogs)) {
      for (const [key, value] of Object.entries(catalog)) {
        if (key === '__meta') continue;
        expect(typeof value, `${locale}: ${key}`).toBe('string');
        expect(value.length, `${locale}: ${key} 译名为空`).toBeGreaterThan(0);
      }
    }
  });
});

describe('翻译覆盖率', () => {
  it('源码里的每条中文都有英文译文', () => {
    const missing = [];
    for (const [key, from] of sourceKeys()) {
      if (enCatalog[key] === undefined) missing.push(`${from}: ${JSON.stringify(key)}`);
    }
    expect(missing).toEqual([]);
  });

  it('英文目录里没有源码中不存在的键（防拼写漂移 / 僵尸译文）', () => {
    const known = sourceKeys();
    const stale = Object.keys(enCatalog)
      .filter(key => key !== '__meta' && !known.has(key));
    expect(stale).toEqual([]);
  });

  it('译文的占位符与原文一致（否则变量会丢或漏）', () => {
    const slots = text => new Set([...text.matchAll(/\{(\d+)\}/g)].map(m => m[1]));
    const broken = [];
    for (const [key, value] of Object.entries(enCatalog)) {
      if (key === '__meta') continue;
      const a = slots(key);
      const b = slots(value);
      const missing = [...a].filter(i => !b.has(i));
      const extra = [...b].filter(i => !a.has(i));
      if (missing.length || extra.length) broken.push({ key, value, missing, extra });
    }
    expect(broken).toEqual([]);
  });

  it('中文文案都有译文（纯标点/占位类允许与原文相同）', () => {
    // 这些键翻译过来就是原样：标点、缩写、占位符
    const SAME_BY_DESIGN = new Set([')', '/', ':', '–', 'v', 'Key [']);
    const same = Object.entries(enCatalog)
      .filter(([key, value]) => key !== '__meta' && key === value && !SAME_BY_DESIGN.has(key));
    expect(same.map(([key]) => key)).toEqual([]);
  });

  it('源码里没有动态 msgid（t(变量) 无法被静态检查与翻译）', () => {
    const dynamic = [];
    for (const file of readdirSync(jsDir).filter(f => f.endsWith('.js')).sort()) {
      if (SKIP_FILES.has(file)) continue;
      const source = readFileSync(jsDir + file, 'utf8');
      for (const hit of extract(source).dynamicTs) {
        dynamic.push(`js/${file}: ${hit.arg}`);
      }
    }
    expect(dynamic).toEqual([]);
  });
});

describe('源码中不允许漏包裹的中文', () => {
  it('js/ 下每个含中文的字面量都经过 t / tf / th / thc', () => {
    const offenders = [];
    for (const file of readdirSync(jsDir).filter(f => f.endsWith('.js')).sort()) {
      if (SKIP_FILES.has(file)) continue;
      const source = readFileSync(jsDir + file, 'utf8');
      for (const lit of extract(source).literals) {
        if (!lit.wrapped) offenders.push(`js/${file}: ${JSON.stringify(lit.raw.slice(0, 60))}`);
        // 对象字面量的键位置无法包裹：出现即须人工改写成「键 → 值」形式
        if (lit.keyPosition) offenders.push(`js/${file}: 中文出现在了对象键位置 ${JSON.stringify(lit.raw.slice(0, 40))}`);
      }
    }
    expect(offenders).toEqual([]);
  });

  it('布局里的可见中文都在 data-i18n* 上，没有裸文本', () => {
    const CJK = /[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/;
    const VISIBLE_ATTRS = ['title', 'placeholder', 'aria-label', 'alt'];
    const offenders = [];
    for (const path of [layoutPath, docsLayoutPath]) {
      const dom = new JSDOM(readFileSync(path, 'utf8'));
      const doc = dom.window.document;
      const walk = (node) => {
        for (const child of node.childNodes) {
          const isElement = child.nodeType === 1;
          const tag = isElement ? child.tagName.toLowerCase() : '';
          if (isElement && (tag === 'script' || tag === 'style')) continue;
          if (child.nodeType === 3 && CJK.test(child.textContent)) {
            // 文本节点：自身或任一祖先声明了 data-i18n / data-i18n-html 即可
            // （data-i18n-html 会整体替换 innerHTML，内部子节点的文案随之覆盖）
            let el = child.parentElement;
            let covered = false;
            while (el) {
              if (el.hasAttribute('data-i18n') || el.hasAttribute('data-i18n-html')) { covered = true; break; }
              el = el.parentElement;
            }
            if (!covered) offenders.push(`${path}: 裸文本 ${JSON.stringify(child.textContent.trim().slice(0, 40))}`);
            continue;
          }
          if (isElement) {
            for (const attr of VISIBLE_ATTRS) {
              const value = child.getAttribute(attr);
              if (value && CJK.test(value) && !child.hasAttribute('data-i18n-' + attr)) {
                offenders.push(`${path}: ${tag}[${attr}] = ${JSON.stringify(value.slice(0, 40))}`);
              }
            }
            walk(child);
          }
        }
      };
      walk(doc.body || doc.documentElement);
      if (CJK.test(doc.title) && !doc.querySelector('title[data-i18n]')) {
        offenders.push(`${path}: <title> 未声明 data-i18n`);
      }
    }
    expect(offenders).toEqual([]);
  });

  it('业务脚本里不能声明名为 t 的局部变量（会遮蔽翻译函数）', () => {
    const offenders = [];
    for (const file of readdirSync(jsDir).filter(f => f.endsWith('.js')).sort()) {
      if (SKIP_FILES.has(file)) continue;
      const source = readFileSync(jsDir + file, 'utf8');
      source.split('\n').forEach((line, index) => {
        const code = line.replace(/\/\/.*$/, '');
        if (/\b(const|let|var)\s+t\s*=/.test(code) || /\bt\s*=>/.test(code) || /\(\s*t\s*\)\s*=>/.test(code)) {
          offenders.push(`js/${file}:${index + 1}: ${line.trim().slice(0, 80)}`);
        }
      });
    }
    expect(offenders).toEqual([]);
  });
});

// ─── 注入接线（目录是编译期内联的，不能漏接） ────────────────
describe('目录注入接线', () => {
  const adminLayout = readFileSync(layoutPath, 'utf8');
  const docsLayout = readFileSync(docsLayoutPath, 'utf8');

  it('admin 布局先内联目录再内联业务 JS，且都带 CSP nonce', () => {
    const dataIndex = adminLayout.indexOf('__I18N_DATA__');
    const jsIndex = adminLayout.indexOf('__ADMIN_JS__');
    expect(dataIndex).toBeGreaterThan(-1);
    expect(jsIndex).toBeGreaterThan(dataIndex);
    expect(adminLayout).toContain('<script nonce="__CSP_NONCE__">__I18N_DATA__</script>');
  });

  it('文档页单独内联目录 + i18n 运行时（不加载管理后台的整套 JS）', () => {
    expect(docsLayout).toContain('<script nonce="__CSP_NONCE__">__I18N_DATA__</script>');
    expect(docsLayout).toContain('<script nonce="__CSP_NONCE__">__I18N_JS__</script>');
    expect(docsLayout).toContain('applyStaticI18n()');
  });

  it('两个页面都有语言下拉，并在初始化时水合', () => {
    expect(adminLayout).toContain('id="locale-select"');
    expect(docsLayout).toContain('id="locale-select"');
    const tail = readFileSync(jsDir + '30-tail.js', 'utf8');
    expect(tail).toMatch(/applyStaticI18n\(\);\s*\ninitLocaleSwitcher\(\);/);
    // 静态文案必须先于登录流程本地化（否则第一帧是中英混排）
    // initAuth 在上面有函数定义，这里比的是「调用」的位置
    expect(tail.indexOf('applyStaticI18n()')).toBeLessThan(tail.lastIndexOf('initAuth()'));
  });
});

// ─── 布局回归（i18n 把文案变成 flex item 后踩过的坑） ────────────
describe('布局：i18n 文案不得被压成逐字竖排', () => {
  const css = readFileSync(fileURLToPath(new URL('../css/admin.css', import.meta.url)), 'utf8');

  // 回归背景：文案从「裸文本」变成 <span data-i18n> 后就成了 flex item，
  // 空间不足时 flex 会把它压到 min-content —— 中文的 min-content 恰好是 1 个字，
  // 于是「文档」「改密码」竖着排，顶栏高度也跟着跳。
  it('顶栏控件 nowrap 且不参与收缩', () => {
    expect(css).toMatch(/\.header-link,\s*\.btn-header\s*\{[^}]*white-space:\s*nowrap[^}]*\}/);
    expect(css).toMatch(/\.header-link,\s*\.btn-header\s*\{[^}]*flex:\s*0 0 auto[^}]*\}/);
    expect(css).toMatch(/\.header \.right\s*\{[^}]*flex:\s*0 0 auto[^}]*\}/);
  });

  it('标题让位用省略号，而不是把字挤成竖排', () => {
    expect(css).toMatch(/\.header-title\s*\{[^}]*min-width:\s*0[^}]*\}/);
    expect(css).toMatch(/\.header-title > span\s*\{[^}]*text-overflow:\s*ellipsis[^}]*\}/);
  });

  it('窄屏只保留图标，保证「登出」不被挤出屏幕', () => {
    expect(css).toMatch(/@media \(max-width: 420px\)[\s\S]*?\.header-label\s*\{[^}]*display:\s*none/);
    // 布局里的顶栏文字必须带 .header-label（否则窄屏规则命不中）
    const layout = readFileSync(layoutPath, 'utf8');
    for (const key of ['文档', '改密码']) {
      expect(layout).toContain(`class="header-label" data-i18n="${key}"`);
    }
  });

  it('页面动作按钮（.btn）不换行：文案 span 同样是 flex item', () => {
    expect(css).toMatch(/\.btn \{[^}]*white-space:\s*nowrap/);
  });
});

// ─── 运行时行为 ─────────────────────────────────────────────
describe('i18n 运行时', () => {
  let window;

  beforeAll(() => {
    const dom = new JSDOM(`<!doctype html><html lang="zh-CN"><head><title>EasyBot 管理后台</title></head><body>
      <h1 data-i18n="概览">概览</h1>
      <p data-i18n-html='<strong>本页只读</strong>'>x</p>
      <input id="i" placeholder="输入管理员密码" data-i18n-placeholder="输入管理员密码">
      <button id="b" title="刷新" data-i18n-title="刷新">刷新</button>
    </body></html>`, { runScripts: 'outside-only', url: 'http://localhost/admin' });
    window = dom.window;
    // 注入一份两语言的假目录（真实目录由 build.rs 内联，见 admin_layout.html 的 __I18N_DATA__）
    window.eval(`window.EASYBOT_I18N = {
      defaultLocale: 'zh-CN',
      locales: ['zh-CN', 'en-US'],
      messages: {
        'zh-CN': { __meta: { name: '简体中文', htmlLang: 'zh-CN' } },
        'en-US': {
          __meta: { name: 'English', htmlLang: 'en' },
          '概览': 'Overview',
          '<strong>本页只读</strong>': '<strong>Read-only</strong>',
          '共 {0} 个实例': '{0} instances',
          '刷新': 'Refresh',
          '输入管理员密码': 'Enter the admin password',
          '界面语言': 'Interface language',
          '删除': 'Delete',
          '已删除 {0} 项': '{0} deleted',
          '登录': 'Sign in',
        },
      },
    };`);
    window.eval(readFileSync(jsDir + '00-i18n.js', 'utf8'));
    window.eval(readFileSync(jsDir + '00-utils.js', 'utf8'));
  });

  it('默认走目录默认语言，缺失键回退中文原文', () => {
    expect(window.t('概览')).toBe('Overview');
    expect(window.t('目录里没有这句')).toBe('目录里没有这句');
  });

  it('t() 支持具名与位置占位符', () => {
    expect(window.t('已删除 {0} 项', [3])).toBe('3 deleted');
    expect(window.tf`共 ${3} 个实例`).toBe('3 instances');
  });

  it('缺参时占位符原样保留（便于发现漏传）', () => {
    expect(window.t('已删除 {0} 项', [])).toBe('{0} deleted');
  });

  it('thc() 只翻译文本节点与可见属性，标签结构不变', () => {
    const html = '<div class="x" title="刷新"><b>删除</b></div>';
    expect(window.thc(html)).toBe('<div class="x" title="Refresh"><b>Delete</b></div>');
  });

  it('th`` 按文本节点翻译并保留插值', () => {
    const n = 2;
    expect(window.th`<span>删除</span><i>${n}</i>`).toBe('<span>Delete</span><i>2</i>');
  });

  it('applyStaticI18n 处理 data-i18n / data-i18n-html / 属性与 <html lang>', () => {
    window.applyStaticI18n();
    expect(window.document.querySelector('h1').textContent).toBe('Overview');
    expect(window.document.querySelector('p').innerHTML).toBe('<strong>Read-only</strong>');
    expect(window.document.getElementById('i').placeholder).toBe('Enter the admin password');
    expect(window.document.getElementById('b').title).toBe('Refresh');
    // 本测试的 jsdom navigator 是 en-US，故探测到英文；lang 取目录 __meta.htmlLang
    expect(window.document.documentElement.getAttribute('lang')).toBe('en');
  });

  it('语言探测：?lang= 优先，其次 localStorage，最后浏览器语言', () => {
    const detect = (search, stored, langs) => {
      const dom = new JSDOM('<!doctype html><html><body></body></html>', {
        runScripts: 'outside-only',
        url: 'http://localhost/admin' + (search || ''),
      });
      dom.window.EASYBOT_I18N = window.EASYBOT_I18N;
      if (stored) dom.window.localStorage.setItem('easybot_locale', stored);
      Object.defineProperty(dom.window.navigator, 'languages', { value: langs, configurable: true });
      Object.defineProperty(dom.window.navigator, 'language', { value: langs[0], configurable: true });
      dom.window.eval(readFileSync(jsDir + '00-i18n.js', 'utf8'));
      return dom.window.i18nDetectLocale();
    };
    expect(detect('?lang=en-US', null, ['zh-CN'])).toBe('en-US');
    expect(detect('', 'en-US', ['zh-CN'])).toBe('en-US');
    expect(detect('', null, ['en-GB'])).toBe('en-US'); // 主语言前缀匹配
    expect(detect('', null, ['ja-JP'])).toBe('zh-CN'); // 未支持 → 目录默认
  });
});
