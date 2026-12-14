#!/usr/bin/env node
// 批量包裹中文字面量（一次性迁移 + 新文件可用）
//
//   node templates/i18n/codemod.mjs           # 预览（不改文件）
//   node templates/i18n/codemod.mjs --write   # 就地改写 js/*.js
//
// 规则（与 `extract.mjs` 一致）：
//   - `'中文'` / `"中文"` → `t('中文')`
//   - `` `共 ${n} 个` ``   → `` tf`共 ${n} 个` ``
//   - 已被 t() / tf 包裹的跳过；对象字面量的键位置跳过（包裹会破坏语法）
//
// 迁移完成后，`templates/tests/i18n.test.js` 会守住「不允许漏包裹的中文字面量」。
import { readFileSync, writeFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { wrapSuggestions } from './extract.mjs';

const write = process.argv.includes('--write');
const jsDir = fileURLToPath(new URL('../js/', import.meta.url));

// 00-i18n.js 自己就是翻译层：它的兜底目录里必然有中文，不该再被包裹
const SKIP = new Set(['00-i18n.js']);

let total = 0;
for (const file of readdirSync(jsDir).filter(f => f.endsWith('.js')).sort()) {
  if (SKIP.has(file)) continue;
  const path = jsDir + file;
  let src = readFileSync(path, 'utf8');
  let count = 0;
  // 多轮：模板字面量内部的字面量要等外层包完、重新扫描后才能定位
  for (let pass = 0; pass < 5; pass += 1) {
    const edits = wrapSuggestions(src);
    if (!edits.length) break;
    for (const edit of edits) {
      src = src.slice(0, edit.start) + edit.replacement + src.slice(edit.end);
    }
    count += edits.length;
  }
  if (!count) continue;
  writeFileSync(path, src);
  total += count;
  console.log(`${file}: ${count} 处`);
}
console.log(`${write ? '已改写' : '预览'}：共 ${total} 处`);
