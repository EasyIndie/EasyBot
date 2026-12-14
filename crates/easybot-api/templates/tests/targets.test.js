// Target（`bot:chat`）唯一真值守卫
//
// 历史问题：`bot:chat` 在六处被各自拼出来，每处写一遍 `bot_id || platform`。
// 结果调试面板把 **platform 当 bot id**，生成 `discord:<chatId>` 这种旧格式 target，
// 模拟请求必然被判「target 首段必须是 bot id」（用户截图就是这么来的）。
//
// 本测试守住两件事：
//   1. 路由身份的解析**只有一份实现**（04-targets.js）；
//   2. 其它文件只能调用它，不许再写 `bot_id || platform` 之类的回退链。

import { describe, it, expect } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { i18nRuntime } from './helpers/i18n.js';
import { JSDOM } from 'jsdom';

const JS_DIR = fileURLToPath(new URL('../js/', import.meta.url));
const read = name => readFileSync(JS_DIR + name, 'utf8');
const allFiles = readdirSync(JS_DIR).filter(name => name.endsWith('.js'));
const sources = Object.fromEntries(allFiles.map(name => [name, read(name)]));

const targets = read('04-targets.js');

describe('Target 拼接唯一真值（04-targets.js）', () => {
  it('提供 routingBotId / targetIdOf / targetCatalog / targetOptionsHtml', () => {
    for (const fn of ['routingBotId', 'targetIdOf', 'targetCatalog', 'targetOptionsHtml']) {
      expect(targets).toContain(`function ${fn}`);
    }
  });

  it('路由身份回退链完整（bot_id → botId → source.bot_id → key 首段 → platform）', () => {
    const body = targets.slice(targets.indexOf('function routingBotId'), targets.indexOf('function targetIdOf'));
    for (const field of ['bot_id', 'botId', 'source', 'key', 'platform']) {
      expect(body).toContain(field);
    }
  });

  it('只在 04-targets.js 里定义 bot id 解析（其它文件不得重复实现）', () => {
    const offenders = [];
    for (const [name, source] of Object.entries(sources)) {
      if (name === '04-targets.js') continue;
      // 兼容别名可以有，但必须是「转调」而不是重写回退链
      const decl = source.match(/^function (\w*(?:BotId|botId|routingId)\w*)\(/gm) || [];
      for (const line of decl) {
        const fnName = line.replace(/^function /, '').replace(/\($/, '');
        const bodyStart = source.indexOf(line);
        const bodyEnd = source.indexOf('\n}', bodyStart);
        const body = source.slice(bodyStart, bodyEnd === -1 ? bodyStart + 300 : bodyEnd);
        const isForwarder = /return\s+routingBotId\(/.test(body);
        // 只关心「从会话/消息/授权里解析路由身份」的函数：它们的特征是出现
        // platform 回退或 source.bot_id。诸如 `suggestBotId`（为新 bot 生成建议 id）
        // 属于另一件事，不算重复实现。
        const isRoutingResolver = /source\.bot_id|\|\|\s*platform|platform\s*\|\|/.test(body);
        if (!isForwarder && isRoutingResolver) offenders.push(`${name}: ${fnName}`);
      }
    }
    expect(offenders).toEqual([]);
  });

  it('没有页面再把 platform 当成 bot id 拼 target', () => {
    const offenders = [];
    for (const [name, source] of Object.entries(sources)) {
      if (name === '04-targets.js') continue;
      // `platform}:${chat` / `${platform}:${chatId}` 这类拼法一律禁止
      if (/\$\{\s*(?:session\.|grant\.|s\.|m\.)?platform\s*\}\s*:\s*\$\{/.test(source)) {
        offenders.push(name);
      }
    }
    expect(offenders).toEqual([]);
  });

  it('调试面板的 Target 目录来自 targetCatalog（含已授权但无活跃会话的 Target）', () => {
    const dialogs = sources['29-apikey-dialogs.js'];
    const body = dialogs.slice(dialogs.indexOf('async function debugLoadTargets'));
    expect(body.slice(0, 2000)).toContain('targetCatalog(');
    expect(body.slice(0, 2000)).toContain('target-grants');
    expect(body.slice(0, 2000)).toContain('targetOptionsHtml(');
  });

  it('消息页候选、授权弹窗、会话页都走共用实现', () => {
    expect(sources['26-messages.js']).toContain('targetCatalog(sessions)');
    expect(sources['28-apikeys.js']).toContain('targetCatalog(sessions, grants)');
    expect(sources['25-sessions.js']).toContain('sessionBotIdOf(');
    // 别名必须是「转调」，不是重新实现
    expect(sources['04-targets.js']).toContain('function sessionBotIdOf(s) { return routingBotId(s); }');
  });
});

describe('Target 目录语义', () => {
  it('合并活跃会话与授权，去重后按 target 排序', async () => {
    const dom = new JSDOM('<!doctype html><html><body></body></html>', { runScripts: 'outside-only' });
    dom.window.eval(i18nRuntime);
    dom.window.eval(read('00-utils.js'));
    dom.window.eval(read('01-icons.js'));
    dom.window.eval(targets);

    const sessions = [
      { key: 'discord-test1:111', platform: 'discord', chat_id: '111', source: { bot_id: 'discord-test1', chat_name: '私聊 A' } },
      { key: 'discord-test2:222', platform: 'discord', chat_id: '222', source: { bot_id: 'discord-test2' } },
      // 旧数据：没有 source.bot_id，只有 key
      { key: 'feishu-legacy:oc_x', platform: 'feishu', chat_id: 'oc_x', source: {} },
    ];
    const grants = [
      { bot_id: 'qq-test1', platform: 'qq', chat_id: 'group-9', actions: ['messages:send'] },
      { bot_id: 'discord-test1', platform: 'discord', chat_id: '111', actions: ['messages:read'] },
    ];

    const catalog = dom.window.targetCatalog(sessions, grants);
    const ids = catalog.map(item => item.target);

    expect(ids).toEqual([
      'discord-test1:111',
      'discord-test2:222',
      'feishu-legacy:oc_x',
      'qq-test1:group-9',
    ]);
    // 同一个 target 只出现一次，且会话名与授权 actions 合并
    const merged = catalog.find(item => item.target === 'discord-test1:111');
    expect(merged.name).toBe('私聊 A');
    expect(merged.actions).toContain('messages:read');
    expect(merged.granted).toBe(true);
    // 只有授权、没有活跃会话的 Target 也在目录里（否则没法验证授权）
    expect(ids).toContain('qq-test1:group-9');
    // 标签统一：bot:chat · 名字 · 平台（平台与 bot 同名时不重复）
    expect(merged.label).toBe('discord-test1:111 · 私聊 A · discord');
    expect(dom.window.targetLabel({ target: 'telegram', botId: 'telegram', platform: 'telegram' })).toBe('telegram');
  });

  it('回退链与后端 Session::routing_id() 一致', async () => {
    const dom = new JSDOM('<!doctype html><html><body></body></html>', { runScripts: 'outside-only' });
    dom.window.eval(read('00-utils.js'));
    dom.window.eval(targets);
    const id = dom.window.routingBotId;

    expect(id({ bot_id: 'a' })).toBe('a');
    expect(id({ botId: 'b' })).toBe('b');
    expect(id({ key: 'c:1', source: { bot_id: 'c' }, platform: 'telegram' })).toBe('c');
    expect(id({ key: 'd:1', source: {}, platform: 'telegram' })).toBe('d');
    expect(id({ platform: 'telegram' })).toBe('telegram');
    expect(id(null)).toBe('');
  });
});
