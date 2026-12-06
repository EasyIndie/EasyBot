// 管理会话跨标签页 + API 文档页铺满宽度（防回归）
//
// 曾经的问题：
//   1) 管理会话只在标签页内存里 → 从文档页点「管理后台」要重新输密码；
//   2) API 文档页写死 `max-width: 1080px`，宽屏下右侧一大片空白。

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const read = name => readFileSync(fileURLToPath(new URL(name, import.meta.url)), 'utf8');
const tail = read('../js/30-tail.js');
const core = read('../js/10-core.js');
const css = read('../css/admin.css');
const adminRs = readFileSync(
  fileURLToPath(new URL('../../src/routes/admin.rs', import.meta.url)),
  'utf8',
);

describe('管理会话跨标签页（Cookie 换 key）', () => {
  it('前端启动时先用 /admin/session 恢复会话，再退回登录框', () => {
    expect(tail).toContain('async function restoreSessionFromCookie');
    expect(tail).toContain("fetch('/admin/session'");
    expect(tail).toContain('credentials: \'same-origin\'');
    // initAuth 里在没有内存 key 时先尝试恢复
    const initAuth = tail.slice(tail.indexOf('function initAuth'));
    expect(initAuth.slice(0, 900)).toContain('restoreSessionFromCookie');
  });

  it('登录成功后走统一的 enterAdmin（不再各写一遍显示逻辑）', () => {
    expect(tail).toContain('function enterAdmin');
    const login = tail.slice(tail.indexOf("login-form').addEventListener"));
    expect(login.slice(0, 1200)).toContain('enterAdmin()');
  });

  it('服务端提供 GET /admin/session，且 Cookie 是 HttpOnly + SameSite=Strict', () => {
    expect(adminRs).toContain('pub async fn admin_session');
    expect(adminRs).toContain('HttpOnly');
    expect(adminRs).toContain('SameSite=Strict');
    expect(adminRs).toContain('ADMIN_SESSION_TTL_SECS');
  });

  it('登出会清除 Cookie', () => {
    const logout = adminRs.slice(adminRs.indexOf('pub async fn admin_logout'));
    expect(logout).toContain('SET_COOKIE');
    expect(logout).toContain('admin_session_cookie("", None');
  });

  it('登录响应仍然返回 key（前端用它做 Bearer）', () => {
    expect(adminRs).toContain('LoginResponse { key }');
  });
});

describe('API 文档页宽度', () => {
  it('不再写死 1080px 上限', () => {
    expect(css).not.toMatch(/\.swagger-page\s*\{[^}]*max-width:\s*1080px/);
    expect(css).toMatch(/\.swagger-page\s*\{[^}]*max-width:\s*none/);
  });
});

describe('会话键只在内存（安全前提）', () => {
  it('不把管理 key 写进 localStorage/sessionStorage', () => {
    expect(core).not.toMatch(/localStorage\.setItem\(\s*['"]easybot_api_key/);
    expect(core).not.toMatch(/sessionStorage\.setItem\(\s*['"]easybot_api_key/);
    // setKey 只写内存变量
    expect(core).toMatch(/function setKey\(k\)\s*\{\s*apiKey\s*=\s*k;/);
  });
});
