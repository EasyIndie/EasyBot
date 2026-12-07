// 配置页（只读）与 API 文档页 OpenAPI Spec 的守卫
//
// 背景：
//  1. 配置页曾经有「编辑 → 保存」，但 `PUT /api/v1/config` 一律 409（配置不支持
//     运行时热更新）。给用户一个必然失败的按钮比没有按钮更糟 —— 现在只读 +
//     复制 / 下载。
//  2. 用户接第一行代码时需要**机器可读**的规格（生成 SDK / 导入 Postman），
//     文档页因此提供 openapi.json 的复制 / 下载 / 查看。

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const read = name => readFileSync(fileURLToPath(new URL(name, import.meta.url)), 'utf8');
const layout = read('../admin_layout.html');
const config = read('../js/24-config.js');
const apidocs = read('../js/29a-apidocs.js');

describe('配置页只读', () => {
  it('布局里没有「编辑 / 保存」按钮', () => {
    expect(layout).not.toContain('id="config-edit-btn"');
    expect(layout).not.toContain('id="config-save-btn"');
    expect(layout).not.toContain('id="config-cancel-btn"');
  });

  it('提供复制 / 下载当前生效配置', () => {
    expect(layout).toContain('id="config-copy"');
    expect(layout).toContain('id="config-download"');
    expect(config).toContain('copyWithFeedback');
    expect(config).toContain("download = 'easybot-config.json'");
  });

  it('文案说清「只读 + 改文件 + 重启」而不是暗示可保存', () => {
    expect(layout).toContain('本页只读');
    expect(layout).toContain('gateway.local.yaml');
    expect(config).not.toContain("method: 'PUT'");
  });
});

describe('API 文档页提供 OpenAPI Spec', () => {
  it('页面有复制 / 下载按钮', () => {
    expect(layout).toContain('data-action="copy-spec"');
    expect(layout).toContain('data-action="download-spec"');
  });

  it('底部有规格面板，正文懒加载（展开时填充）', () => {
    expect(apidocs).toContain('function renderSpecPanel');
    expect(apidocs).toContain('function hydrateSpecPanel');
    const hydrate = apidocs.slice(apidocs.indexOf('function hydrateSpecPanel'), apidocs.indexOf('function apiDocsSpecText'));
    expect(hydrate).toContain('if (body.textContent) return;');
    expect(apidocs).toContain("specPanel.addEventListener('toggle'");
  });

  it('复制与下载共用同一份规格文本（不会两处格式不一致）', () => {
    expect(apidocs).toContain('function apiDocsSpecText');
    const copy = apidocs.slice(apidocs.indexOf("'copy-spec'"), apidocs.indexOf("'download-spec'"));
    expect(copy).toContain('apiDocsSpecText()');
    const download = apidocs.slice(apidocs.indexOf('function downloadApiDocsSpec'), apidocs.indexOf('const APIDOCS_ACTIONS'));
    expect(download).toContain("download = 'easybot-openapi.json'");
  });

  it('提示如何用它生成 SDK', () => {
    expect(apidocs).toContain('openapi-generator-cli generate');
  });
});
