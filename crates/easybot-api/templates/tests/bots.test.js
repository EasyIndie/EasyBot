// Bots 页渲染纯函数单元测试（RFC-0002 阶段 6）
//
// 只加载 00-utils.js（escapeHtml 等）、01-icons.js（SVG 图标）与 23-bots.js 的纯函数部分：
// jsdom 的 window.eval 让 function 声明成为全局，便于断言 HTML 转义与状态映射。
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';

const utils = readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8');
const icons = readFileSync(fileURLToPath(new URL('../js/01-icons.js', import.meta.url)), 'utf8');
const bots = readFileSync(fileURLToPath(new URL('../js/23-bots.js', import.meta.url)), 'utf8');

beforeAll(() => {
  // 23-bots.js 末尾有 DOMContentLoaded 绑定与 document 引用：给一个最小 DOM
  const dom = new JSDOM('<!doctype html><html><body></body></html>', {
    runScripts: 'outside-only',
  });
  dom.window.eval(utils);
  dom.window.eval(icons);
  dom.window.eval(bots);
  for (const name of [
    'escapeHtml', 'statusBadgeClass', 'icon', 'platformHtml', 'botPlatformLabel',
    'renderBotsTable', 'parseBotsYaml', 'adapterStatusView', 'formatRelativeTime',
    'botsPagerState', 'suggestBotId',
  ]) {
    globalThis[name] = dom.window[name];
  }
});

describe('botPlatformLabel', () => {
  it('已知平台返回展示名（纯文本，供 <option> 用）', () => {
    expect(botPlatformLabel('telegram')).toBe('Telegram');
    expect(botPlatformLabel('wechat')).toBe('微信');
  });

  it('未知平台（插件）回退为原名', () => {
    expect(botPlatformLabel('my-adapter')).toBe('my-adapter');
  });
});

describe('platformHtml（表格里的平台列）', () => {
  it('已知平台输出内联 SVG + 名称', () => {
    const html = platformHtml('telegram');
    expect(html).toContain('<svg');
    expect(html).toContain('Telegram');
    expect(html).toContain('platform-cell');
  });

  it('未知平台用通用图标兜底，且名称被转义', () => {
    const html = platformHtml('<img src=x>');
    expect(html).toContain('<svg');
    expect(html).toContain('&lt;img src=x&gt;');
    expect(html).not.toContain('<img src=x>');
  });

  it('不再输出 emoji（跨平台渲染不一致）', () => {
    for (const p of ['telegram', 'discord', 'feishu', 'qq', 'wechat']) {
      expect(platformHtml(p)).not.toMatch(/[\u{1F300}-\u{1FAFF}\u2700-\u27BF]/u);
    }
  });
});

