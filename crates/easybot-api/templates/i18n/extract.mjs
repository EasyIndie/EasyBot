// 前端 i18n 的「键提取器」——测试与迁移工具共用
//
// msgid 模式的前提是：**每一条含中文的字面量都必须经过 `t()` / `tf` 才能被翻译**。
// 这个模块把 JS 源码扫一遍，返回所有含中文的字面量及其是否已被 `t()` / `tf` 包裹，
// 供两个消费者使用：
//
//  1. `templates/tests/i18n.test.js` —— 守门：不允许有漏翻的中文字面量；
//     目录里不允许有「源码里已经不存在的键」（防拼写漂移与僵尸译文）。
//  2. `templates/i18n/codemod.mjs` —— 批量包裹（一次性迁移完成后仍可用于新文件）。
//
// 实现是一个够用的手写扫描器（不引完整 JS parser，避免给前端测试加依赖）：
// 跳过注释、字符串（含转义）、模板字面量、正则字面量，并递归进入模板的 `${ }` 插值。

const CJK = /[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/;
const HAS_TAG = /<[a-zA-Z/][^>]*>/;

/** 文本里是否含中文（模板字面量的静态部分由调用方拼好再传入） */
export function hasCjk(text) {
  return CJK.test(text);
}

/**
 * HTML 里的「文本节点」拆分（与运行时 `translateHtmlText` **必须逐字符一致**）。
 * 返回 `[{ start, end }]`：`start`/`end` 是**去掉首尾空白后**的核心区间。
 */
export function htmlTextNodes(html) {
  const nodes = [];
  const re = /(?:>|^)([^<]*)(?=<|$)/g;
  let m;
  while ((m = re.exec(html)) !== null) {
    let text = m[1];
    const raw = m[0];
    // `>` 被消耗说明这是一个真正的「标签之后」的文本节点；`^` 分支下片段
    // 可能是「标签中间被插值截断的半截」（如 `">卸载</button>`），此时先
    // 跳过最后一个 `>` 之前的标签残留（若残留里本来就含中文则不动）。
    let offset = m.index + raw.length - text.length;
    const consumedTagClose = raw.length > text.length;
    if (!consumedTagClose) {
      const lastClose = text.lastIndexOf('>');
      if (lastClose >= 0 && !hasCjk(text.slice(0, lastClose))) {
        offset += lastClose + 1;
        text = text.slice(lastClose + 1);
      }
    }
    // 含 `="` 的片段属于标签残留（如 ` title="复制 `），不是文本节点；
    // 属性值由 htmlAttrNodes 单独处理
    if (!hasCjk(text) || /=["']/.test(text)) {
      if (raw.length === 0) re.lastIndex += 1;
      continue;
    }
    const lead = text.length - text.trimStart().length;
    const core = text.trim();
    nodes.push({ start: offset + lead, end: offset + lead + core.length });
    // `^` 分支不消耗字符，避免空匹配死循环
    if (raw.length === 0) re.lastIndex += 1;
  }
  return nodes;
}

/**
 * HTML 里可见的属性值（title / placeholder / aria-label / alt）：
 * 它们同样是给用户看的文案。返回 `[{ start, end }]`（不含引号）。
 */
export function htmlAttrNodes(html) {
  const nodes = [];
  const re = /\s(?:title|placeholder|aria-label|alt)=(["'])((?:(?!\1).)*)/g;
  let m;
  while ((m = re.exec(html)) !== null) {
    const value = m[2];
    if (!hasCjk(value)) continue;
    const end = m.index + m[0].length;
    const core = value.trim();
    const lead = value.length - value.trimStart().length;
    const start = end - value.length + lead;
    nodes.push({ start, end: start + core.length });
  }
  return nodes;
}

/**
 * 把源码字面量里的转义序列还原成运行期的真实字符。
 *
 * 为什么必须还原：目录的键是**运行期**的字符串（\`a\\nb\` 实际含换行），
 * 而扫描器拿到的是源码原文（含 \\n 两个字符）。不还原的话这类文案永远查不到译文。
 */
export function unescapeJs(raw) {
  return raw.replace(/\\(u\{[0-9a-fA-F]+\}|u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|[\s\S])/g, (whole, esc) => {
    switch (esc[0]) {
      case 'n': return '\n';
      case 'r': return '\r';
      case 't': return '\t';
      case 'b': return '\b';
      case 'f': return '\f';
      case 'v': return '\v';
      case '0': return '\0';
      case 'u': {
        if (esc[1] === '{') return String.fromCodePoint(parseInt(esc.slice(2, -1), 16));
        return String.fromCharCode(parseInt(esc.slice(1), 16));
      }
      case 'x': return String.fromCharCode(parseInt(esc.slice(1), 16));
      default: return esc; // \\ \' \" \` 等：转义符本身被丢弃
    }
  });
}

/** 一个字面量贡献的目录键（html 模式按文本节点拆，与运行时一致） */
export function literalKeys(text, mode) {
  if (mode === 'html') {
    return htmlTextNodes(text)
      .map(node => text.slice(node.start, node.end))
      .concat(htmlAttrNodes(text).map(node => text.slice(node.start, node.end)))
      .map(unescapeJs);
  }
  const core = unescapeJs(text).trim();
  return core ? [core] : [];
}

/** 一段字面量内容属于哪种翻译模式 */
function modeOf(text) {
  return HAS_TAG.test(text) ? 'html' : 'text';
}

function skipQuoted(src, start, quote) {
  let p = start + 1;
  while (p < src.length) {
    if (src[p] === '\\') { p += 2; continue; }
    if (src[p] === quote) return p + 1;
    if (src[p] === '\n') return p; // 未闭合（容错）
    p += 1;
  }
  return p;
}

/** 扫模板字面量：返回结束位置、静态片段、一级插值内容区间 */
function skipTemplate(src, start) {
  let p = start + 1;
  let part = '';
  const parts = [];
  const interpolations = [];
  while (p < src.length) {
    const ch = src[p];
    if (ch === '\\') { part += ch + (src[p + 1] || ''); p += 2; continue; }
    if (ch === '`') { parts.push(part); return { end: p + 1, parts, interpolations }; }
    if (ch === '$' && src[p + 1] === '{') {
      parts.push(part);
      part = '';
      const inner = skipBraces(src, p + 2);
      interpolations.push({ start: p + 2, end: inner });
      p = inner + 1; // 跳过 `}`
      continue;
    }
    part += ch;
    p += 1;
  }
  parts.push(part);
  return { end: p, parts, interpolations };
}

/** 从 `start`（`${` 之后）扫到配对的 `}`，返回 `}` 的下标 */
function skipBraces(src, start) {
  let p = start;
  let depth = 1;
  while (p < src.length) {
    const ch = src[p];
    if (ch === '"' || ch === "'") { p = skipQuoted(src, p, ch); continue; }
    if (ch === '`') { p = skipTemplate(src, p).end; continue; }
    if (ch === '/' && src[p + 1] === '/') {
      const nl = src.indexOf('\n', p);
      p = nl < 0 ? src.length : nl + 1;
      continue;
    }
    if (ch === '/' && src[p + 1] === '*') {
      const close = src.indexOf('*/', p + 2);
      p = close < 0 ? src.length : close + 2;
      continue;
    }
    if (ch === '{') { depth += 1; p += 1; continue; }
    if (ch === '}') {
      depth -= 1;
      if (depth === 0) return p;
      p += 1;
      continue;
    }
    p += 1;
  }
  return p;
}

const isIdentChar = (ch) => !!ch && /[\w$]/.test(ch);

/**
 * 扫描源码。
 * @param {string} src
 * @returns {{literals: Array<{kind: 'single'|'double'|'template', start: number, end: number,
 *            raw: string, msgid: string, wrapped: false|'t'|'tf', keyPosition: boolean}>,
 *            dynamicTs: Array<{start: number, arg: string}>}}
 */
export function extract(src, offset = 0, out = { literals: [], dynamicTs: [] }) {
  const prevNonSpace = (pos) => {
    let p = pos - 1;
    while (p >= 0 && /\s/.test(src[p])) p -= 1;
    return p;
  };

  // 识别包裹形式：tagged template（tf / th）与普通调用（t( / thc(）
  const WRAPPERS = ['tf', 'th', 'thc', 't'];
  const readIdentBefore = (pos) => {
    let end = pos;
    let start = end;
    while (start > 0 && /[\w$]/.test(src[start - 1])) start -= 1;
    return src.slice(start, end);
  };
  const wrappedBy = (pos, kind) => {
    if (kind === 'template') {
      const p = prevNonSpace(pos);
      const name = readIdentBefore(p + 1);
      return WRAPPERS.includes(name) && name !== 't' && name !== 'thc' ? name : false;
    }
    const p = prevNonSpace(pos);
    if (p < 0 || src[p] !== '(') return false;
    const name = readIdentBefore(p);
    return WRAPPERS.includes(name) ? name : false;
  };

  // 对象字面量的键位置（`{ key: value }`）：包裹会破坏语法，单列出来人工确认
  const isKeyPosition = (pos, end) => {
    let p = end;
    while (p < src.length && /\s/.test(src[p])) p += 1;
    if (src[p] !== ':') return false;
    const before = prevNonSpace(pos);
    if (before < 0) return false;
    return ['{', ',', '('].includes(src[before])
      || /\b(return|case)$/.test(src.slice(Math.max(0, before - 6), before + 1));
  };

  const pendingInterpolations = [];
  let i = 0;

  while (i < src.length) {
    const ch = src[i];
    const next = src[i + 1];

    if (ch === '/' && next === '/') {
      const nl = src.indexOf('\n', i);
      i = nl < 0 ? src.length : nl + 1;
      continue;
    }
    if (ch === '/' && next === '*') {
      const close = src.indexOf('*/', i + 2);
      i = close < 0 ? src.length : close + 2;
      continue;
    }

    if (ch === '"' || ch === "'") {
      const end = skipQuoted(src, i, ch);
      const content = src.slice(i + 1, end - 1);
      if (hasCjk(content)) {
        out.literals.push({
          kind: ch === '"' ? 'double' : 'single',
          start: i + offset,
          end: end + offset,
          raw: src.slice(i, end),
          mode: modeOf(content),
          msgid: unescapeJs(content),
          keys: literalKeys(content, modeOf(content)),
          wrapped: wrappedBy(i, ch === '"' ? 'double' : 'single'),
          keyPosition: isKeyPosition(i, end),
        });
      }
      i = end;
      continue;
    }

    if (ch === '`') {
      const { end, parts, interpolations } = skipTemplate(src, i);
      const staticText = parts.join('');
      if (hasCjk(staticText)) {
        const mode = modeOf(staticText);
        // 静态片段之间插入 `{0}` `{1}` …，与运行时 `tf` 的拼法一致（纯文本模式的键）
        const msgid = parts
          .map((part, index) => (index === 0 ? part : `{${index - 1}}${part}`))
          .join('');
        const runtimeMsgid = unescapeJs(msgid);
        out.literals.push({
          kind: 'template',
          start: i + offset,
          end: end + offset,
          raw: src.slice(i, end),
          mode,
          // 纯文本：静态片段之间插入 `{0}` `{1}` …，与运行时 `tf` 的拼法一致
          msgid: runtimeMsgid,
          // 纯文本的**键是整句**（tf 就是这么查表的）；html 模式才按文本节点拆
          keys: mode === 'html' ? parts.flatMap(part => literalKeys(part, mode)) : [runtimeMsgid],
          wrapped: wrappedBy(i, 'template'),
          keyPosition: false,
        });
      }
      for (const range of interpolations) pendingInterpolations.push(range);
      i = end;
      continue;
    }

    // `t(x)` 这种动态 msgid 无法静态提取 —— 测试要求显式白名单
    if (ch === 't' && !isIdentChar(src[i - 1]) && src[i - 1] !== '.' && next === '(') {
      const first = (src.slice(i + 2, i + 80).trimStart()[0]) || '';
      if (first && !'"\'`'.includes(first)) {
        out.dynamicTs.push({ start: i + offset, arg: src.slice(i + 2, i + 80).split(')')[0].slice(0, 60) });
      }
    }

    i += 1;
  }

  // 递归扫描模板插值内部的代码（里面的字符串各自是独立字面量）
  for (const range of pendingInterpolations) {
    extract(src.slice(range.start, range.end), offset + range.start, out);
  }

  return out;
}

/**
 * 需要包裹的字面量（从后往前，便于原地改写）。
 *
 * **只返回互不重叠的区间**：模板字面量里 `${}` 内部可能还有字面量，两者不能在同一轮
 * 改写（外层以「原始文本」整体包裹，会覆盖内层的新位置）。调用方应当循环执行
 * 「扫描 → 改写」直到没有新建议（`codemod.mjs` 就是这么做的，两轮内收敛）。
 */
export function wrapSuggestions(src) {
  const candidates = extract(src).literals
    .filter(lit => !lit.wrapped && !lit.keyPosition)
    .sort((a, b) => a.start - b.start || b.end - a.end);

  // 外层优先：保留靠前的区间，跳过被它包含的内层区间（下一轮再处理）
  const picked = [];
  let lastEnd = -1;
  for (const lit of candidates) {
    if (lit.start < lastEnd) continue;
    picked.push(lit);
    lastEnd = lit.end;
  }

  return picked
    .sort((a, b) => b.start - a.start)
    .map(lit => ({
      start: lit.start,
      end: lit.end,
      msgid: lit.msgid,
      keys: lit.keys,
      // html 模式按「文本节点」翻译（标记原样保留）：模板用 th、普通字符串用 thc
      replacement: lit.kind === 'template'
        ? (lit.mode === 'html' ? `th${lit.raw}` : `tf${lit.raw}`)
        : (lit.mode === 'html' ? `thc(${lit.raw})` : `t(${lit.raw})`),
    }));
}
