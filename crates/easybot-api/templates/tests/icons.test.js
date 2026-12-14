// 管理后台图标契约测试（防止 emoji 回潮 / 图标名写错）
//
// 三条不变量：
//   1) 布局与脚本里只能出现 SVG 图标，不能再有 emoji（跨平台渲染不一致）；
//   2) 布局里每个 data-icon="x" 的 x 都必须在 ICON_PATHS 中存在（防拼错后静默丢图标）；
//   3) icon() / platformHtml() 的产物是内联 <svg>，且平台名做了 HTML 转义。
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const dir = fileURLToPath(new URL('../js/', import.meta.url));
const layoutPath = fileURLToPath(new URL('../admin_layout.html', import.meta.url));
const cssPath = fileURLToPath(new URL('../css/admin.css', import.meta.url));

const read = p => readFileSync(p, 'utf8');
const jsFiles = readdirSync(dir).filter(f => f.endsWith('.js'));

// emoji：带颜色的图形字符（不包含 → ← ↑ ↓ 这类纯排版箭头）
const EMOJI = /[\p{Extended_Pictographic}\u{FE0F}]/u;

let window;

beforeAll(() => {
  const dom = new JSDOM('<!doctype html><html><body></body></html>', { runScripts: 'outside-only' });
  window = dom.window;
  window.eval(i18nRuntime);
  window.eval(read(fileURLToPath(new URL('../js/00-utils.js', import.meta.url))));
  window.eval(read(fileURLToPath(new URL('../js/01-icons.js', import.meta.url))));
});

describe('图标模块', () => {
  it('icon() 输出内联 SVG，并继承 currentColor', () => {
    const svg = window.icon('plus');
    expect(svg.startsWith('<svg')).toBe(true);
    expect(svg).toContain('stroke="currentColor"');
    expect(svg).toContain('aria-hidden="true"');
  });

  it('未知图标名返回空串（调用方不会插入 undefined）', () => {
    expect(window.icon('definitely-not-an-icon')).toBe('');
  });

  it('平台图标是 SVG 而不是 emoji，且名称被转义', () => {
    for (const p of ['telegram', 'discord', 'feishu', 'qq', 'wechat']) {
      const html = window.platformHtml(p);
      expect(html).toContain('<svg');
      expect(html).not.toMatch(EMOJI);
    }
    expect(window.platformHtml('<b>x</b>')).toContain('&lt;b&gt;');
  });
});

describe('布局契约', () => {
  const layout = read(layoutPath);

  it('没有任何 emoji 图标', () => {
    const hits = layout.split('\n')
      .map((line, i) => [i + 1, line])
      .filter(([, line]) => EMOJI.test(line));
    expect(hits.map(([n, l]) => `${n}: ${l.trim().slice(0, 60)}`)).toEqual([]);
  });

  it('每个 data-icon 都能在 ICON_PATHS 中找到', () => {
    const names = [...layout.matchAll(/data-icon="([a-zA-Z]+)"/g)].map(m => m[1]);
    expect(names.length).toBeGreaterThan(10);
    const known = new Set(window.iconNames());
    const missing = [...new Set(names)].filter(n => !known.has(n));
    expect(missing).toEqual([]);
  });

  it('翻页按钮不带箭头字符，统计与页码分列两侧', () => {
    // 文案可能带 data-i18n 属性（国际化），只断言「按钮 → 文字」的对应关系
    expect(layout).toMatch( /id="bots-prev"[^>]*>上一页</);
    expect(layout).toMatch(/id="bots-next"[^>]*>下一页</);
    expect(layout).not.toMatch(/id="bots-(prev|next)"[^>]*>\s*[←→]/);
    expect(layout).toContain('class="table-footer"');
    expect(layout).toContain('class="pager"');
  });

  it('Bots 页不再有解释性长段落', () => {
    expect(layout).not.toContain('bot 定义的唯一真值是');
  });
});

describe('样式契约', () => {
  it('CSS 里没有 emoji 伪元素（勾选改为纯 CSS 形状）', () => {
    const css = read(cssPath);
    expect(css).not.toMatch(EMOJI);
    expect(css).not.toMatch(/content:\s*'[✓✔]/);
  });
});

describe('脚本契约', () => {
  it('模板字符串里不能用字符串拼接的图标（会原样显示成代码文本）', () => {
    // 回归：`...>' + icon('shield') + '文字` 写在**模板字符串**里不会拼接，
    // 页面上会原样显示成 "' + icon('shield', { size: 12 }) + 'Target 授权"。
    // 单引号字符串里的同样写法是正确的，所以必须按字符追踪模板字符串状态。
    const offenders = [];
    for (const file of jsFiles) {
      const source = read(`${dir}${file}`);
      let inTemplate = false;
      let line = 1;
      for (let i = 0; i < source.length; i++) {
        const ch = source[i];
        if (ch === '\n') line += 1;
        const escaped = source[i - 1] === '\\';
        if (ch === '`' && !escaped) {
          inTemplate = !inTemplate;
          continue;
        }
        if (inTemplate && source.startsWith("' + icon(", i)) {
          const snippet = source.slice(i, source.indexOf('\n', i) || undefined);
          offenders.push(`${file}:${line}: ${snippet.trim().slice(0, 70)}`);
        }
      }
    }
    expect(offenders).toEqual([]);
  });

  it('js/ 下没有任何 emoji 图标', () => {
    const offenders = [];
    for (const file of jsFiles) {
      read(`${dir}${file}`).split('\n').forEach((line, i) => {
        const code = line.trim();
        if (code.startsWith('//') || code.startsWith('*')) return; // 注释里的箭头不算
        const m = line.match(EMOJI);
        if (m) offenders.push(`${file}:${i + 1}: ${code.slice(0, 60)}`);
      });
    }
    expect(offenders).toEqual([]);
  });
});
