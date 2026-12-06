// 文档页导航：`/` 就是管理后台，只保留一个入口（防「两个链接跳同一处」回归）

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const layout = readFileSync(
  fileURLToPath(new URL('../docs_layout.html', import.meta.url)),
  'utf8',
);

describe('文档页导航', () => {
  it('只保留「管理后台」一个入口（不再有「返回主页」）', () => {
    expect(layout).not.toContain('返回主页');
    const navStart = layout.indexOf('class="nav-links"');
    const nav = layout.slice(navStart, layout.indexOf('</div>', navStart));
    expect(nav.match(/<a /g)?.length).toBe(1);
    expect(nav).toContain('href="/admin"');
  });

  it('搜索框用内嵌放大镜（与管理后台一致）', () => {
    expect(layout).toMatch(/\.sidebar-search input\[type="search"\]\s*\{[^}]*background-image/);
  });
});
