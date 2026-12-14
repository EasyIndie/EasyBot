// API Key 表格渲染测试：操作列必须有按钮，且表头列数与行单元格数一致
// （回归：曾出现「操作」列看起来是空的）
import { describe, it, expect, beforeAll } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { i18nRuntime } from './helpers/i18n.js';

const load = name => readFileSync(fileURLToPath(new URL(`../js/${name}`, import.meta.url)), 'utf8');

const KEYS = [
  {
    id: 'k1', name: 'live-key', prefix: 'eb_8a5d', subject_id: 'sub-1',
    permissions: ['messagessend'], requests_per_minute: null,
    revoked: false, created_at: '2026-12-05T15:46:22Z',
  },
  {
    id: 'k2', name: 'revoked-key', prefix: 'eb_c55e', subject_id: 'sub-1',
    permissions: ['*'], requests_per_minute: 600,
    revoked: true, created_at: '2026-12-05T15:26:10Z',
  },
];

let window;

beforeAll(async () => {
  const dom = new JSDOM(`<!doctype html><html><body>
    <div id="apikeys-loading"></div>
    <div id="apikeys-content"></div>
    <div id="toast-container"></div>
    <div id="login-overlay"></div><div id="logout-btn"></div>
    <input id="login-password"><div id="login-error"></div>
    <div id="tabs-bar"></div><div id="detail-modal"></div>
    <div id="modal-title"></div><pre id="modal-body"></pre>
  </body></html>`, { runScripts: 'outside-only', url: 'http://localhost/admin' });

  window = dom.window;
  window.fetch = async (path) => ({
    ok: true,
    status: 200,
    text: async () => JSON.stringify(String(path).startsWith('/api/v1/api-keys') ? KEYS : {}),
  });
  window.confirm = () => true;
  window.apiKey = 'test-key';
  window.eval(i18nRuntime);
  window.eval('var apiKey = "test-key";');
  window.eval('function disconnectWebSocket() {} function stopLogPolling() {}');
  for (const file of ['00-utils.js', '01-icons.js', '02-ui.js', '04-targets.js', '10-core.js', '28-apikeys.js', '29-apikey-dialogs.js']) {
    window.eval(load(file));
  }
  await window.loadApiKeys();
});

describe('API Key 表格', () => {
  it('每行都有 4 个操作按钮（授权/调试/轮换/吊销或删除）', () => {
    const rows = [...window.document.querySelectorAll('#apikeys-content tbody tr')];
    expect(rows.length).toBe(KEYS.length);
    for (const row of rows) {
      const actions = row.querySelector('.row-actions');
      expect(actions, '每行必须有 .row-actions').not.toBeNull();
      expect(actions.querySelectorAll('button').length).toBe(4);
      // 按钮里必须有 SVG 图标（而不是图标名的文本）
      expect(actions.querySelectorAll('svg').length).toBeGreaterThanOrEqual(4);
    }
  });

  it('表头列数与行单元格数一致（列不会错位）', () => {
    const headers = window.document.querySelectorAll('#apikeys-content thead th').length;
    const row = window.document.querySelector('#apikeys-content tbody tr');
    expect(row.children.length).toBe(headers);
  });

  it('操作列标记为 sticky（横向滚动时仍可见）', () => {
    const lastTh = window.document.querySelector('#apikeys-content thead th:last-child');
    expect(lastTh.classList.contains('col-actions')).toBe(true);
    const lastTd = window.document.querySelector('#apikeys-content tbody tr td:last-child');
    expect(lastTd.classList.contains('col-actions')).toBe(true);
  });

  it('已吊销的 Key 只给删除（不给吊销）', () => {
    const rows = [...window.document.querySelectorAll('#apikeys-content tbody tr')];
    const revokedRow = rows[1];
    const actions = [...revokedRow.querySelectorAll('.api-key-action')].map(b => b.dataset.action);
    expect(actions).toContain('delete');
    expect(actions).not.toContain('revoke');
  });

  it('不渲染明文 Key（只显示前缀）', () => {
    const text = window.document.getElementById('apikeys-content').textContent;
    expect(text).toContain('eb_8a5d****');
    expect(text).not.toContain('eb_8a5dSECRET');
  });
});