describe('botsPagerState（翻页区文案）', () => {
  it('首页：页码 1 / N，上一页禁用', () => {
    const st = botsPagerState(8, 0, 50, 8);
    expect(st.label).toBe('1 / 1');
    expect(st.range).toBe('第 1–8 条');
    expect(st.prevDisabled).toBe(true);
    expect(st.nextDisabled).toBe(true);
  });

  it('多页：末页禁用下一页', () => {
    const st = botsPagerState(120, 2, 50, 20);
    expect(st.pages).toBe(3);
    expect(st.label).toBe('3 / 3');
    expect(st.range).toBe('第 101–120 条');
    expect(st.prevDisabled).toBe(false);
    expect(st.nextDisabled).toBe(true);
  });

  it('空列表：显示 1 / 1 与「共 0 个实例」，两个按钮都禁用', () => {
    const st = botsPagerState(0, 0, 50, 0);
    expect(st.label).toBe('1 / 1');
    expect(st.range).toBe('共 0 个实例');
    expect(st.prevDisabled).toBe(true);
    expect(st.nextDisabled).toBe(true);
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
    expect(html).toContain('运行中');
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

  it('瞬态失败显示「重连中」，永久失败显示「失败」', () => {
    const transient = renderBotsTable([{ ...baseBot, state: 'Failed', connected: false }]);
    expect(transient).toContain('重连中');
    const permanent = renderBotsTable([{
      ...baseBot, state: 'Failed', connected: false, permanent_failure: true,
    }]);
    expect(permanent).toContain('失败');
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

describe('ensureBotPlatformOptions（新建 bot 的平台下拉）', () => {
  // 回归：下拉数据来自 /api/v1/bots/platforms（注册类型），
  // 0 个 bot 时必然为空 → 无法创建第一个 bot（死锁）。
  it('用 /adapters/types 填充下拉，0 实例时也有选项', async () => {
    const dom = new JSDOM(
      `<select id="bot-form-platform"></select>
       <select id="bots-platform-filter"><option value="">所有平台</option></select>
       <div id="bot-form-error"></div>`,
      { runScripts: 'outside-only' },
    );
    const w = dom.window;
    const calls = [];
    w.fetch = async (path) => {
      calls.push(path);
      if (path === '/api/v1/bots/platforms') {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({
            types: [
              { platform: 'telegram', display_name: 'Telegram', instances: 0 },
              { platform: 'wechat', display_name: '微信', instances: 0 },
            ],
            total: 2,
          }),
        };
      }
      throw new Error('unexpected path ' + path);
    };
    w.eval('var apiKey = "test-key";');
    // 最小 api() 桩：23-bots.js 依赖 10-core.js 的 api()
    w.eval('async function api(path, opts){ const r = await fetch(path, opts); const t = await r.text(); const d = t ? JSON.parse(t) : null; if (!r.ok) { const e = new Error((d && d.message) || r.statusText); e.status = r.status; throw e; } return d; }');
    w.eval(readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8'));
    w.eval(icons);
    w.eval(bots);

    await w.ensureBotPlatformOptions();

    expect(calls).toContain('/api/v1/bots/platforms');
    const select = w.document.getElementById('bot-form-platform');
    expect(Array.from(select.options).map(o => o.value)).toEqual(['telegram', 'wechat']);
    // 过滤栏也同步（保留「所有平台」占位项）
    const filter = w.document.getElementById('bots-platform-filter');
    expect(Array.from(filter.options).map(o => o.value)).toEqual(['', 'telegram', 'wechat']);
    expect(w.document.getElementById('bot-form-error').textContent).toBe('');
  });

  it('类型接口失败时给出可操作提示，而不是静默空下拉', async () => {
    const dom = new JSDOM(
      `<select id="bot-form-platform"></select><div id="bot-form-error"></div>`,
      { runScripts: 'outside-only' },
    );
    const w = dom.window;
    w.fetch = async () => ({ ok: false, status: 500, statusText: 'err', text: async () => '{"message":"boom"}' });
    w.eval('var apiKey = "test-key";');
    // 最小 api() 桩：23-bots.js 依赖 10-core.js 的 api()
    w.eval('async function api(path, opts){ const r = await fetch(path, opts); const t = await r.text(); const d = t ? JSON.parse(t) : null; if (!r.ok) { const e = new Error((d && d.message) || r.statusText); e.status = r.status; throw e; } return d; }');
    w.eval(readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8'));
    w.eval(icons);
    w.eval(bots);

    await w.ensureBotPlatformOptions();
    expect(w.document.getElementById('bot-form-error').textContent).toContain('无法获取已注册平台列表');
  });
});

describe('adapterStatusView（空闲不是故障）', () => {
  it('Connected + Healthy → 运行中（绿色）', () => {
    const v = adapterStatusView('Connected', true, 'Healthy', false, 0);
    expect(v.text).toBe('运行中');
    expect(v.cls).toBe('badge-green');
  });

  it('Connected + 未知 health（旧插件）也算正常', () => {
    expect(adapterStatusView('Connected', true, null, false, 0).text).toBe('运行中');
  });

  it('Connected + Degraded（有失败在重试）→ 重试中（黄色）', () => {
    const v = adapterStatusView('Connected', true, 'Degraded', false, 2);
    expect(v.text).toBe('重试中');
    expect(v.cls).toBe('badge-yellow');
    expect(v.title).toContain('已重试 2 次');
  });

  it('Connected + Down（任务无心跳）→ 异常（红色）', () => {
    const v = adapterStatusView('Connected', true, 'Down', false, 0);
    expect(v.text).toBe('异常');
    expect(v.cls).toBe('badge-red');
  });

  it('Failed + 非永久 → 重连中；永久 → 失败', () => {
    expect(adapterStatusView('Failed', false, null, false, 3).text).toBe('重连中');
    expect(adapterStatusView('Failed', false, null, true, 0).text).toBe('失败');
  });

  it('Stopped → 已停止（灰色）', () => {
    expect(adapterStatusView('Stopped', false, null, false, 0).cls).toBe('badge-gray');
  });
});

describe('formatRelativeTime（最近消息列）', () => {
  const now = Date.now();

  it('无记录显示 "-"', () => {
    expect(formatRelativeTime(null)).toBe('-');
    expect(formatRelativeTime(undefined)).toBe('-');
    expect(formatRelativeTime(0)).toBe('-');
  });

  it('分钟 / 小时 / 天', () => {
    expect(formatRelativeTime(now - 12 * 1000)).toBe('刚刚');
    expect(formatRelativeTime(now - 3 * 60 * 1000)).toBe('3 分钟前');
    expect(formatRelativeTime(now - 2 * 3600 * 1000)).toBe('2 小时前');
    expect(formatRelativeTime(now - 3 * 24 * 3600 * 1000)).toBe('3 天前');
  });

  it('未来时间（时钟偏差）显示「刚刚」而不是负数', () => {
    expect(formatRelativeTime(now + 5000)).toBe('刚刚');
  });

  it('Bots 表格包含「最近消息」列且渲染相对时间', () => {
    const html = renderBotsTable([{
      id: 'telegram-work', platform: 'telegram', state: 'Connected', enabled: true,
      connected: true, health: 'Healthy', token_configured: true,
      data_dir: '/tmp/telegram-work', tags: [],
      last_message_at: Date.now() - 3 * 60 * 1000,
    }]);
    expect(html).toContain('最近消息');
    expect(html).toContain('3 分钟前');
  });
});
