// Target 授权：复制 Target ID 按钮 + 轮换保留授权的界面约定
//
// 背景（用户报告）：
//   「APIKey 轮换后对应的授权丢失了」—— 后端其实一直按 **subject** 保存授权，
//   轮换出来的新 Key 共享同一个 subject_id，所以授权不会丢（core/api 都有回归测试）。
//   真正麻烦的是「重新配置」：用户要自己把 bot_id 和 chat_id 拼成 `bot:chat`。
//   因此授权列表每行加一个「复制 Target」按钮，复制值与 `/messages/send` 的
//   `target` 字段完全一致。

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const read = name => readFileSync(fileURLToPath(new URL(name, import.meta.url)), 'utf8');
const core = read('../js/10-core.js');
const apikeys = read('../js/28-apikeys.js');
const sessions = read('../js/25-sessions.js');

describe('Target 授权：复制 Target ID', () => {
  it('提供通用 copyWithFeedback()，并在不支持剪贴板时给出提示', () => {
    expect(core).toContain('function copyWithFeedback');
    expect(core).toContain("navigator.clipboard?.writeText");
    expect(core).toContain('复制失败，请手动选择文本');
  });

  it('Target 标识由共用模块拼出（04-targets.js 的 targetIdOf）', () => {
    const targets = read('../js/04-targets.js');
    expect(targets).toContain('function targetIdOf');
    expect(targets).toMatch(/TARGET_SEPARATOR\}\$\{chatId\}/);
    // 页面里不再各写一遍拼接
    expect(apikeys).toContain('return targetIdOf(grant)');
    expect(apikeys).not.toMatch(/grantBotId\(grant\)\}:\$/);
  });

  it('授权行渲染出「复制 Target」按钮，且复制值来自 data-target', () => {
    const rows = apikeys.slice(apikeys.indexOf('function renderTargetGrantRows'));
    expect(rows.slice(0, 1200)).toContain('target-grant-copy');
    expect(rows.slice(0, 1200)).toContain('data-target=');
    expect(rows.slice(0, 1200)).toContain('复制 Target');
  });

  it('复制按钮绑定到 copyWithFeedback（点击后给「已复制」反馈）', () => {
    const bind = apikeys.slice(apikeys.indexOf('function bindTargetGrantDeleteButtons'));
    expect(bind.slice(0, 600)).toContain("'.target-grant-copy'");
    expect(bind.slice(0, 600)).toContain('copyWithFeedback(button, button.dataset.target)');
  });

  it('会话页的复制也复用同一个 helper（避免两套反馈实现）', () => {
    const copyKey = sessions.slice(sessions.indexOf('function copyKey'));
    expect(copyKey.slice(0, 200)).toContain('copyWithFeedback(el, key)');
  });

  it('弹窗文案说明授权属于 subject、并提示可用复制按钮', () => {
    expect(apikeys).toContain('不属于 API Key；轮换 Key 不会改变这些授权');
    expect(apikeys).toContain('「复制 Target」');
  });
});
