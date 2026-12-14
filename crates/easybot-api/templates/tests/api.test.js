// api() 的请求体编码测试（回归：双重 JSON 编码会让创建/编辑全部 400）
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const core = readFileSync(fileURLToPath(new URL('../js/10-core.js', import.meta.url)), 'utf8');

let window;
const sent = [];

beforeAll(() => {
  // 10-core.js 顶层会绑定若干 DOM 事件，给最小骨架
  const dom = new JSDOM(`<!doctype html><html><body>
    <div id="login-overlay"></div>
    <div id="logout-btn"></div>
    <input id="login-password">
    <div id="login-error"></div>
    <div id="tabs-bar"></div>
    <div id="detail-modal"></div>
    <div id="modal-title"></div>
    <pre id="modal-body"></pre>
  </body></html>`, { runScripts: 'outside-only' });

  window = dom.window;
  window.fetch = async (_path, opts) => {
    sent.push(opts?.body);
    return { status: 200, ok: true, text: async () => '{"ok":true}' };
  };
  // 10-core.js 依赖的浏览器全局
  window.eval(i18nRuntime);
  window.eval('var apiKey = "test-key";');
  window.eval('function disconnectWebSocket() {} function stopLogPolling() {}');
  window.eval(core);
});

describe('api() 请求体', () => {
  it('对象只序列化一次', async () => {
    sent.length = 0;
    await window.api('/api/v1/bots', { method: 'POST', body: { id: 'wechat', platform: 'wechat' } });
    expect(sent[0]).toBe('{"id":"wechat","platform":"wechat"}');
    expect(JSON.parse(sent[0])).toEqual({ id: 'wechat', platform: 'wechat' });
  });

  it('已序列化的字符串不再二次编码（回归）', async () => {
    sent.length = 0;
    const raw = JSON.stringify({ id: 'wechat', platform: 'wechat', enabled: true });
    await window.api('/api/v1/bots', { method: 'POST', body: raw });
    expect(sent[0]).toBe(raw);
    // 二次编码会变成 "\"{\\\"id\\\"...\"" —— 服务端报 invalid type: string
    expect(sent[0].startsWith('"{')).toBe(false);
  });

  it('无 body 时不发 body', async () => {
    sent.length = 0;
    await window.api('/api/v1/bots');
    expect(sent[0]).toBeUndefined();
  });
});
