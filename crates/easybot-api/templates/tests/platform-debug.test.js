// 平台选择器（共用组件）+ API Key 调试面板
//
// 要求 7：内置平台排前面、插件扩展平台排后面，且三处（Bots/Messages/Sessions）复用同一个组件。
// 要求 2：调试面板绑定到具体 Key 条目、不要求输入明文 Key。

import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const utils = readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8');
const icons = readFileSync(fileURLToPath(new URL('../js/01-icons.js', import.meta.url)), 'utf8');
const ui = readFileSync(fileURLToPath(new URL('../js/02-ui.js', import.meta.url)), 'utf8');
const platformSelect = readFileSync(fileURLToPath(new URL('../js/03-platform-select.js', import.meta.url)), 'utf8');
const apikeys = readFileSync(fileURLToPath(new URL('../js/28-apikeys.js', import.meta.url)), 'utf8');
const dialogs = readFileSync(fileURLToPath(new URL('../js/29-apikey-dialogs.js', import.meta.url)), 'utf8');

const TYPES = [
  { platform: 'easybot-hello-adapter', display_name: 'Hello Adapter', plugin: 'hello' },
  { platform: 'telegram', display_name: 'Telegram', plugin: null },
  { platform: 'wechat', display_name: '微信', plugin: null },
  { platform: 'discord', display_name: 'Discord', plugin: null },
  { platform: 'zzz-plugin', display_name: 'Zzz', plugin: 'zzz' },
];

let window;

beforeAll(() => {
  const dom = new JSDOM('<!doctype html><html><body></body></html>', { runScripts: 'outside-only' });
  window = dom.window;
  window.eval(i18nRuntime);
  window.eval(utils);
  window.eval(icons);
  window.eval(ui);
  window.eval(platformSelect);
  for (const name of [
    'escapeHtml', 'icon', 'sortPlatformTypes', 'fillPlatformSelect', 'platformOptionLabel',
    'botPlatformLabel', 'botPlatformOptionLabel',
  ]) {
    globalThis[name] = window[name];
  }
});

describe('sortPlatformTypes（内置优先，插件在后）', () => {
  it('内置平台在前、插件平台在后', () => {
    const rows = sortPlatformTypes(TYPES);
    const platforms = rows.map(row => row.platform);
    // 内置三个（按平台 id 排序）先出现
    expect(platforms.slice(0, 3)).toEqual(['discord', 'telegram', 'wechat']);
    // 插件两个在后
    expect(platforms.slice(3)).toEqual(['easybot-hello-adapter', 'zzz-plugin']);
  });

  it('未注册但仍有实例的平台排最后一组并标记', () => {
    const rows = sortPlatformTypes(TYPES, ['ghost-platform']);
    expect(rows.at(-1).platform).toBe('ghost-platform');
    expect(rows.at(-1).unregistered).toBe(true);
  });

  it('插件平台在选项里带「插件」后缀，未注册的带「未注册」', () => {
    const select = window.document.createElement('select');
    fillPlatformSelect(select, { types: TYPES, extraPlatforms: ['ghost-platform'], allLabel: '所有平台' });
    const texts = [...select.options].map(option => option.textContent);
    expect(texts[0]).toBe('所有平台');
    expect(texts.some(text => text.includes('插件'))).toBe(true);
    expect(texts.at(-1)).toContain('未注册');
  });

  it('保留当前选中值（刷新数据时不跳回第一项）', () => {
    const select = window.document.createElement('select');
    fillPlatformSelect(select, { types: TYPES, allLabel: '所有平台' });
    select.value = 'telegram';
    fillPlatformSelect(select, { types: TYPES, allLabel: '所有平台' });
    expect(select.value).toBe('telegram');
  });
});

describe('API Key 调试面板（内联在 Key 行下方、不需要明文 Key）', () => {
  it('调试面板 HTML 里没有 Key 输入框', () => {
    expect(dialogs).not.toContain('debug-key-input');
    expect(dialogs).not.toContain('粘贴完整 API Key');
  });

  it('调试改为服务端模拟接口（不带 Key 明文）', () => {
    expect(dialogs).toContain('/debug`');
    expect(dialogs).toContain('as_key_id');
    // 明文 Key 只可能来自「刚创建的那一次」，不得再用于调试请求
    expect(apikeys).not.toContain("openDebugPanel(key.id, key.name");
  });

  it('面板插在被点击行的下一个兄弟节点（与该条目同宽、有明确归属）', () => {
    expect(dialogs).toContain('row.after(debugRow)');
    expect(dialogs).toContain("tr.debug-row");
    expect(apikeys).toContain('data-key-id="${keyId}"');
  });
});
