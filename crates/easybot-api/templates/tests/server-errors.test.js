// 后端结构化错误（error.details.messageKey + params）的前端翻译契约
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';

const jsDir = fileURLToPath(new URL('../js/', import.meta.url));
const en = JSON.parse(readFileSync(fileURLToPath(new URL('../i18n/en-US.json', import.meta.url)), 'utf8'));
const zh = JSON.parse(readFileSync(fileURLToPath(new URL('../i18n/zh-CN.json', import.meta.url)), 'utf8'));

function load(locale) {
  const dom = new JSDOM('<!doctype html><html lang="zh-CN"></html>', { runScripts: 'outside-only', url: 'http://localhost/admin' });
  dom.window.localStorage.setItem('easybot_locale', locale);
  dom.window.eval(`window.EASYBOT_I18N = ${JSON.stringify({
    defaultLocale: 'zh-CN',
    locales: ['zh-CN', 'en-US'],
    messages: { 'zh-CN': zh, 'en-US': en },
  })};`);
  dom.window.eval(readFileSync(jsDir + '00-i18n.js', 'utf8') + "\n" + readFileSync(jsDir + '00b-server-errors.js', 'utf8'));
  return dom.window;
}

describe('服务端错误翻译 tServer', () => {
  let zhWin;
  let enWin;
  beforeAll(() => {
    zhWin = load('zh-CN');
    enWin = load('en-US');
  });

  it('按 messageKey + params 输出当前语言（zh-CN）', () => {
    const msg = zhWin.tServer('name must not exceed 128 characters', {
      messageKey: 'api_key_name_too_long',
      params: { max: 128 },
    });
    expect(msg).toBe('name 不能超过 128 个字符');
  });

  it('en-US 下同一 key 输出英文且占位符已代入', () => {
    const msg = enWin.tServer('name must not exceed 128 characters', {
      messageKey: 'api_key_name_too_long',
      params: { max: 128 },
    });
    expect(msg).toBe('name must not exceed 128 characters');
    expect(enWin.tServer('Invalid password', { messageKey: 'admin_password_invalid' })).toBe('Invalid password');
  });

  it('未知 messageKey 回退服务端 message 并按 params 填充占位符', () => {
    expect(enWin.tServer('Quota exceeded: {limit}', { messageKey: 'future_key', params: { limit: 5 } }))
      .toBe('Quota exceeded: 5');
  });

  it('无 details（旧版服务端）整句未命中目录时保持原文', () => {
    expect(enWin.tServer('任意未知错误')).toBe('任意未知错误');
    expect(zhWin.tServer('任意未知错误')).toBe('任意未知错误');
  });
});
