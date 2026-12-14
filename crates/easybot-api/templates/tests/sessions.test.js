// 会话页交互（多选批量删除 / 排序 / 分组 / 过滤）
//
// 这些是「会话多了以后」才暴露的问题：逐个点删除是重复劳动（要求 4），
// 列表没有排序/分组/过滤就只能靠眼睛扫（要求 6）。

import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const utils = readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8');
const icons = readFileSync(fileURLToPath(new URL('../js/01-icons.js', import.meta.url)), 'utf8');
const ui = readFileSync(fileURLToPath(new URL('../js/02-ui.js', import.meta.url)), 'utf8');
const platformSelect = readFileSync(fileURLToPath(new URL('../js/03-platform-select.js', import.meta.url)), 'utf8');
const targets = readFileSync(fileURLToPath(new URL('../js/04-targets.js', import.meta.url)), 'utf8');
const sessions = readFileSync(fileURLToPath(new URL('../js/25-sessions.js', import.meta.url)), 'utf8');

const SESSIONS = [
  {
    key: 'telegram-prod:1', platform: 'telegram', chat_id: '1',
    source: { bot_id: 'telegram-prod', chat_type: 'Group', chat_name: '产品群' },
    created_at: 1000, updated_at: 3000, last_message_at: 3000, last_message: 'hello',
  },
  {
    key: 'discord-test:2', platform: 'discord', chat_id: '2',
    source: { bot_id: 'discord-test', chat_type: 'Dm', user_name: 'Alice' },
    created_at: 1000, updated_at: 5000, last_message_at: 5000, last_message: 'ping',
  },
  {
    key: 'telegram-prod:3', platform: 'telegram', chat_id: '3',
    source: { bot_id: 'telegram-prod', chat_type: 'Dm', user_name: 'Bob' },
    created_at: 1000, updated_at: 1000, last_message_at: 1000, last_message: 'zzz',
  },
];

beforeAll(() => {
  const dom = new JSDOM('<!doctype html><html><body></body></html>', { runScripts: 'outside-only' });
  dom.window.eval(i18nRuntime);
  dom.window.eval(utils);
  dom.window.eval(icons);
  dom.window.eval(ui);
  dom.window.eval(platformSelect);
  dom.window.eval(targets);
  dom.window.eval(sessions);
  for (const name of [
    'escapeHtml', 'icon', 'platformBadgeClass', 'chatTypeBadgeClass', 'botPlatformLabel',
    'botPlatformOptionLabel', 'sortPlatformTypes', 'uiEmptyState',
    'getDisplayName', 'sessionBotIdOf', 'applySessionsView', 'setSessionsView',
  ]) {
    globalThis[name] = dom.window[name];
  }
});

describe('applySessionsView', () => {
  it('默认按最近活跃排序', () => {
    setSessionsView({ sort: 'recent', group: 'none', platform: '', bot: '', search: '' });
    const [group] = applySessionsView(SESSIONS);
    expect(group.rows.map(s => s.key)).toEqual([
      'discord-test:2', 'telegram-prod:1', 'telegram-prod:3',
    ]);
  });

  it('按平台过滤 + 按名称排序', () => {
    setSessionsView({ platform: 'telegram', sort: 'name' });
    const [group] = applySessionsView(SESSIONS);
    expect(group.rows.map(s => s.key)).toEqual(['telegram-prod:1', 'telegram-prod:3']);
  });

  it('按 bot 实例过滤（不是平台名）', () => {
    setSessionsView({ platform: '', bot: 'discord-test', sort: 'recent' });
    const [group] = applySessionsView(SESSIONS);
    expect(group.rows.map(s => s.key)).toEqual(['discord-test:2']);
  });

  it('关键词命中名称 / key / chat id', () => {
    setSessionsView({ bot: '', search: 'bob' });
    expect(applySessionsView(SESSIONS)[0].rows.map(s => s.key)).toEqual(['telegram-prod:3']);
    setSessionsView({ search: 'telegram-prod:1' });
    expect(applySessionsView(SESSIONS)[0].rows.map(s => s.key)).toEqual(['telegram-prod:1']);
    setSessionsView({ search: '' });
  });

  it('按 bot 实例分组', () => {
    setSessionsView({ group: 'bot', sort: 'recent' });
    const groups = applySessionsView(SESSIONS);
    expect(groups.map(g => g.title)).toEqual(['discord-test', 'telegram-prod']);
    expect(groups[1].rows).toHaveLength(2);
    setSessionsView({ group: 'none' });
  });

  it('按平台分组', () => {
    setSessionsView({ group: 'platform' });
    const groups = applySessionsView(SESSIONS);
    expect(groups.map(g => g.title)).toEqual(['discord', 'telegram']);
    setSessionsView({ group: 'none' });
  });
});

describe('sessionBotIdOf', () => {
  it('优先 source.bot_id（路由身份）', () => {
    expect(sessionBotIdOf(SESSIONS[0])).toBe('telegram-prod');
  });

  it('旧数据回退到 key 首段', () => {
    expect(sessionBotIdOf({ key: 'feishu-test:abc', platform: 'feishu', source: {} })).toBe('feishu-test');
  });
});
