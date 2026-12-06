// macOS Chrome「中文输入法整体失效」的守卫
//
// 现象（用户报告，与 EasyIndie/EasyInputMethod 的 HANDOFF 记录一致）：
//   打开 EasyBot 页面后，macOS 上所有第三方输入法失效；关掉该标签页立刻恢复。
// 根因：macOS 的 Secure Event Input（SEI）被 Chrome 持有时会系统级禁用第三方输入法，
//   `ioreg` 里 `kCGSSessionSecureInputPID` 指向 Google Chrome。Chrome 在**密码框获得焦点**
//   时启用 SEI；元素被隐藏（display:none 的浮层/弹窗）但未触发 blur 时，它可能长期不释放。
//
// 因此本页面的约定：所有 type=password 输入在「不再需要」时都必须被显式 blur。

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const read = name => readFileSync(fileURLToPath(new URL(name, import.meta.url)), 'utf8');
const core = read('../js/10-core.js');
const tail = read('../js/30-tail.js');
const bots = read('../js/23-bots.js');
const layout = read('../admin_layout.html');

describe('Secure Event Input（macOS 输入法）', () => {
  it('提供 releaseSecureEventInput() 且只在密码框上生效（不打断普通输入）', () => {
    expect(core).toContain('function releaseSecureEventInput');
    // 普通 input 直接返回，避免误伤用户正在编辑的文本框
    expect(core).toMatch(/active\.type !== 'password'\)\s*return;/);
  });

  it('页面切到后台 / 窗口失焦时释放焦点', () => {
    expect(core).toContain("document.addEventListener('visibilitychange'");
    expect(core).toContain('window.addEventListener(\'blur\', releaseSecureEventInput)');
  });

  it('登录成功、登出、改密码弹窗、bot 弹窗关闭时都释放', () => {
    const enterAdmin = tail.slice(tail.indexOf('function enterAdmin'), tail.indexOf('function initAuth'));
    expect(enterAdmin).toContain('releaseSecureEventInput()');
    const logout = tail.slice(tail.indexOf("getElementById('logout-btn').addEventListener"));
    expect(logout.slice(0, 500)).toContain('releaseSecureEventInput()');
    const closePw = tail.slice(tail.indexOf('function closeAdminPasswordModal'));
    expect(closePw.slice(0, 600)).toContain('releaseSecureEventInput()');
    const closeBot = bots.slice(bots.indexOf('function closeBotModal'));
    expect(closeBot.slice(0, 500)).toContain('releaseSecureEventInput()');
  });

  it('页面加载时不自动聚焦登录密码框（避免一进场就持有 SEI）', () => {
    // 登录框不能带 autofocus；也不允许在初始化路径里 focus 它
    expect(layout).not.toMatch(/id="login-password"[^>]*autofocus/);
    expect(core).not.toContain("getElementById('login-password').focus()");
    expect(tail).not.toContain("getElementById('login-password').focus()");
  });

  it('登录成功后清空密码框内容', () => {
    const enterAdmin = tail.slice(tail.indexOf('function enterAdmin'), tail.indexOf('function initAuth'));
    expect(enterAdmin).toMatch(/login-password'\);\s*\n\s*if \(passwordInput\) passwordInput\.value = '';/);
  });
});
