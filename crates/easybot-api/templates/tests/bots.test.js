// Bots 页渲染纯函数单元测试（RFC-0002 阶段 6）
//
// 只加载 00-utils.js（escapeHtml 等）与 23-bots.js 的纯函数部分：
// jsdom 的 window.eval 让 function 声明成为全局，便于断言 HTML 转义与状态映射。
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';

const utils = readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8');
const bots = readFileSync(fileURLToPath(new URL('../js/23-bots.js', import.meta.url)), 'utf8');

beforeAll(() => {
  // 23-bots.js 末尾有 DOMContentLoaded 绑定与 document 引用：给一个最小 DOM
  const dom = new JSDOM('<!doctype html><html><body></body></html>', {
    runScripts: 'outside-only',
  });
  dom.window.eval(utils);
  dom.window.eval(bots);
  for (const name of [
    'escapeHtml', 'statusBadgeClass',
    'botPlatformLabel', 'renderBotsTable', 'parseBotsYaml',
  ]) {
    globalThis[name] = dom.window[name];
  }
});

describe('botPlatformLabel', () => {
  it('已知平台带图标', () => {
    expect(botPlatformLabel('telegram')).toContain('Telegram');
    expect(botPlatformLabel('wechat')).toContain('微信');
  });

  it('未知平台（插件）回退为原名', () => {
    expect(botPlatformLabel('my-adapter')).toContain('my-adapter');
  });
});

describe('renderBotsTable', () => {
  const baseBot = {
    id: 'telegram-work',
    platform: 'telegram',
    enabled: true,
    token_configured: true,
    data_dir: '/tmp/bots/telegram-work',
    tags: [],
    state: 'Connected',
    connected: true,
    health: 'Healthy',
    last_error: null,
    permanent_failure: false,
    retry_attempt: 0,
    next_retry_in_ms: null,
  };

  it('空列表给出引导文案', () => {
    expect(renderBotsTable([])).toContain('还没有 bot');
  });

  it('渲染 id / 平台 / 状态 / 启停按钮', () => {
    const html = renderBotsTable([baseBot]);
    expect(html).toContain('telegram-work');
    expect(html).toContain('Telegram');
    expect(html).toContain('Connected');
    expect(html).toContain('data-action="start"');
    expect(html).toContain('data-action="stop"');
    expect(html).toContain('data-action="delete"');
  });

  it('凭据只显示“已配置”，不渲染明文', () => {
    const html = renderBotsTable([{ ...baseBot, token: 'SECRET-TOKEN-XYZ' }]);
    expect(html).not.toContain('SECRET-TOKEN-XYZ');
    expect(html).toContain('凭据已配置');
  });

  it('对 id 与错误文本做 HTML 转义（XSS 防护）', () => {
    const html = renderBotsTable([{
      ...baseBot,
      id: '<img src=x onerror=alert(1)>',
      last_error: '<script>alert(1)</script>',
    }]);
    expect(html).not.toContain('<img src=x');
    expect(html).not.toContain('<script>alert(1)</script>');
    expect(html).toContain('&lt;img');
  });

  it('瞬态失败显示“自动重连中”，永久失败保持 Failed', () => {
    const transient = renderBotsTable([{ ...baseBot, state: 'Failed', connected: false }]);
    expect(transient).toContain('自动重连中');
    const permanent = renderBotsTable([{
      ...baseBot, state: 'Failed', connected: false, permanent_failure: true,
    }]);
    expect(permanent).toContain('Failed');
  });
});

describe('parseBotsYaml（批量导入）', () => {
  beforeAll(() => {
    expect(typeof globalThis.parseBotsYaml).toBe('function');
  });

  it('解析 bots: 列表', () => {
    const bots = globalThis.parseBotsYaml(`
version: 1
bots:
  - id: telegram-work
    platform: telegram
    token: \${TELEGRAM_WORK_TOKEN}
  - id: wechat
    platform: wechat
    enabled: false
`);
    expect(bots).toHaveLength(2);
    expect(bots[0]).toMatchObject({
      id: 'telegram-work',
      platform: 'telegram',
      token: '${TELEGRAM_WORK_TOKEN}',
    });
    expect(bots[1].enabled).toBe(false);
  });

  it('忽略注释与空行，支持带引号的值', () => {
    const bots = globalThis.parseBotsYaml(`
# 注释
bots:
  - id: "qq"
    platform: 'qq'
    baseUrl: "https://api.example.com"
`);
    expect(bots).toHaveLength(1);
    expect(bots[0].id).toBe('qq');
    expect(bots[0].baseUrl).toBe('https://api.example.com');
  });

  it('无 bots: 包装的裸数组也能解析', () => {
    const bots = globalThis.parseBotsYaml(`
- id: a
  platform: telegram
- id: b
  platform: discord
`);
    expect(bots.map(b => b.id)).toEqual(['a', 'b']);
  });
});
