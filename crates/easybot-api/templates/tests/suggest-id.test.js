// 建议 id 的纯逻辑单测（大小写不敏感、跳过已占用）
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const utils = readFileSync(fileURLToPath(new URL('../js/00-utils.js', import.meta.url)), 'utf8');
const bots = readFileSync(fileURLToPath(new URL('../js/23-bots.js', import.meta.url)), 'utf8');

beforeAll(() => {
  const dom = new JSDOM('<!doctype html><html><body></body></html>', { runScripts: 'outside-only' });
  dom.window.eval(i18nRuntime);
  dom.window.eval(utils);
  dom.window.eval(bots);
  globalThis.suggestBotId = dom.window.suggestBotId;
});

describe('suggestBotId', () => {
  it('平台未被占用时直接用平台名', () => {
    expect(suggestBotId('telegram', [])).toBe('telegram');
    expect(suggestBotId('telegram', ['discord'])).toBe('telegram');
  });

  it('已占用时从 -2 开始顺延', () => {
    expect(suggestBotId('telegram', ['telegram'])).toBe('telegram-2');
    expect(suggestBotId('telegram', ['telegram', 'telegram-2'])).toBe('telegram-3');
  });

  it('大小写不敏感（与后端查重一致）', () => {
    expect(suggestBotId('telegram', ['TELEGRAM'])).toBe('telegram-2');
  });

  it('平台为空时返回空串', () => {
    expect(suggestBotId('', ['telegram'])).toBe('');
  });
});
