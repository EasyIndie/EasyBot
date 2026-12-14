// Bots 页渲染纯函数单元测试（RFC-0002 阶段 6）
//
// 只加载 00-utils.js（escapeHtml 等）、01-icons.js（SVG 图标）与 23-bots.js 的纯函数部分：
// jsdom 的 window.eval 让 function 声明成为全局，便于断言 HTML 转义与状态映射。
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const utils = readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8');
const icons = readFileSync(fileURLToPath(new URL('../js/01-icons.js', import.meta.url)), 'utf8');
const ui = readFileSync(fileURLToPath(new URL('../js/02-ui.js', import.meta.url)), 'utf8');
const platformSelect = readFileSync(fileURLToPath(new URL('../js/03-platform-select.js', import.meta.url)), 'utf8');
const bots = readFileSync(fileURLToPath(new URL('../js/23-bots.js', import.meta.url)), 'utf8');

beforeAll(() => {
  // 23-bots.js 末尾有 DOMContentLoaded 绑定与 document 引用：给一个最小 DOM
  const dom = new JSDOM('<!doctype html><html><body></body></html>', {
    runScripts: 'outside-only',
  });
  dom.window.eval(i18nRuntime);
  dom.window.eval(utils);
  dom.window.eval(icons);
  dom.window.eval(ui);
  dom.window.eval(platformSelect);
  dom.window.eval(bots);
  for (const name of [
    'escapeHtml', 'statusBadgeClass', 'icon', 'platformHtml', 'botPlatformLabel',
    'botPlatformOptionLabel', 'botCredentialSpec', 'uiButton', 'BOT_CREDENTIAL_SPECS',
    'renderBotsTable', 'parseBotsYaml', 'adapterStatusView', 'formatRelativeTime',
    'botsPagerState', 'suggestBotId', 'renderBotCredentialFields',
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

describe('botPlatformOptionLabel（下拉不再「平台 · 平台」）', () => {
  it('注册表 display_name 与平台名重复时只显示一个', () => {
    expect(botPlatformOptionLabel('telegram', 'Telegram')).toBe('Telegram');
    expect(botPlatformOptionLabel('discord', 'Discord')).toBe('Discord');
    expect(botPlatformOptionLabel('qq', 'QQ')).toBe('QQ');
  });

  it('display_name 只是包含关系时也去重（微信 / 个人微信）', () => {
    expect(botPlatformOptionLabel('wechat', '个人微信')).toBe('微信');
    expect(botPlatformOptionLabel('feishu', '飞书')).toBe('飞书');
  });

  it('真正补充信息时才用括号', () => {
    expect(botPlatformOptionLabel('feishu', 'Feishu / Lark')).toBe('飞书（Feishu / Lark）');
    // 只是名字的长形式（包含关系）不重复展示
    expect(botPlatformOptionLabel('feishu', '飞书开放平台')).toBe('飞书');
  });

  it('没有 display_name 时退回平台名', () => {
    expect(botPlatformOptionLabel('telegram', '')).toBe('Telegram');
    expect(botPlatformOptionLabel('telegram', undefined)).toBe('Telegram');
  });
});

describe('botCredentialSpec（凭据形态）', () => {
  it('Telegram / Discord 只要一个 token', () => {
    for (const p of ['telegram', 'discord']) {
      const spec = botCredentialSpec(p);
      expect(spec.appId).toBe(false);
      expect(spec.noCredentials).toBeUndefined();
      expect(spec.tokenLabel).toMatch(/Token/);
    }
  });

  it('飞书 / QQ 需要 App ID + App Secret', () => {
    for (const p of ['feishu', 'qq']) {
      const spec = botCredentialSpec(p);
      expect(spec.appId).toBe(true);
      expect(spec.appIdLabel).toBe('App ID');
      expect(spec.tokenLabel).toBe('App Secret');
    }
  });

  it('微信不需要填凭据（扫码登录）', () => {
    expect(botCredentialSpec('wechat').noCredentials).toBe(true);
  });

  it('未知插件平台退回通用 token 说明', () => {
    const spec = botCredentialSpec('my-adapter');
    expect(spec.appId).toBe(false);
    expect(spec.tokenLabel).toBe('Token');
  });

  it('每个内置平台都有填写位置说明（用户不该靠猜）', () => {
    for (const p of ['telegram', 'discord', 'feishu', 'qq', 'wechat']) {
      expect(botCredentialSpec(p).hint).toBeTruthy();
    }
  });
});

describe('uiButton（图标与文字间距统一）', () => {
  it('产出 btn + 图标 + 文字，且带 data 属性', () => {
    const html = uiButton({ label: '保存', icon: 'check', variant: 'primary', dataset: { action: 'save' } });
    expect(html).toContain('class="btn btn-primary"');
    expect(html).toContain('<svg');
    expect(html).toContain('data-action="save"');
    expect(html).toContain('保存');
  });

  it('没有图标时不插入空 svg', () => {
    expect(uiButton({ label: '取消' })).not.toContain('<svg');
  });

  it('disabled / title 透传到属性', () => {
    const html = uiButton({ label: '启动', disabled: true, title: '不可用' });
    expect(html).toContain('disabled');
    expect(html).toContain('title="不可用"');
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

  it('渲染 id / 平台 / 状态 / 操作按钮', () => {
    const html = renderBotsTable([baseBot]);
    expect(html).toContain('telegram-work');
    expect(html).toContain('Telegram');
    expect(html).toContain('运行中');
    // 已连接 → 只给「停止」（不再同时摆一个灰掉的「启动」）
    expect(html).toContain('data-action="stop"');
    expect(html).not.toContain('data-action="start"');
    expect(html).toContain('data-action="repair"');
    expect(html).toContain('data-action="delete"');
    expect(html).toContain('修复');
  });

  it('未连接的 bot 给「启动」', () => {
    const html = renderBotsTable([{ ...baseBot, connected: false, state: 'Stopped' }]);
    expect(html).toContain('data-action="start"');
    expect(html).not.toContain('data-action="stop"');
  });

  it('缺凭据的 bot 提示「缺凭据」', () => {
    expect(renderBotsTable([{ ...baseBot, token_configured: false }])).toContain('缺凭据');
  });

  it('微信：未连接提示「待扫码登录」，已连接提示「已扫码登录」', () => {
    const pending = renderBotsTable([{
      ...baseBot, platform: 'wechat', token_configured: false, connected: false, state: 'Connecting',
    }]);
    expect(pending).toContain('待扫码登录');
    expect(pending).not.toContain('缺凭据');

    const connected = renderBotsTable([{
      ...baseBot, platform: 'wechat', token_configured: false,
    }]);
    expect(connected).toContain('已扫码登录');
    expect(connected).not.toContain('待扫码登录');
  });

  it('空态给出「新建 / 批量导入」入口', () => {
    const html = renderBotsTable([]);
    expect(html).toContain('data-action="new-bot"');
    expect(html).toContain('data-action="import-bot"');
  });

  it('凭据只显示来源，不渲染明文', () => {
    // 徽章按来源区分（托管/文件/环境变量/配置内），但绝不出现密钥值
    const html = renderBotsTable([{ ...baseBot, token: 'SECRET-TOKEN-XYZ', token_source: 'managed' }]);
    expect(html).not.toContain('SECRET-TOKEN-XYZ');
    expect(html).toContain('凭据·托管');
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
    w.eval(i18nRuntime);
    w.eval('var apiKey = "test-key";');
    // 最小 api() 桩：23-bots.js 依赖 10-core.js 的 api()
    w.eval('async function api(path, opts){ const r = await fetch(path, opts); const t = await r.text(); const d = t ? JSON.parse(t) : null; if (!r.ok) { const e = new Error((d && d.message) || r.statusText); e.status = r.status; throw e; } return d; }');
    w.eval(readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8'));
    w.eval(icons);
    w.eval(ui);
    w.eval(platformSelect);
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
    w.eval(i18nRuntime);
    w.eval('var apiKey = "test-key";');
    // 最小 api() 桩：23-bots.js 依赖 10-core.js 的 api()
    w.eval('async function api(path, opts){ const r = await fetch(path, opts); const t = await r.text(); const d = t ? JSON.parse(t) : null; if (!r.ok) { const e = new Error((d && d.message) || r.statusText); e.status = r.status; throw e; } return d; }');
    w.eval(readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8'));
    w.eval(icons);
    w.eval(ui);
    w.eval(platformSelect);
    w.eval(bots);

    await w.ensureBotPlatformOptions();
    expect(w.document.getElementById('bot-form-error').textContent).toContain('无法获取已注册平台列表');
  });
});

describe('renderBotCredentialFields（按平台切换凭据字段）', () => {
  // 弹窗里与凭据相关的节点（与 admin_layout.html 的结构一致）
  const CREDENTIAL_DOM = `
    <div id="bot-form-credential-title">凭据</div>
    <div id="bot-form-app-id-group"><label id="bot-form-app-id-label">App ID</label>
      <input id="bot-form-app-id"></div>
    <div id="bot-form-token-group"><label id="bot-form-token-label">Bot Token</label>
      <input id="bot-form-token">
      <div id="bot-form-clear-token-row"><input type="checkbox" id="bot-form-clear-token"></div>
    </div>
    <p id="bot-form-credential-hint"></p>
    <div id="bot-form-credential-note"></div>`;

  function withDom(fn) {
    const dom = new JSDOM(`<!doctype html><html><body>${CREDENTIAL_DOM}</body></html>`, {
      runScripts: 'outside-only',
    });
    const w = dom.window;
    w.eval(i18nRuntime);
    w.eval(utils);
    w.eval(icons);
    w.eval(ui);
    w.eval(bots);
    fn(w);
    dom.window.close();
  }

  it('Telegram：只显示 Bot Token', () => {
    withDom((w) => {
      w.renderBotCredentialFields('telegram', null);
      const d = w.document;
      expect(d.getElementById('bot-form-token-group').style.display).toBe('');
      expect(d.getElementById('bot-form-app-id-group').style.display).toBe('none');
      expect(d.getElementById('bot-form-token-label').textContent).toBe('Bot Token');
      expect(d.getElementById('bot-form-credential-hint').textContent).toContain('BotFather');
    });
  });

  it('飞书：App ID + App Secret 都显示', () => {
    withDom((w) => {
      w.renderBotCredentialFields('feishu', null);
      const d = w.document;
      expect(d.getElementById('bot-form-app-id-group').style.display).toBe('');
      expect(d.getElementById('bot-form-token-label').textContent).toBe('App Secret');
      expect(d.getElementById('bot-form-app-id-label').textContent).toBe('App ID');
      expect(d.getElementById('bot-form-credential-hint').textContent).toContain('开放平台');
    });
  });

  it('QQ：字段与飞书同构，但说明指向 QQ 开放平台', () => {
    withDom((w) => {
      w.renderBotCredentialFields('qq', null);
      const d = w.document;
      expect(d.getElementById('bot-form-app-id-group').style.display).toBe('');
      expect(d.getElementById('bot-form-token-label').textContent).toBe('App Secret');
      expect(d.getElementById('bot-form-credential-hint').textContent).toContain('QQ 开放平台');
    });
  });

  it('微信：不用填凭据，改为提示扫码登录', () => {
    withDom((w) => {
      w.renderBotCredentialFields('wechat', null);
      const d = w.document;
      expect(d.getElementById('bot-form-token-group').style.display).toBe('none');
      expect(d.getElementById('bot-form-app-id-group').style.display).toBe('none');
      expect(d.getElementById('bot-form-credential-note').innerHTML).toContain('二维码');
    });
  });

  it('编辑已配置凭据的 bot：占位符说明「留空保持不变」，并给出清除选项', () => {
    withDom((w) => {
      w.renderBotCredentialFields('telegram', { token_configured: true, app_id: null });
      const d = w.document;
      expect(d.getElementById('bot-form-token').placeholder).toContain('留空表示保持不变');
      expect(d.getElementById('bot-form-clear-token-row').style.display).toBe('');
    });
  });

  it('新建时不显示「清除已保存的凭据」', () => {
    withDom((w) => {
      w.renderBotCredentialFields('telegram', null);
      expect(w.document.getElementById('bot-form-clear-token-row').style.display).toBe('none');
    });
  });

  it('编辑回填 App ID（飞书/QQ 不需要重新填标识）', () => {
    withDom((w) => {
      w.renderBotCredentialFields('qq', { token_configured: true, app_id: '102345678' });
      expect(w.document.getElementById('bot-form-app-id').value).toBe('102345678');
    });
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
