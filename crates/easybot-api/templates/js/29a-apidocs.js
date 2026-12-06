// ─── API 文档 Tab ──────────────────────────────
// 为什么在管理后台：Swagger UI 用无 nonce 的 `<script src>` 加载，与当前 CSP
// （`script-src 'nonce-…' 'strict-dynamic'`）不兼容 —— 那条路只会白屏。
//
// 版式对齐 **Swagger UI 的观感**（用户明确要求）：单列、按 tag 分节、
// 每个接口一张卡片（左侧方法色块 + 路径 + 摘要 + 折叠箭头），展开后依次是
// Parameters / Request body（Example Value ⇄ Schema）/ Responses（状态码 + 示例）。
// 说明与字段全部来自网关自身的 `/openapi.json`。

let apiDocsSpec = null;
let apiDocsFilter = '';
const apiDocsCollapsed = new Set();   // 折叠的接口（默认全展开，和 Swagger 一致）
const apiDocsExampleMode = new Map(); // opKey → 'example' | 'schema'

const HTTP_METHOD_ORDER = ['get', 'post', 'put', 'patch', 'delete', 'head', 'options'];

const opKey = op => `${op.method} ${op.path}`;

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

/** 把 spec 拍平成「路径 × 方法」的操作列表。 */
function flattenOperations(spec) {
  const operations = [];
  for (const [path, item] of Object.entries(spec?.paths || {})) {
    for (const [method, op] of Object.entries(item || {})) {
      if (!HTTP_METHOD_ORDER.includes(method)) continue; // 跳过 parameters/summary 等键
      operations.push({
        path,
        method,
        summary: op.summary || '',
        description: op.description || '',
        tags: Array.isArray(op.tags) && op.tags.length ? op.tags : ['default'],
        parameters: op.parameters || [],
        requestBody: op.requestBody || null,
        responses: op.responses || {},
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
    .map(([name, ops]) => ({
      name,
      description: (spec?.tags || []).find(tag => tag.name === name)?.description || '',
      ops: ops.slice().sort((a, b) => a.path.localeCompare(b.path)),
    }));
}

/* ── schema 解析 / 示例值生成（Swagger 的「Example Value」）──────────── */

/** 解析 `$ref` / `allOf`，返回 {name, type, properties[], required[], variants[]}。 */
function resolveSchema(schema, depth = 0) {
  if (!schema || depth > 4) return null;
  if (schema.$ref) {
    const name = schema.$ref.split('/').pop();
    const resolved = resolveSchema(apiDocsSpec?.components?.schemas?.[name], depth + 1);
    return resolved ? { name, ...resolved } : { name, properties: [], required: [] };
  }
  if (schema.allOf) {
    const merged = { name: '', properties: [], required: [] };
    for (const part of schema.allOf) {
      const sub = resolveSchema(part, depth + 1);
      if (!sub) continue;
      merged.name = merged.name || sub.name || '';
      merged.properties.push(...(sub.properties || []));
      merged.required.push(...(sub.required || []));
    }
    return merged;
  }
  if (schema.oneOf || schema.anyOf) {
    const variants = (schema.oneOf || schema.anyOf).map(part => {
      const sub = resolveSchema(part, depth + 1);
      return sub?.name || sub?.type || 'object';
    });
    return { name: '', type: 'oneOf', properties: [], required: [], variants };
  }
  const required = schema.required || [];
  return {
    name: '',
    type: schema.type || '',
    properties: Object.entries(schema.properties || {}).map(([name, prop]) => ({
      name,
      type: prop?.$ref ? prop.$ref.split('/').pop() : (prop?.type || (prop?.items ? 'array' : 'object')),
      required: required.includes(name),
      description: prop?.description || '',
      schema: prop,
    })),
    required,
    variants: [],
  };
}

/** 按 schema 生成一段示例 JSON（Swagger「Example Value」的作用）。 */
function sampleFromSchema(schema, depth = 0) {
  const resolved = resolveSchema(schema, depth);
  if (!resolved) return null;
  if (resolved.variants?.length) return sampleFromSchema(resolveSchema(schema.oneOf?.[0] || schema.anyOf?.[0] || {}), depth + 1);
  if (resolved.properties?.length) {
    const obj = {};
    for (const prop of resolved.properties.slice(0, 24)) {
      obj[prop.name] = sampleValue(prop, depth + 1);
    }
    return obj;
  }
  if (resolved.type === 'array') return [sampleValue({ schema: schema.items }, depth + 1)];
  return sampleValue({ schema }, depth + 1);
}

function sampleValue(prop, depth) {
  const schema = prop.schema || {};
  if (prop.description && /id\b/i.test(prop.name)) return 'string';
  if (schema.example !== undefined) return schema.example;
  if (schema.enum?.length) return schema.enum[0];
  if (schema.$ref || schema.properties || schema.allOf) return sampleFromSchema(schema, depth) ?? {};
  switch (schema.type) {
    case 'integer': return 0;
    case 'number': return 0;
    case 'boolean': return false;
    case 'array': return [sampleValue({ name: prop.name, schema: schema.items || {} }, depth + 1)];
    case 'object': return {};
    default: return 'string';
  }
}

/* ── 渲染 ─────────────────────────────────────────────── */

const METHOD_TONE = {
  get: 'get', post: 'post', put: 'put', patch: 'patch', delete: 'delete', head: 'other', options: 'other',
};

function renderParamRows(params) {
  return params.map(param => {
    const type = param.schema?.type
      || (param.schema?.$ref ? param.schema.$ref.split('/').pop() : 'string');
    return `<tr>
      <td class="swagger-param-name"><code>${escapeHtml(String(param.name))}</code>${param.required
        ? '<span class="swagger-required">required</span>' : ''}</td>
      <td class="swagger-param-type">${escapeHtml(String(param.in || 'query'))}<br><code>${escapeHtml(String(type))}</code></td>
      <td class="swagger-param-desc">${escapeHtml(String(param.description || ''))}</td>
    </tr>`;
  }).join('');
}

function renderExamplePanel(op, schema, kind) {
  const key = opKey(op);
  const mode = apiDocsExampleMode.get(key) || 'example';
  const sample = mode === 'example' ? sampleFromSchema(schema) : null;
  const resolved = resolveSchema(schema);

  const schemaTable = resolved?.properties?.length
    ? `<table class="swagger-table">
        <thead><tr><th>字段</th><th>类型</th><th>说明</th></tr></thead>
        <tbody>${resolved.properties.map(prop => `<tr>
          <td class="swagger-param-name"><code>${escapeHtml(prop.name)}</code>${prop.required ? '<span class="swagger-required">required</span>' : ''}</td>
          <td class="swagger-param-type"><code>${escapeHtml(String(prop.type))}</code></td>
          <td class="swagger-param-desc">${escapeHtml(String(prop.description || ''))}</td>
        </tr>`).join('')}</tbody>
      </table>`
    : `<p class="swagger-hint">${resolved?.name ? `<code>${escapeHtml(resolved.name)}</code>` : '无字段说明'}</p>`;

  return `<div class="swagger-example">
    <div class="swagger-example-tabs" role="tablist">
      <button class="swagger-tab${mode === 'example' ? ' active' : ''}" data-action="example-mode"
              data-mode="example" data-op-key="${escapeHtml(key)}" data-panel="${kind}">Example Value</button>
      <button class="swagger-tab${mode === 'schema' ? ' active' : ''}" data-action="example-mode"
              data-mode="schema" data-op-key="${escapeHtml(key)}" data-panel="${kind}">Schema</button>
    </div>
    ${mode === 'example'
      ? `<pre class="swagger-code">${escapeHtml(JSON.stringify(sample ?? {}, null, 2))}</pre>`
      : schemaTable}
  </div>`;
}

function renderOperation(op) {
  const key = opKey(op);
  const collapsed = apiDocsCollapsed.has(key);
  const params = op.parameters.filter(param => param.in !== 'header');
  const requestSchema = op.requestBody?.content?.['application/json']?.schema
    || op.requestBody?.content?.['*/*']?.schema;
  const responses = Object.entries(op.responses || {});

  return `<div class="swagger-op${collapsed ? ' collapsed' : ''}">
    <button class="swagger-op-head" data-action="toggle-op" data-op-key="${escapeHtml(key)}"
            aria-expanded="${!collapsed}">
      <span class="swagger-method swagger-method-${METHOD_TONE[op.method] || 'other'}">${op.method.toUpperCase()}</span>
      <code class="swagger-path">${escapeHtml(op.path)}</code>
      <span class="swagger-summary">${escapeHtml(op.summary || '')}</span>
      <span class="swagger-chevron">${icon('chevronRight', { size: 14 })}</span>
    </button>
    <div class="swagger-op-body">
      ${op.description ? `<div class="swagger-op-desc">${escapeHtml(op.description)}</div>` : ''}
      <div class="swagger-op-meta">Authorization: Bearer &lt;API_KEY&gt;</div>

      ${params.length ? `<div class="swagger-section">
        <div class="swagger-section-title">Parameters</div>
        <table class="swagger-table">
          <thead><tr><th>Name</th><th>In / Type</th><th>Description</th></tr></thead>
          <tbody>${renderParamRows(params)}</tbody>
        </table>
      </div>` : ''}

      ${requestSchema ? `<div class="swagger-section">
        <div class="swagger-section-title">Request body <span class="swagger-required">required</span></div>
        ${renderExamplePanel(op, requestSchema, 'request')}
      </div>` : ''}

      ${responses.length ? `<div class="swagger-section">
        <div class="swagger-section-title">Responses</div>
        <table class="swagger-table swagger-responses">
          <thead><tr><th>Code</th><th>Description</th><th>Example</th></tr></thead>
          <tbody>${responses.map(([code, response]) => {
            const schema = response?.content?.['application/json']?.schema;
            const sample = schema ? sampleFromSchema(schema) : null;
            return `<tr>
              <td class="swagger-code-cell"><span class="swagger-status${code.startsWith('2') ? ' ok' : ''}">${escapeHtml(code)}</span></td>
              <td class="swagger-param-desc">${escapeHtml(String(response?.description || ''))}</td>
              <td class="swagger-example-cell">${sample
                ? `<pre class="swagger-code swagger-code-inline">${escapeHtml(JSON.stringify(sample, null, 2))}</pre>`
                : '<span class="swagger-hint">—</span>'}</td>
            </tr>`;
          }).join('')}</tbody>
        </table>
      </div>` : ''}

      <div class="swagger-section">
        <div class="swagger-section-title">cURL</div>
        <pre class="swagger-code">${escapeHtml(curlFor(op))}</pre>
        <button class="btn btn-sm" data-action="copy-curl" data-path="${escapeHtml(op.path)}" data-method="${op.method}">
          ${icon('copy', { size: 12 })}复制
        </button>
      </div>
    </div>
  </div>`;
}

function curlFor(op) {
  const parts = [
    `curl -X ${op.method.toUpperCase()} "$BASE${op.path}"`,
    '-H "Authorization: Bearer $API_KEY"',
  ];
  if (op.requestBody) parts.push('-H "Content-Type: application/json" -d \'{...}\'');
  return parts.join(' \\\n  ');
}

function renderApiDocs() {
  const content = document.getElementById('apidocs-content');
  if (!content || !apiDocsSpec) return;
  const operations = flattenOperations(apiDocsSpec);
  const groups = groupOperations(apiDocsSpec, operations);
  const filter = apiDocsFilter.trim().toLowerCase();

  const visible = groups.map(group => ({
    ...group,
    ops: group.ops.filter(op => !filter
      || op.path.toLowerCase().includes(filter)
      || op.method.includes(filter)
      || op.summary.toLowerCase().includes(filter)
      || op.description.toLowerCase().includes(filter)),
  })).filter(group => group.ops.length);

  const shown = visible.reduce((sum, group) => sum + group.ops.length, 0);

  content.innerHTML = `
    <div class="swagger-page">
      <div class="swagger-toolbar">
        <input type="search" id="apidocs-search" class="swagger-filter" placeholder="Filter by path or description"
               value="${escapeHtml(apiDocsFilter)}" autocomplete="off" aria-label="过滤接口">
        <span class="swagger-count">${shown}/${operations.length}</span>
        <button class="btn btn-sm" data-action="expand-all-ops">Expand all</button>
        <button class="btn btn-sm" data-action="collapse-all-ops">Collapse all</button>
        <a class="btn btn-sm" href="/docs" target="_blank" rel="noopener">${icon('book', { size: 12 })}文档中心</a>
      </div>
      ${visible.length ? visible.map(group => `
        <section class="swagger-tag-block">
          <h3 class="swagger-tag">${escapeHtml(group.name)}</h3>
          ${group.description ? `<p class="swagger-tag-desc">${escapeHtml(group.description)}</p>` : ''}
          ${group.ops.map(renderOperation).join('')}
        </section>`).join('')
        : uiEmptyState({
          iconName: 'search',
          title: '没有匹配的接口',
          description: '换一个关键词试试，例如 bots / messages / sessions。',
        })}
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
}

/** 本页动作（与 API Key 弹窗的 DIALOG_ACTIONS 分离，避免互相污染）。 */
const APIDOCS_ACTIONS = {
  'reload-api-docs': () => loadApiDocs(),
  'toggle-op': el => {
    const key = el.dataset.opKey;
    if (apiDocsCollapsed.has(key)) apiDocsCollapsed.delete(key);
    else apiDocsCollapsed.add(key);
    renderApiDocs();
  },
  'expand-all-ops': () => {
    apiDocsCollapsed.clear();
    renderApiDocs();
  },
  'collapse-all-ops': () => {
    for (const op of flattenOperations(apiDocsSpec)) apiDocsCollapsed.add(opKey(op));
    renderApiDocs();
  },
  'example-mode': el => {
    apiDocsExampleMode.set(el.dataset.opKey, el.dataset.mode);
    renderApiDocs();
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
