// ─── API 文档 Tab ──────────────────────────────
// 为什么放在管理后台：Swagger UI（utoipa）用无 nonce 的 `<script src>` 加载，
// 与当前 CSP（`script-src 'nonce-…' 'strict-dynamic'`）不兼容 —— 那条路只会白屏。
//
// 布局按「接口文档」的通行做法（Swagger / Redoc / Stripe 都是这个骨架）：
//   左侧固定目录（搜索 + 按 tag 分组的方法列表）
//   右侧当前接口的详情（说明 / 参数表 / 请求体 schema / 响应 / curl）
// 只有持有效管理会话的浏览器能读到规格，减少对外暴露面。

let apiDocsSpec = null;
let apiDocsFilter = '';
let apiDocsTag = '';
let apiDocsSelected = null; // "get /api/v1/bots"
const apiDocsExpanded = new Set();

const HTTP_METHOD_ORDER = ['get', 'post', 'put', 'patch', 'delete', 'head', 'options'];

document.getElementById('apidocs-refresh')?.addEventListener('click', async event => {
  const button = event.currentTarget;
  if (!beginAction('apidocs-refresh', button, '刷新中...')) return;
  try {
    await loadApiDocs();
  } finally {
    endAction('apidocs-refresh', button);
  }
});

async function loadApiDocs() {
  const loading = document.getElementById('apidocs-loading');
  const content = document.getElementById('apidocs-content');
  if (!loading || !content) return;
  loading.style.display = 'block';
  loading.innerHTML = '加载中...';
  content.style.display = 'none';
  try {
    const res = await fetch('/openapi.json', { headers: { 'Authorization': `Bearer ${apiKey}` } });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    apiDocsSpec = await res.json();
    const operations = flattenOperations(apiDocsSpec);
    // 默认选中第一个接口（右侧不留空白），除非之前选过
    if (!apiDocsSelected && operations.length) {
      apiDocsSelected = opKey(operations[0]);
    }
    renderApiDocs();
    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (error) {
    loading.innerHTML = `加载失败: ${escapeHtml(error.message)}`;
    const retry = document.createElement('button');
    retry.className = 'btn btn-sm';
    retry.dataset.action = 'reload-api-docs';
    retry.textContent = '重试';
    loading.appendChild(document.createTextNode(' '));
    loading.appendChild(retry);
  }
}

const opKey = op => `${op.method} ${op.path}`;

/** 把 spec 拍平成「路径 × 方法」的操作列表。 */
function flattenOperations(spec) {
  const operations = [];
  for (const [path, item] of Object.entries(spec?.paths || {})) {
    for (const [method, op] of Object.entries(item || {})) {
      if (!HTTP_METHOD_ORDER.includes(method)) continue; // 跳过 parameters/summary 等键
      const tags = Array.isArray(op.tags) && op.tags.length ? op.tags : ['未分类'];
      operations.push({
        path,
        method,
        summary: op.summary || '',
        description: op.description || '',
        tags,
        parameters: op.parameters || [],
        requestBody: op.requestBody || null,
        responses: op.responses || {},
        security: op.security,
      });
    }
  }
  return operations;
}

/** 按 tag 分组（顺序取 spec 声明顺序，未声明的排最后）。 */
function groupOperations(spec, operations) {
  const groups = new Map();
  for (const tag of (spec?.tags || []).map(item => item.name)) groups.set(tag, []);
  for (const op of operations) {
    for (const tag of op.tags) {
      if (!groups.has(tag)) groups.set(tag, []);
      groups.get(tag).push(op);
    }
  }
  return [...groups.entries()]
    .filter(([, ops]) => ops.length)
    .map(([name, ops]) => ({ name, ops: ops.slice().sort((a, b) => a.path.localeCompare(b.path)) }));
}

/** 解析 `$ref`（`#/components/schemas/Xxx`）并合并 allOf/oneOf 的第一层属性。 */
function resolveSchema(schema, depth = 0) {
  if (!schema || depth > 3) return null;
  if (schema.$ref) {
    const name = schema.$ref.split('/').pop();
    const target = apiDocsSpec?.components?.schemas?.[name];
    const resolved = resolveSchema(target, depth + 1);
    return resolved ? { name, ...resolved } : { name, properties: [] };
  }
  if (schema.allOf) {
    const merged = { name: '', properties: [], required: new Set() };
    for (const part of schema.allOf) {
      const sub = resolveSchema(part, depth + 1);
      if (!sub) continue;
      merged.name = merged.name || sub.name || '';
      merged.properties.push(...(sub.properties || []));
      for (const req of sub.required || []) merged.required.add(req);
    }
    return merged;
  }
  if (schema.oneOf || schema.anyOf) {
    const variants = (schema.oneOf || schema.anyOf)
      .map(part => resolveSchema(part, depth + 1))
      .filter(Boolean);
    return { name: '', properties: [], variants: variants.map(item => item.name || 'object') };
  }
  const properties = Object.entries(schema.properties || {}).map(([name, prop]) => ({
    name,
    type: (prop && (prop.$ref ? prop.$ref.split('/').pop() : prop.type)) || 'object',
    required: (schema.required || []).includes(name),
    description: (prop && prop.description) || '',
  }));
  return {
    name: '',
    type: schema.type || '',
    properties,
    required: schema.required || [],
    variants: [],
  };
}

function curlFor(op) {
  const parts = [
    `curl -X ${op.method.toUpperCase()} "$BASE${op.path}"`,
    '-H "Authorization: Bearer $API_KEY"',
  ];
  if (op.requestBody) parts.push('-H "Content-Type: application/json" -d \'{...}\'');
  return parts.join(' \\\n  ');
}

function renderParamRow(param) {
  const type = (param.schema && (param.schema.type || param.schema.$ref?.split('/').pop())) || '-';
  return `<tr>
    <td class="apidocs-param-name"><code>${escapeHtml(String(param.name))}</code>${param.required ? '<span class="apidocs-required">必填</span>' : ''}</td>
    <td class="apidocs-param-type"><code>${escapeHtml(String(type))}</code></td>
    <td class="apidocs-param-in">${escapeHtml(String(param.in || ''))}</td>
    <td class="apidocs-param-desc">${escapeHtml(String(param.description || ''))}</td>
  </tr>`;
}

function renderResponseRows(responses) {
  return Object.entries(responses || {}).map(([code, response]) => {
    const type = response?.content?.['application/json']?.schema;
    const typeLabel = type
      ? (type.$ref ? type.$ref.split('/').pop() : (type.type || 'object'))
      : '';
    return `<tr>
      <td><code class="apidocs-status${code.startsWith('2') ? ' ok' : ''}">${escapeHtml(code)}</code></td>
      <td class="apidocs-param-desc">${escapeHtml(String(response?.description || ''))}</td>
      <td class="apidocs-param-type">${typeLabel ? `<code>${escapeHtml(typeLabel)}</code>` : ''}</td>
    </tr>`;
  }).join('');
}

function renderSchemaTable(schema) {
  const resolved = resolveSchema(schema);
  if (!resolved) return '';
  if (resolved.variants?.length) {
    return `<p class="apidocs-hint">联合类型：${resolved.variants.map(v => `<code>${escapeHtml(v)}</code>`).join(' / ')}</p>`;
  }
  if (!resolved.properties?.length) {
    return resolved.name ? `<p class="apidocs-hint">请求体：<code>${escapeHtml(resolved.name)}</code></p>` : '';
  }
  const title = resolved.name ? `<code>${escapeHtml(resolved.name)}</code>` : '内联对象';
  return `
    <p class="apidocs-hint">${title}</p>
    <table class="apidocs-table">
      <thead><tr><th>字段</th><th>类型</th><th>说明</th></tr></thead>
      <tbody>${resolved.properties.map(prop => `<tr>
        <td class="apidocs-param-name"><code>${escapeHtml(prop.name)}</code>${prop.required ? '<span class="apidocs-required">必填</span>' : ''}</td>
        <td class="apidocs-param-type"><code>${escapeHtml(String(prop.type))}</code></td>
        <td class="apidocs-param-desc">${escapeHtml(String(prop.description || ''))}</td>
      </tr>`).join('')}</tbody>
    </table>`;
}

/** 右侧：当前接口的详情。 */
function renderOperationDetail(op) {
  if (!op) {
    return uiEmptyState({
      iconName: 'search',
      title: '选择一个接口',
      description: '左侧目录里点任一接口，这里会显示参数、请求体、响应与 curl。',
    });
  }
  const params = op.parameters.filter(param => param.in !== 'header');
  const schema = op.requestBody?.content?.['application/json']?.schema;

  return `
    <div class="apidocs-detail-head">
      <div class="apidocs-detail-title-row">
        <span class="http-method http-method-${op.method}">${op.method.toUpperCase()}</span>
        <code class="apidocs-detail-path">${escapeHtml(op.path)}</code>
      </div>
      ${op.summary ? `<p class="apidocs-detail-summary">${escapeHtml(op.summary)}</p>` : ''}
      ${op.description && op.description !== op.summary
        ? `<p class="apidocs-detail-desc">${escapeHtml(op.description)}</p>` : ''}
      <div class="apidocs-detail-meta">
        <span class="badge badge-gray">${escapeHtml(op.tags[0])}</span>
        <span class="apidocs-meta-item">鉴权：<code>Authorization: Bearer &lt;API_KEY&gt;</code></span>
      </div>
    </div>

    ${params.length ? `<section class="apidocs-block">
      <h3 class="apidocs-block-title">参数</h3>
      <table class="apidocs-table">
        <thead><tr><th>名称</th><th>类型</th><th>位置</th><th>说明</th></tr></thead>
        <tbody>${params.map(renderParamRow).join('')}</tbody>
      </table>
    </section>` : ''}

    ${schema ? `<section class="apidocs-block">
      <h3 class="apidocs-block-title">请求体 <span class="apidocs-muted">application/json</span></h3>
      ${renderSchemaTable(schema)}
    </section>` : ''}

    ${Object.keys(op.responses || {}).length ? `<section class="apidocs-block">
      <h3 class="apidocs-block-title">响应</h3>
      <table class="apidocs-table">
        <thead><tr><th>状态</th><th>说明</th><th>类型</th></tr></thead>
        <tbody>${renderResponseRows(op.responses)}</tbody>
      </table>
    </section>` : ''}

    <section class="apidocs-block">
      <h3 class="apidocs-block-title">示例</h3>
      <pre class="apidocs-curl">${escapeHtml(curlFor(op))}</pre>
      <button class="btn btn-sm" data-action="copy-curl" data-path="${escapeHtml(op.path)}" data-method="${op.method}">
        ${icon('copy', { size: 12 })}复制 curl
      </button>
    </section>`;
}

/** 左侧：搜索 + 分组目录。 */
function renderNav(operations, groups) {
  const filter = apiDocsFilter.trim().toLowerCase();
  const visible = groups
    .filter(group => !apiDocsTag || group.name === apiDocsTag)
    .map(group => ({
      name: group.name,
      ops: group.ops.filter(op => !filter
        || op.path.toLowerCase().includes(filter)
        || op.method.includes(filter)
        || op.summary.toLowerCase().includes(filter)
        || op.description.toLowerCase().includes(filter)),
    }))
    .filter(group => group.ops.length);

  const tags = groups
    .map(group => `<option value="${escapeHtml(group.name)}"${apiDocsTag === group.name ? ' selected' : ''}>${escapeHtml(group.name)}（${group.ops.length}）</option>`)
    .join('');

  const body = visible.length
    ? visible.map(group => `
      <div class="apidocs-nav-group">
        <div class="apidocs-nav-group-title">${escapeHtml(group.name)}<span class="apidocs-group-count">${group.ops.length}</span></div>
        ${group.ops.map(op => {
          const active = apiDocsSelected === opKey(op);
          return `<button class="apidocs-nav-item${active ? ' active' : ''}" data-action="select-op"
                  data-op-key="${escapeHtml(opKey(op))}" ${active ? 'aria-current="true"' : ''}>
            <span class="http-method http-method-${op.method}">${op.method.toUpperCase()}</span>
            <span class="apidocs-nav-path">${escapeHtml(op.path)}</span>
          </button>`;
        }).join('')}
      </div>`).join('')
    : '<p class="apidocs-hint">没有匹配的接口。换一个关键词，或把分组切回「全部分组」。</p>';

  return `
    <div class="apidocs-nav-head">
      <input type="search" id="apidocs-search" class="toolbar-input" placeholder="搜索路径 / 说明"
             value="${escapeHtml(apiDocsFilter)}" autocomplete="off">
      <select id="apidocs-tag" class="toolbar-select">
        <option value="">全部分组</option>
        ${tags}
      </select>
    </div>
    <div class="apidocs-nav-list" id="apidocs-nav-list">${body}</div>`;
}

function renderApiDocs() {
  const content = document.getElementById('apidocs-content');
  if (!content || !apiDocsSpec) return;
  const operations = flattenOperations(apiDocsSpec);
  const groups = groupOperations(apiDocsSpec, operations);
  const current = operations.find(op => opKey(op) === apiDocsSelected) || null;

  content.innerHTML = `
    <div class="apidocs-layout">
      <aside class="apidocs-nav" aria-label="接口目录">
        <div class="apidocs-nav-toolbar">
          ${renderNav(operations, groups)}
        </div>
        <div class="apidocs-nav-foot">共 ${operations.length} 个接口 · 规格来自 <code>/openapi.json</code></div>
      </aside>
      <article class="apidocs-main" id="apidocs-main">${renderOperationDetail(current)}</article>
    </div>`;

  const search = document.getElementById('apidocs-search');
  search?.addEventListener('input', event => {
    apiDocsFilter = event.currentTarget.value;
    renderApiDocs();
    const next = document.getElementById('apidocs-search');
    if (next) {
      next.focus();
      next.setSelectionRange(next.value.length, next.value.length);
    }
  });
  document.getElementById('apidocs-tag')?.addEventListener('change', event => {
    apiDocsTag = event.currentTarget.value;
    renderApiDocs();
  });
}

/** 本页自己的动作（与 API Key 弹窗的 DIALOG_ACTIONS 分离，避免互相污染）。 */
const APIDOCS_ACTIONS = {
  'reload-api-docs': () => loadApiDocs(),
  'select-op': el => {
    apiDocsSelected = el.dataset.opKey;
    renderApiDocs();
    // 窄屏：选中后滚到详情区，避免用户以为没反应
    document.getElementById('apidocs-main')?.scrollIntoView({ block: 'start', behavior: 'smooth' });
  },
  'copy-curl': el => {
    const op = flattenOperations(apiDocsSpec)
      .find(item => item.path === el.dataset.path && item.method === el.dataset.method);
    if (!op) return;
    navigator.clipboard.writeText(curlFor(op))
      .then(() => showToast('curl 已复制（把 $BASE / $API_KEY 换成实际值）', 'success'))
      .catch(() => showToast('复制失败，请手动选择文本', 'error'));
  },
};

document.addEventListener('click', event => {
  const target = event.target.closest('[data-action]');
  if (!target) return;
  const handler = APIDOCS_ACTIONS[target.dataset.action];
  if (handler) handler(target, event);
});
