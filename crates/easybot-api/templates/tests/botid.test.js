// BotID 身份回归测试：
//  1. 「回复」按钮必须用 bot_id 作为 target 首段（曾用 platform → 多实例下发送失败）
//  2. Target 授权目录必须按 bot_id 去重与匹配（同平台两实例共享同一 chat 时不混淆）
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const load = name => readFileSync(fileURLToPath(new URL(`../js/${name}`, import.meta.url)), 'utf8');

let window;

const SESSIONS = [
  {
    key: 'feishu_work:oc_shared',
    platform: 'feishu',
    chat_id: 'oc_shared',
    source: { bot_id: 'feishu_work', chat_name: 'work group', chat_type: 'Group' },
    custom_name: null,
  },
  {
    key: 'feishu_home:oc_shared',
    platform: 'feishu',
    chat_id: 'oc_shared',
    source: { bot_id: 'feishu_home', chat_name: 'home group', chat_type: 'Group' },
    custom_name: null,
  },
];

const GRANTS = [
  {
    id: 'g1', subject_id: 's1', bot_id: 'feishu_work', platform: 'feishu',
    chat_id: 'oc_shared', actions: ['messages:read'], created_at: 0, created_by: 'admin',
  },
];

beforeAll(async () => {
  const dom = new JSDOM(`<!doctype html><html><body>
    <div id="apikeys-loading"></div>
    <div id="apikeys-content"></div>
    <div id="toast-container"></div>
    <div id="login-overlay"></div><div id="logout-btn"></div>
    <input id="login-password"><div id="login-error"></div>
    <button id="login-btn">登录</button>
    <div id="tabs-bar"></div><div id="detail-modal"></div>
    <div id="modal-title"></div><pre id="modal-body"></pre>
    <input id="msg-target"><textarea id="msg-text"></textarea>
    <div id="msg-send-result"></div><datalist id="msg-target-options"></datalist>
    <table><tbody id="msg-list"></tbody></table>
  </body></html>`, { runScripts: 'outside-only', url: 'http://localhost/admin' });

  window = dom.window;
  window.fetch = async (path) => ({
    ok: true,
    status: 200,
    text: async () => JSON.stringify(
      String(path).startsWith('/api/v1/sessions') ? { sessions: SESSIONS }
        : String(path).includes('target-grants') ? GRANTS
          : {}),
  });
  window.confirm = () => true;
  window.alert = () => {};
  window.Element.prototype.scrollIntoView = function () {};
  window.eval(i18nRuntime);
  window.eval('var apiKey = "test-key";');
  window.eval('function disconnectWebSocket() {} function stopLogPolling() {} function connectWebSocket() {}');
  for (const file of ['00-utils.js', '01-icons.js', '02-ui.js', '04-targets.js', '10-core.js', '28-apikeys.js']) {
    window.eval(load(file));
  }
});

describe('消息「回复」使用 bot_id', () => {
  it('target 首段是 bot id，而不是平台名', () => {
    const row = window.renderMessageRow({
      timestamp: 1, bot_id: 'feishu_work', platform: 'feishu', chat_id: 'oc_x', text: 'hi', role: 'User',
    });
    window.document.getElementById('msg-list').appendChild(row);
    row.querySelector('.btn-reply').click();
    expect(window.document.getElementById('msg-target').value).toBe('feishu_work:oc_x');
  });

  it('旧消息没有 bot_id 时回退 platform（不产生空首段）', () => {
    const row = window.renderMessageRow({
      timestamp: 1, platform: 'telegram', chat_id: '42', text: 'hi', role: 'User',
    });
    window.document.getElementById('msg-list').appendChild(row);
    row.querySelector('.btn-reply').click();
    expect(window.document.getElementById('msg-target').value).toBe('telegram:42');
  });

  it('消息行显示 Bot 列（identity），平台列仍显示 transport', () => {
    const row = window.renderMessageRow({
      timestamp: 1, bot_id: 'feishu_work', platform: 'feishu', chat_id: 'oc_x', text: 'hi', role: 'User',
    });
    const cells = row.querySelectorAll('td');
    // 时间 / Bot / 平台 / Chat / 角色 / 类型 / 文本 / 操作
    expect(cells.length).toBe(8);
    expect(cells[1].textContent).toBe('feishu_work');
    expect(cells[2].textContent).toContain('feishu');
  });
});

describe('Target 授权按 bot_id', () => {
  it('同平台两实例共享 chat 时分别出现（不按 platform:chat 合并）', async () => {
    const { targets } = await window.loadTargetCatalog('s1');
    const keys = targets.map(t => t.key);
    expect(keys).toEqual(['feishu_home:oc_shared', 'feishu_work:oc_shared']);
    // 只有 feishu_work 被标记为已授权
    expect(targets.find(t => t.botId === 'feishu_work').granted).toBe(true);
    expect(targets.find(t => t.botId === 'feishu_home').granted).toBe(false);
  });

  it('已授权表格渲染 Bot ID 列', () => {
    const html = window.renderTargetGrantRows(GRANTS);
    expect(html).toContain('feishu_work');
    expect(html).toContain('feishu');
  });

  it('提交授权时带 bot_id（服务端按路由身份落库）', () => {
    const { targets } = { targets: [{ key: 'feishu_home:oc_shared', botId: 'feishu_home', platform: 'feishu', chatId: 'oc_shared', actions: [], granted: false }] };
    const html = window.renderTargetPickerOptions(targets, { inputClass: 'x' });
    expect(html).toContain('data-bot-id="feishu_home"');
  });
});
