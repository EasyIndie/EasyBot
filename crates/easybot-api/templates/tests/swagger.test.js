// Swagger 版式 + Try it out 的守卫（源码级断言，不需要网络）
//
// 这三条曾经各踩过一次：
//   1) 工具条里又加了「文档中心」链接 —— 与导航里的「文档」重复；
//   2) 只有静态示例、不能执行请求 —— 用户要的是 Swagger 的 Try it out；
//   3) 搜索框用「🔍 搜索」前置文字而不是内嵌图标，且分组/排序带冗余文字标签。

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const read = name => readFileSync(fileURLToPath(new URL(name, import.meta.url)), 'utf8');
const apidocs = read('../js/29a-apidocs.js');
const sessions = read('../js/25-sessions.js');
const layout = read('../admin_layout.html');
const css = read('../css/admin.css');

describe('API 文档页（Swagger 版式）', () => {
  it('工具条不再出现「文档中心」入口（导航里已有）', () => {
    expect(apidocs).not.toContain('href="/docs"');
  });

  it('支持 Try it out → Execute（真实请求）', () => {
    expect(apidocs).toContain("'toggle-tryout'");
    expect(apidocs).toContain("'execute-op'");
    expect(apidocs).toContain('async function executeOperation');
    // 执行时带当前管理会话的 key
    expect(apidocs).toMatch(/Authorization:\s*`Bearer \$\{apiKey\}`/);
  });

  it('写操作会明确提示「会真实修改服务端数据」', () => {
    expect(apidocs).toContain('MUTATING_METHODS');
    expect(apidocs).toContain('该请求会真实修改服务端数据');
  });

  it('示例 JSON 由 schema 生成，并有「示例 / 字段结构」两个视图', () => {
    expect(apidocs).toContain('function sampleFromSchema');
    expect(apidocs).toContain("'example-mode'");
    expect(apidocs).toContain('>示例<');
    expect(apidocs).toContain('字段结构');
  });

  it('默认全部折叠，工具条按钮为中文', () => {
    // 加载后把每个接口都放进 collapsed 集合
    const loader = apidocs.slice(apidocs.indexOf('async function loadApiDocs'));
    expect(loader.slice(0, 1200)).toContain('apiDocsCollapsed.add(opKey(op))');
    expect(apidocs).toContain('展开全部');
    expect(apidocs).toContain('收起全部');
    expect(apidocs).not.toContain('Expand all');
    expect(apidocs).not.toContain('Collapse all');
  });

  it('过滤框用内嵌图标的 .search-input，且高度固定（不被 flex 拉高）', () => {
    expect(apidocs).toContain('class="swagger-filter search-input"');
    expect(css).toMatch(/\.swagger-filter\s*\{[^}]*height:\s*34px/);
    expect(css).toMatch(/\.search-input\s*\{[^}]*background-image/);
  });
});

describe('列表工具条（去冗余文字 / 图标内嵌）', () => {
  it('会话工具条不再有「搜索 / 分组 / 排序」前置文字标签', () => {
    const toolbar = sessions.slice(sessions.indexOf('function renderSessionsToolbar'));
    expect(toolbar.slice(0, 2400)).not.toContain('toolbar-label');
  });

  it('会话搜索框用 .search-input（图标与输入框一体）', () => {
    expect(sessions).toContain('id="sessions-search" class="toolbar-input search-input"');
  });

  it('分组下拉的选项自带语义（按平台分组 / 按 bot 实例分组）', () => {
    expect(sessions).toContain('按平台分组');
    expect(sessions).toContain('按 bot 实例分组');
  });

  it('日志与插件市场的搜索框也统一用 .search-input', () => {
    expect(layout).toContain('id="log-search" class="toolbar-input search-input"');
    expect(read('../js/27-plugins.js')).toContain('id="plugin-search" class="toolbar-input search-input"');
  });
});
