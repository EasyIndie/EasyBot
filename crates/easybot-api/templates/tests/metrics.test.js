// Metrics 实例状态解析（同平台多实例必须能区分）
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const overview = readFileSync(
  fileURLToPath(new URL('../js/21-overview.js', import.meta.url)), 'utf8');

let window;

beforeAll(() => {
  const dom = new JSDOM(`<!doctype html><html><body>
    <div id="tab-overview"></div><div id="tab-metrics"></div>
    <button id="metrics-toggle-view"></button>
    <div id="metrics-visual"></div><pre id="metrics-content"></pre>
    <div id="metrics-cards"></div><div id="metrics-detail"></div>
  </body></html>`, {
    runScripts: 'outside-only',
    url: 'http://localhost/admin',
  });
  window = dom.window;
  window.eval(i18nRuntime);
  window.eval('var apiKey = ""; function icon(){return "";} function platformHtml(){return "";}');
  window.eval(overview);
});

describe('collectInstanceStatuses', () => {
  it('同平台多实例用 bot 标签区分（不再全是 "discord"）', () => {
    const items = window.collectInstanceStatuses([
      { name: 'adapter_status', labels: { bot: 'discord-prod', platform: 'discord' }, value: 1 },
      { name: 'adapter_status', labels: { bot: 'discord-test', platform: 'discord' }, value: 1 },
      { name: 'adapter_status', labels: { bot: 'qq-prod', platform: 'qq' }, value: 0 },
    ]);
    expect(items.map(i => i.bot)).toEqual(['discord-prod', 'discord-test', 'qq-prod']);
    expect(items[0].platform).toBe('discord');
    expect(items[2].connected).toBe(false);
  });

  it('没有 bot 标签时回退到 platform（兼容旧 exporter）', () => {
    const items = window.collectInstanceStatuses([
      { name: 'adapter_status', labels: { platform: 'telegram' }, value: 1 },
    ]);
    expect(items).toHaveLength(1);
    expect(items[0].bot).toBe('telegram');
  });

  it('忽略无关指标', () => {
    const items = window.collectInstanceStatuses([
      { name: 'http_requests_total', labels: { path: '/x' }, value: 3 },
    ]);
    expect(items).toEqual([]);
  });
});

describe('collectProbePaths', () => {
  it('探针 / 轮询请求单独归集（不计入业务请求明细）', () => {
    const items = window.collectProbePaths([
      { name: 'probe_requests_total', labels: { path: '/api/v1/live', status: '200' }, value: 11808 },
      { name: 'probe_requests_total', labels: { path: '/api/v1/logs', status: '200' }, value: 342 },
      { name: 'probe_requests_total', labels: { path: '/api/v1/logs', status: '401' }, value: 3 },
    ]);
    expect(items.map(i => i.path)).toEqual(['/api/v1/live', '/api/v1/logs']);
    expect(items[0].total).toBe(11808);
    // 2xx = 正常，401 记入 errors（探针/轮询失败要看得见）
    expect(items[1].total).toBe(345);
    expect(items[1].errors).toBe(3);
  });

  it('业务指标不会被当成探针', () => {
    expect(window.collectProbePaths([
      { name: 'http_requests_total', labels: { path: '/api/v1/bots', status: '200' }, value: 12 },
    ])).toEqual([]);
  });
});
