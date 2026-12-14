// 复制按钮在**非安全上下文**（局域网 http://192.168.x.x）下也必须可用
//
// 用户实测：macOS Chrome 通过 `http://192.168.0.33:18080` 打开管理后台，
// 点「复制 Target」提示「当前浏览器不支持剪贴板」。
//
// 原因：Clipboard API（`navigator.clipboard`）只在安全上下文（HTTPS / localhost）存在。
// 修法：统一 `copyTextToClipboard()` —— 优先异步 API，否则回退
// `document.execCommand('copy')`（非安全上下文仍可用），两条都失败才提示手动选择。

import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const JS_DIR = fileURLToPath(new URL('../js/', import.meta.url));
const read = name => readFileSync(JS_DIR + name, 'utf8');
const core = read('10-core.js');

// 10-core.js 顶层会碰这些元素（登录浮层 / 退出按钮 / toast 容器…），
// eval 前必须给全，否则 jsdom 直接抛错。
const CORE_DOM = `<!doctype html><html><body>
  <div id="login-overlay"><div id="login-error"></div></div>
  <input id="login-password"><button id="login-btn"></button>
  <button id="logout-btn"></button><div id="toast-container"></div>
  <div id="detail-modal"><span id="modal-title"></span><pre id="modal-body"></pre></div>
  <input id="msg-target"><textarea id="msg-text"></textarea>
</body></html>`;


describe('复制：非安全上下文兼容', () => {
  it('提供统一入口 copyTextToClipboard / legacyCopyText', () => {
    expect(core).toContain('function copyTextToClipboard');
    expect(core).toContain('function legacyCopyText');
    // 只在安全上下文用异步 API，否则直接走兼容路径
    expect(core).toContain('navigator.clipboard?.writeText && window.isSecureContext');
  });

  it('异步 API 失败时回退到 execCommand（权限被拒也能复制）', () => {
    expect(core).toMatch(/writeText\(value\)\.catch\(\(\) => legacyCopyText\(value\)\)/);
  });

  it('页面里没有其它地方直接调 navigator.clipboard（避免各写一套）', () => {
    const offenders = [];
    for (const name of readdirSync(JS_DIR).filter(f => f.endsWith('.js'))) {
      if (name === '10-core.js') continue;
      if (read(name).includes('navigator.clipboard')) offenders.push(name);
    }
    expect(offenders).toEqual([]);
  });

  it('非安全上下文：navigator.clipboard 缺失时仍能复制（走 execCommand）', async () => {
    const dom = new JSDOM(CORE_DOM, {
      runScripts: 'outside-only',
      url: 'http://192.168.0.33:18080/admin',
    });
    const w = dom.window;
    // 模拟局域网 HTTP：没有 Clipboard API，isSecureContext=false
    delete w.navigator.clipboard;
    w.isSecureContext = false;
    const copied = [];
    w.document.execCommand = command => {
      if (command !== 'copy') return false;
      // 兼容路径会把文本放进临时 textarea 再 select + copy
      const areas = [...w.document.querySelectorAll('textarea')];
      const area = areas[areas.length - 1];
      copied.push(area ? area.value : undefined);
      return true;
    };
    let toast = null;
    w.showToast = (message, kind) => { toast = { message, kind }; };

    w.eval(i18nRuntime);

    w.eval(read('00-utils.js'));
    w.eval(read('01-icons.js'));
    w.eval(core);

    await w.copyTextToClipboard('discord-test1:1234');
    expect(copied).toEqual(['discord-test1:1234']);
    expect(toast).toBeNull();

    // 复制失败时给出明确提示（不再说「浏览器不支持」）
    w.document.execCommand = () => false;
    let failed = false;
    await w.copyTextToClipboard('x').catch(() => { failed = true; });
    expect(failed).toBe(true);
  });

  it('安全上下文：优先用异步 Clipboard API', async () => {
    const dom = new JSDOM(CORE_DOM, {
      runScripts: 'outside-only',
      url: 'http://localhost/admin',
    });
    const w = dom.window;
    const written = [];
    w.isSecureContext = true;
    w.navigator.clipboard = { writeText: async value => { written.push(value); } };
    w.eval(i18nRuntime);
    w.eval(read('00-utils.js'));
    w.eval(read('01-icons.js'));
    w.eval(core);

    await w.copyTextToClipboard('bot:chat');
    expect(written).toEqual(['bot:chat']);
  });
});

describe('复制按钮文案', () => {
  it('失败提示不再误导为「浏览器不支持剪贴板」', () => {
    expect(core).not.toContain('当前浏览器不支持剪贴板');
    expect(core).toContain('复制失败，请手动选择文本');
  });
});
