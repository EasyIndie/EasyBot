// 页面结构与设计一致性（布局级断言，防止「新加一个页签时忘了页头」这类漂移）
//
// 为什么要这个测试：管理后台 10 个页签的结构过去是各写各的（有的直接甩一排按钮、
// 有的把标题塞进卡片、有的什么都没有）。统一成 `.page-header`（标题 + 说明 + 整页动作）
// 之后，需要一条守门断言，否则第 11 个页签很容易又长成另一个样子。

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';

const layout = readFileSync(fileURLToPath(new URL('../admin_layout.html', import.meta.url)), 'utf8');
const css = readFileSync(fileURLToPath(new URL('../css/admin.css', import.meta.url)), 'utf8');
const dom = new JSDOM(layout);
const document = dom.window.document;

const sections = [...document.querySelectorAll('section.tab-content')];
const tabButtons = [...document.querySelectorAll('.tab-btn')];

describe('标签页结构', () => {
  it('每个页签都有 section 与导航按钮，且一一对应', () => {
    expect(sections.length).toBeGreaterThanOrEqual(10);
    const tabIds = tabButtons.map(btn => btn.dataset.tab);
    for (const section of sections) {
      const name = section.id.replace(/^tab-/, '');
      expect(tabIds, `导航缺少 ${name}`).toContain(name);
    }
    for (const tab of tabIds) {
      expect(sections.map(section => section.id), `缺少 tab-${tab}`).toContain(`tab-${tab}`);
    }
  });

  it('每个页签都有统一的页头（标题 + 说明）', () => {
    for (const section of sections) {
      const name = section.id.replace(/^tab-/, '');
      const header = section.querySelector('.page-header');
      expect(header, `${name} 缺少 .page-header`).toBeTruthy();
      expect(header.querySelector('.page-title'), `${name} 缺少 .page-title`).toBeTruthy();
      expect(header.querySelector('.page-desc'), `${name} 缺少 .page-desc`).toBeTruthy();
    }
  });

  it('页签里不再出现「标题塞进卡片 + inline 样式」的旧写法', () => {
    for (const section of sections) {
      const legacy = section.querySelector('h3[style*="font-size"]');
      expect(legacy, `${section.id} 仍有内联样式的 h3，请改用 .card-title / .section-title`).toBeNull();
    }
  });

  it('导航图标一律内联 SVG（不用 emoji）', () => {
    for (const btn of tabButtons) {
      expect(btn.querySelector('svg'), `${btn.dataset.tab} 缺少 SVG 图标`).toBeTruthy();
    }
    // 常见 emoji 区段：出现即视为回潮
    const emoji = /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u;
    expect(emoji.test(layout)).toBe(false);
  });
});

describe('设计系统类', () => {
  const required = [
    '.page-header', '.page-title', '.page-desc', '.page-actions',
    '.section-title', '.card-flat', '.card-title',
    '.cell-primary', '.cell-sub', '.cell-muted', '.table-empty',
    '.swagger-page', '.swagger-tag', '.swagger-op', '.swagger-method', '.swagger-table',
  ];
  it('布局用到的语义类都在 CSS 里定义', () => {
    for (const cls of required) {
      expect(css, `${cls} 未定义`).toContain(`${cls} {`);
    }
  });

  it('API 文档入口在管理后台、且全站不再直链 /swagger', () => {
    const nav = tabButtons.map(btn => btn.dataset.tab);
    expect(nav).toContain('apidocs');
    // 首页就是管理后台（落地页模板已删除）：整份 admin 布局里不得出现 swagger 入口
    expect(layout).not.toContain('href="/swagger"');
  });

  it('首页即登录页：hero（logo/标题/副标题）+ 密码框 + 登录按钮', () => {
    const box = document.querySelector('.login-box');
    expect(box, '缺少登录框').toBeTruthy();
    expect(box.querySelector('.login-hero img'), '缺少 logo').toBeTruthy();
    expect(box.querySelector('.login-hero h1')?.textContent).toContain('EasyBot');
    expect(box.querySelector('.login-tagline'), '缺少副标题').toBeTruthy();
    expect(box.querySelector('#login-password'), '缺少密码框').toBeTruthy();
    expect(box.querySelector('.login-submit'), '缺少登录按钮').toBeTruthy();
    // 首页不再放文档入口（用户要求）：文档入口只在管理后台 header 里
    expect(box.querySelector('a[href="/docs"]'), '登录门面不应含文档入口').toBeNull();
    expect(document.querySelector('header a[href="/docs"]'), '管理后台缺少文档入口').toBeTruthy();
  });

  it('登录门面页脚显示版本号（模板占位符需被注入）', () => {
    const foot = document.querySelector('.login-foot');
    expect(foot, '缺少登录页脚').toBeTruthy();
    expect(foot.textContent).toContain('__VERSION__');
  });

  it('下拉框统一用 .toolbar-select，不再写死像素宽度', () => {
    for (const select of document.querySelectorAll('select')) {
      expect(select.getAttribute('style') || '', `${select.id} 仍写死宽度`).not.toMatch(/width:\s*\d+px/);
    }
    expect(css).toContain('select.toolbar-select');
    expect(css).toMatch(/appearance:\s*none/);
  });
});
