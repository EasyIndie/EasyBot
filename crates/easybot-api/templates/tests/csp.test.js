// CSP 收紧（#242）后的前端不变量：
//  1. 源码里不得残留 inline 事件属性（CSP 会拒绝执行，且不报到页面）
//  2. 动态生成的 `data-action` 必须都有对应的委托处理器（否则按钮静默失灵）
//  3. 弹窗关闭按钮必须已绑定（admin_layout 里的 modal-close 曾是 inline onclick）
import { describe, it, expect } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const jsDir = fileURLToPath(new URL('../js/', import.meta.url));
const files = readdirSync(jsDir).filter(f => f.endsWith('.js'));
const source = name => readFileSync(jsDir + name, 'utf8');
const all = files.map(f => ({ file: f, text: source(f) }));

const INLINE_HANDLER = / (onclick|onchange|oninput|onsubmit|onload|onerror|onkeydown|onkeyup|onfocus|onblur)=/;

describe('CSP：不允许 inline 事件属性', () => {
  it('所有 js 源文件都不含 on*= 属性（注释除外）', () => {
    const offenders = [];
    for (const { file, text } of all) {
      text.split('\n').forEach((line, i) => {
        const trimmed = line.trim();
        if (trimmed.startsWith('//') || trimmed.startsWith('*')) return;
        // 「过去直接写 `onclick="fn()"`」这类说明性注释不算
        if (line.includes('过去直接写')) return;
        if (INLINE_HANDLER.test(line)) offenders.push(`${file}:${i + 1}: ${trimmed.slice(0, 80)}`);
      });
    }
    expect(offenders).toEqual([]);
  });
});

describe('CSP：data-action 都有处理器', () => {
  const dialogs = source('29-apikey-dialogs.js');
  const used = new Set([...dialogs.matchAll(/data-(?:action|input-action)="([a-z-]+)"/g)].map(m => m[1]));

  it('至少声明了几个动作（防止正则失效导致空集通过）', () => {
    expect(used.size).toBeGreaterThanOrEqual(10);
  });

  it('每个 data-action 都在 DIALOG_ACTIONS 里注册', () => {
    const clicked = [...dialogs.matchAll(/data-action="([a-z-]+)"/g)].map(m => m[1]);
    const missing = [...new Set(clicked)].filter(action => !new RegExp(`'${action}':`).test(dialogs));
    expect(missing).toEqual([]);
  });

  it('每个 data-input-action 都在 DIALOG_INPUT_ACTIONS 里注册', () => {
    const typed = [...dialogs.matchAll(/data-input-action="([a-z-]+)"/g)].map(m => m[1]);
    const missing = [...new Set(typed)].filter(action => !new RegExp(`'${action}':`).test(dialogs));
    expect(missing).toEqual([]);
  });
});

describe('CSP：布局与绑定', () => {
  it('admin 布局的关闭按钮已改为 id 绑定（不再是 inline onclick）', () => {
    const layout = readFileSync(fileURLToPath(new URL('../admin_layout.html', import.meta.url)), 'utf8');
    expect(layout).toContain('id="modal-close"');
    expect(layout).not.toContain('onclick=');
    // 每个 <script> 都必须带 CSP nonce 占位符
    const scripts = layout.match(/<script[^>]*>/g) || [];
    expect(scripts.length).toBeGreaterThan(0);
    for (const tag of scripts) expect(tag).toContain('nonce="__CSP_NONCE__"');
  });

  it('core 里绑定了 modal-close 点击', () => {
    expect(source('10-core.js')).toContain("getElementById('modal-close')");
  });

  it('docs 布局的脚本也都带 nonce 占位符', () => {
    const layout = readFileSync(fileURLToPath(new URL('../docs_layout.html', import.meta.url)), 'utf8');
    const scripts = layout.match(/<script[^>]*>/g) || [];
    expect(scripts.length).toBeGreaterThanOrEqual(2);
    for (const tag of scripts) expect(tag).toContain('nonce="__CSP_NONCE__"');
  });
});
