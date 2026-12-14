// 测试前置：i18n 运行时
//
// 前端 JS 的文案统一走 `t()` / `tf`（见 js/00-i18n.js）。任何 `window.eval(...)`
// 加载业务脚本的测试都必须先 eval 这个运行时，否则调用文案时会 `t is not defined`。
//
// 注意：测试环境没有 `window.EASYBOT_I18N`（编译期内联的目录），运行时因此退化为
// 「只有 zh-CN、译文为空」→ `t(x)` 原样返回中文。于是所有既有断言（中文文案）
// 保持成立，也不需要测试去关心语言。
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const i18nRuntime = readFileSync(
  fileURLToPath(new URL('../../js/00-i18n.js', import.meta.url)),
  'utf8',
);

/** 把 i18n 运行时注入一个 jsdom window（幂等，可重复调用） */
export function installI18n(win) {
  win.eval(i18nRuntime);
  return win;
}
