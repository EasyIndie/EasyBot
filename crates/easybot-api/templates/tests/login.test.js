// 登录表单状态回归测试
//
// 背景：登录提交时按钮被置为 disabled + 「登录中…」，成功分支不复位 →
// 之后回到登录页（退出登录 / 改密码后强制重登 / 会话过期）时按钮点不动，
// 用户必须刷新页面才能用新密码登录。
import { describe, it, expect, beforeAll, beforeEach } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const load = name => readFileSync(fileURLToPath(new URL(`../js/${name}`, import.meta.url)), 'utf8');

let window;

beforeAll(() => {
  const dom = new JSDOM(`<!doctype html><html><body>
    <div id="login-overlay" style="display:none">
      <form id="login-form">
        <input type="password" id="login-password">
        <button type="submit" id="login-btn">登录</button>
      </form>
      <p id="login-error" class="login-error-msg"></p>
    </div>
    <button id="logout-btn" style="display:none"></button>
    <!-- 10-core.js 末尾会绑定的模态框容器 -->
    <div id="detail-modal"></div>
  </body></html>`, { runScripts: 'outside-only', url: 'http://localhost/admin' });

  window = dom.window;
  // 10-core.js 的 showLogin 依赖这些模块级函数
  window.eval(i18nRuntime);
  window.eval('function disconnectWebSocket() {} function stopLogPolling() {}');
  window.eval(load('10-core.js'));
});

beforeEach(() => {
  window.document.getElementById('login-overlay').style.display = 'none';
});

describe('showLogin 复位登录表单', () => {
  it('按钮停在「登录中…（disabled）」时，showLogin 后必须恢复可点击', () => {
    const btn = window.document.getElementById('login-btn');
    // 模拟「登录成功后残留」的状态
    btn.disabled = true;
    btn.textContent = '登录中...';

    window.showLogin();

    expect(btn.disabled, '登录按钮必须重新可点').toBe(false);
    expect(btn.textContent).toBe('登录');
    expect(window.document.getElementById('login-overlay').style.display).toBe('flex');
  });

  it('清空密码输入与错误提示（避免残留上一次的密码/报错）', () => {
    const input = window.document.getElementById('login-password');
    const err = window.document.getElementById('login-error');
    input.value = 'old-password';
    err.textContent = '登录失败：密码错误';
    err.style.display = 'block';

    window.resetLoginForm();

    expect(input.value).toBe('');
    expect(err.textContent).toBe('');
    expect(err.style.display).toBe('none');
    expect(err.className).toBe('login-error-msg');
  });

  it('登录框已显示时不打断输入（重复 401 不清空已输入的密码）', () => {
    const overlay = window.document.getElementById('login-overlay');
    const input = window.document.getElementById('login-password');
    overlay.style.display = 'flex';
    input.value = 'typing...';

    window.showLogin(); // 轮询 401 触发的重复调用

    expect(input.value, '正在输入的内容不应被清空').toBe('typing...');
  });
});
