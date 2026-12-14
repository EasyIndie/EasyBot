// 凭据来源徽章：界面必须能区分「托管 / 自己的文件 / 环境变量 / 配置内」，
// 否则用户不知道密钥存哪、换凭据会改到哪个文件。
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const load = name => readFileSync(fileURLToPath(new URL(`../js/${name}`, import.meta.url)), 'utf8');

let window;

beforeAll(() => {
  const dom = new JSDOM(`<!doctype html><html><body><div id="toast-container"></div><div id="detail-modal"></div></body></html>`, {
    runScripts: 'outside-only', url: 'http://localhost/admin',
  });
  window = dom.window;
  window.eval(i18nRuntime);
  window.eval('var apiKey = "k";');
  window.eval('function disconnectWebSocket() {} function stopLogPolling() {}');
  for (const file of ['00-utils.js', '01-icons.js', '02-ui.js', '04-targets.js', '10-core.js', '23-bots.js']) {
    window.eval(load(file));
  }
});

const badge = (overrides) => window.renderCredentialBadge(
  { token_configured: true, token_source: 'managed', ...overrides },
  overrides.platform === 'wechat',
);

describe('凭据来源徽章', () => {
  it('托管 / 文件 / 环境变量 / 配置内 都有各自文案', () => {
    expect(badge({ token_source: 'managed' })).toContain('凭据·托管');
    expect(badge({ token_source: 'file' })).toContain('凭据·文件');
    expect(badge({ token_source: 'env' })).toContain('凭据·环境变量');
    expect(badge({ token_source: 'inline' })).toContain('凭据·配置内');
  });

  it('未知来源回退为「托管」（服务端新增取值时不至于显示空白）', () => {
    expect(badge({ token_source: 'whatever' })).toContain('凭据·托管');
  });

  it('无凭据：微信看连接状态，其它平台显示缺凭据', () => {
    expect(badge({ token_configured: false, platform: 'wechat', connected: true })).toContain('已扫码登录');
    expect(badge({ token_configured: false, platform: 'wechat', connected: false })).toContain('待扫码登录');
    expect(badge({ token_configured: false, platform: 'telegram' })).toContain('缺凭据');
  });

  it('编辑弹窗的凭据说明会点明「换新值会改到哪」', () => {
    expect(window.credentialSourceHint({ token_source: 'managed' })).toContain('托管');
    expect(window.credentialSourceHint({ token_source: 'file' })).toContain('改用托管文件');
    expect(window.credentialSourceHint({ token_source: 'env' })).toContain('环境变量');
    expect(window.credentialSourceHint(null)).toBe('');
  });
});
