// ─── API 文档 Tab ──────────────────────────────
// 为什么在管理后台：Swagger UI 用无 nonce 的 `<script src>` 加载，与当前 CSP
// （`script-src 'nonce-…' 'strict-dynamic'`）不兼容 —— 那条路只会白屏。
//
// 版式与交互对齐 **Swagger UI**：单列、按 tag 分节、每个接口一张卡片
// （实心方法色块 + 路径 + 摘要 + 折叠），展开后是 Parameters /
// Request body（Example Value ⇄ Schema）/ Responses，并且支持
// **Try it out → Execute** 直接发请求（用当前管理会话的 key，同源 fetch）。
//
// 注意：Execute 是真实请求，POST/PUT/PATCH/DELETE 会修改服务端数据 —— 页面上有显式提示。

let apiDocsSpec = null;
let apiDocsFilter = '';
const apiDocsCollapsed = new Set();      // 折叠的接口（默认全展开）
const apiDocsExampleMode = new Map();    // opKey → 'example' | 'schema'
const apiDocsTryOut = new Set();         // 处于 Try it out 的接口
const apiDocsInputs = new Map();         // opKey → { 'path:x': v, 'query:y': v, body: '...' }
const apiDocsResults = new Map();        // opKey → { status, ms, text, url, method, curl }

const HTTP_METHOD_ORDER = ['get', 'post', 'put', 'patch', 'delete', 'head', 'options'];
const MUTATING_METHODS = new Set(['post', 'put', 'patch', 'delete']);

const opKey = op => `${op.method} ${op.path}`;

document.getElementById('apidocs-refresh')?.addEventListener('click', async event => {
  const button = event.currentTarget;
  if (!beginAction('apidocs-refresh', button, t('刷新中...'))) return;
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
  loading.innerHTML = t('加载中...');
  content.style.display = 'none';
  try {
    const res = await fetch('/openapi.json', { headers: { 'Authorization': `Bearer ${apiKey}` } });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    apiDocsSpec = await res.json();
    // 默认全部折叠（接口多时一屏能扫到 tag 与路径）；用户可「展开全部」或逐个点开
    apiDocsCollapsed.clear();
    for (const op of flattenOperations(apiDocsSpec)) apiDocsCollapsed.add(opKey(op));
    renderApiDocs();
    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (error) {
    loading.innerHTML = tf`加载失败: ${escapeHtml(error.message)}`;
    const retry = document.createElement('button');
    retry.className = 'btn btn-sm';
    retry.dataset.action = 'reload-api-docs';
    retry.textContent = t('重试');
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

function sampleFromSchema(schema, depth = 0) {
  if (depth > 4 || !schema) return null;
  const resolved = resolveSchema(schema, depth);
  if (!resolved) return null;
  if (resolved.variants?.length) {
    return sampleFromSchema(schema.oneOf?.[0] || schema.anyOf?.[0] || {}, depth + 1);
  }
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

function sampleValue(prop, depth = 0) {
  const schema = prop.schema || {};
  if (schema.example !== undefined) return schema.example;
  if (schema.enum?.length) return schema.enum[0];
  if (schema.$ref || schema.properties || schema.allOf) return sampleFromSchema(schema, depth) ?? {};
  switch (schema.type) {
    case 'integer': return 0;
    case 'number': return 0;
    case 'boolean': return false;
    case 'array': return [sampleValue({ schema: schema.items || {} }, depth + 1)];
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
    ? th`<table class="swagger-table">
        <thead><tr><th>字段</th><th>类型</th><th>说明</th></tr></thead>
        <tbody>${resolved.properties.map(prop => `<tr>
          <td class="swagger-param-name"><code>${escapeHtml(prop.name)}</code>${prop.required ? '<span class="swagger-required">required</span>' : ''}</td>
          <td class="swagger-param-type"><code>${escapeHtml(String(prop.type))}</code></td>
          <td class="swagger-param-desc">${escapeHtml(String(prop.description || ''))}</td>
        </tr>`).join('')}</tbody>
      </table>`
    : `<p class="swagger-hint">${resolved?.name ? `<code>${escapeHtml(resolved.name)}</code>` : t('无字段说明')}</p>`;

  return th`<div class="swagger-example">
    <div class="swagger-example-tabs" role="tablist">
      <button class="swagger-tab${mode === 'example' ? ' active' : ''}" data-action="example-mode"
              data-mode="example" data-op-key="${escapeHtml(key)}">示例</button>
      <button class="swagger-tab${mode === 'schema' ? ' active' : ''}" data-action="example-mode"
              data-mode="schema" data-op-key="${escapeHtml(key)}">字段结构</button>
    </div>
    ${mode === 'example'
      ? `<pre class="swagger-code">${escapeHtml(JSON.stringify(sample ?? {}, null, 2))}</pre>`
      : schemaTable}
  </div>`;
}

/** 请求体的示例文本（Try it out 的初始值）。 */
function defaultBodyFor(op) {
  const schema = op.requestBody?.content?.['application/json']?.schema;
  if (!schema) return '';
  return JSON.stringify(sampleFromSchema(schema) ?? {}, null, 2);
}

function tryOutKey(op, kind, name) {
  return `${kind}:${name}`;
}

function renderTryOutForm(op) {
  const key = opKey(op);
  const saved = apiDocsInputs.get(key) || {};
  const pathParams = op.parameters.filter(param => param.in === 'path');
  const queryParams = op.parameters.filter(param => param.in === 'query');
  const bodyEnabled = !!op.requestBody;
  const bodyDefault = defaultBodyFor(op);
  const bodyValue = saved.body ?? bodyDefault;

  const field = (kind, param) => {
    const fieldKey = tryOutKey(op, kind, param.name);
    const value = saved[fieldKey] ?? (param.schema?.default ?? '');
    return `<label class="swagger-tryout-field">
      <span class="swagger-tryout-label"><code>${escapeHtml(String(param.name))}</code>
        ${param.required ? '<span class="swagger-required">required</span>' : ''}
        <span class="swagger-tryout-in">${escapeHtml(String(param.in))}</span></span>
      <input type="${/id$/i.test(String(param.name)) ? 'text' : 'text'}" class="swagger-tryout-input"
             data-tryout-key="${escapeHtml(fieldKey)}" data-op-key="${escapeHtml(key)}"
             value="${escapeHtml(String(value))}" placeholder="${escapeHtml(String(param.description || param.name))}"
             autocomplete="off" spellcheck="false">
    </label>`;
  };

  return th`<div class="swagger-tryout">
    <div class="swagger-tryout-title">
      ${icon('play', { size: 12 })}调试
      ${MUTATING_METHODS.has(op.method)
        ? thc('<span class="swagger-tryout-warn">该请求会真实修改服务端数据</span>')
        : thc('<span class="swagger-tryout-hint">以当前管理会话的 API Key 发起真实请求</span>')}
    </div>
    ${pathParams.length ? th`<div class="swagger-tryout-group"><div class="swagger-tryout-group-title">路径参数</div>
      ${pathParams.map(param => field('path', param)).join('')}</div>` : ''}
    ${queryParams.length ? th`<div class="swagger-tryout-group"><div class="swagger-tryout-group-title">查询参数</div>
      ${queryParams.map(param => field('query', param)).join('')}</div>` : ''}
    ${bodyEnabled ? th`<div class="swagger-tryout-group">
      <div class="swagger-tryout-group-title">请求体 <span class="swagger-tryout-in">application/json</span></div>
      <textarea class="swagger-tryout-body" rows="8" spellcheck="false"
                data-tryout-key="body" data-op-key="${escapeHtml(key)}">${escapeHtml(bodyValue)}</textarea>
    </div>` : ''}
    <div class="swagger-tryout-actions">
      <button class="btn btn-sm btn-primary" data-action="execute-op" data-op-key="${escapeHtml(key)}">
        ${icon('play', { size: 12 })}执行
      </button>
      <button class="btn btn-sm" data-action="cancel-tryout" data-op-key="${escapeHtml(key)}">Cancel</button>
      <span class="swagger-tryout-hint">同源请求 · Key 取自当前登录会话</span>
    </div>
    <div class="swagger-tryout-result" id="tryout-result-${escapeHtml(key)}"></div>
  </div>`;
}

function renderTryOutResult(op) {
  const key = opKey(op);
  const result = apiDocsResults.get(key);
  if (!result) return '';
  if (result.error) {
    return `<div class="swagger-result bad">
      <div class="swagger-result-head"><span class="swagger-status">ERR</span>
        <code>${escapeHtml(result.method)} ${escapeHtml(result.url)}</code></div>
      <pre class="swagger-code">${escapeHtml(result.error)}</pre>
    </div>`;
  }
  let pretty = result.text;
  try {
    pretty = JSON.stringify(JSON.parse(result.text), null, 2);
  } catch (_) { /* 非 JSON 原样显示 */ }
  const ok = result.status >= 200 && result.status < 300;
  return th`<div class="swagger-result ${ok ? 'ok' : 'bad'}">
    <div class="swagger-result-head">
      <span class="swagger-status${ok ? ' ok' : ''}">${result.status}</span>
      <code>${escapeHtml(result.method)} ${escapeHtml(result.url)}</code>
      <span class="swagger-result-ms">${result.ms} ms</span>
    </div>
    <div class="swagger-result-label">响应内容</div>
    <pre class="swagger-code">${escapeHtml(pretty || t('(空)'))}</pre>
    <div class="swagger-result-label">cURL</div>
    <pre class="swagger-code swagger-code-inline">${escapeHtml(result.curl)}</pre>
  </div>`;
}

function renderOperation(op) {
  const key = opKey(op);
  const collapsed = apiDocsCollapsed.has(key);
  const params = op.parameters.filter(param => param.in !== 'header' && param.in !== 'path' && param.in !== 'query');
  const allParams = op.parameters.filter(param => param.in !== 'header');
  const requestSchema = op.requestBody?.content?.['application/json']?.schema
    || op.requestBody?.content?.['*/*']?.schema;
  const responses = Object.entries(op.responses || {});
  const tryOut = apiDocsTryOut.has(key);

  return th`<div class="swagger-op${collapsed ? ' collapsed' : ''}">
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

      ${allParams.length ? th`<div class="swagger-section">
        <div class="swagger-section-title">参数 <span class="swagger-muted">Parameters</span></div>
        <table class="swagger-table">
          <thead><tr><th>名称</th><th>位置 / 类型</th><th>说明</th></tr></thead>
          <tbody>${renderParamRows(allParams)}</tbody>
        </table>
      </div>` : ''}

      ${requestSchema ? th`<div class="swagger-section">
        <div class="swagger-section-title">请求体 <span class="swagger-muted">Request body</span> <span class="swagger-required">必填</span></div>
        ${renderExamplePanel(op, requestSchema, 'request')}
      </div>` : ''}

      ${responses.length ? th`<div class="swagger-section">
        <div class="swagger-section-title">响应 <span class="swagger-muted">Responses</span></div>
        <table class="swagger-table swagger-responses">
          <thead><tr><th>状态码</th><th>说明</th><th>示例</th></tr></thead>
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
        <div class="swagger-section-actions">
          <button class="btn btn-sm" data-action="toggle-tryout" data-op-key="${escapeHtml(key)}">
            ${icon('play', { size: 12 })}${tryOut ? t('收起调试') : t('调试（Try it out）')}
          </button>
          <button class="btn btn-sm" data-action="copy-curl" data-path="${escapeHtml(op.path)}"
                  data-method="${op.method}">${icon('copy', { size: 12 })}复制 cURL</button>
        </div>
        ${tryOut ? renderTryOutForm(op) : ''}
        ${renderTryOutResult(op)}
        ${tryOut ? '' : `<pre class="swagger-code">${escapeHtml(curlFor(op))}</pre>`}
      </div>

      ${params.length ? th`<div class="swagger-section">
        <div class="swagger-section-title">其它参数</div>
        <table class="swagger-table">
          <thead><tr><th>名称</th><th>位置 / 类型</th><th>说明</th></tr></thead>
          <tbody>${renderParamRows(params)}</tbody>
        </table>
      </div>` : ''}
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

/** 真正执行一次请求（Try it out → Execute）。 */
async function executeOperation(op, button) {
  const key = opKey(op);
  const saved = apiDocsInputs.get(key) || {};
  const actionKey = `execute-op:${key}`;
  if (!beginAction(actionKey, button, t('执行中...'))) return;
  try {
    let path = op.path.replace(/\{([^}]+)\}/g, (_, name) => {
      const value = saved[tryOutKey(op, 'path', name)] ?? '';
      return encodeURIComponent(value);
    });
    const query = new URLSearchParams();
    for (const param of op.parameters.filter(item => item.in === 'query')) {
      const value = saved[tryOutKey(op, 'query', param.name)];
      if (value !== undefined && value !== '') query.set(param.name, value);
    }
    if (query.toString()) path += '?' + query.toString();

    const method = op.method.toUpperCase();
    const headers = { Authorization: `Bearer ${apiKey}` };
    let body;
    let bodyText;
    if (op.requestBody && method !== 'GET' && method !== 'HEAD') {
      bodyText = saved.body ?? defaultBodyFor(op);
      headers['Content-Type'] = 'application/json';
      body = bodyText;
    }

    const started = performance.now();
    const response = await fetch(path, { method, headers, body });
    const text = await response.text();
    const ms = Math.round(performance.now() - started);

    apiDocsResults.set(key, {
      status: response.status,
      ms,
      text,
      url: path,
      method,
      curl: [
        `curl -X ${method} "$BASE${path}"`,
        `-H "Authorization: Bearer $API_KEY"`,
        bodyText ? `-H "Content-Type: application/json" -d '${bodyText}'` : '',
      ].filter(Boolean).join(' \\\n  '),
    });
    renderApiDocs();
    showToast(`${method} ${path} → ${response.status}`, response.ok ? 'success' : 'warning');
  } catch (error) {
    apiDocsResults.set(key, {
      error: String(error.message || error),
      url: op.path,
      method: op.method.toUpperCase(),
    });
    renderApiDocs();
    showToast(t('请求失败: ') + (error.message || error), 'error');
  } finally {
    endAction(actionKey, button);
  }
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

  content.innerHTML = th`
    <div class="swagger-page">
      <div class="swagger-toolbar">
        <input type="search" id="apidocs-search" class="swagger-filter search-input"
               placeholder="过滤接口（路径 / 说明）"
               value="${escapeHtml(apiDocsFilter)}" autocomplete="off" aria-label="过滤接口">
        <span class="swagger-count">${shown}/${operations.length}</span>
        <button class="btn btn-sm" data-action="expand-all-ops">展开全部</button>
        <button class="btn btn-sm" data-action="collapse-all-ops">收起全部</button>
      </div>
      ${visible.length ? visible.map(group => `
        <section class="swagger-tag-block">
          <h3 class="swagger-tag">${escapeHtml(group.name)}</h3>
          ${group.description ? `<p class="swagger-tag-desc">${escapeHtml(group.description)}</p>` : ''}
          ${group.ops.map(renderOperation).join('')}
        </section>`).join('')
        : uiEmptyState({
          iconName: 'search',
          title: t('没有匹配的接口'),
          description: t('换一个关键词试试，例如 bots / messages / sessions。'),
        })}
      ${renderSpecPanel()}
    </div>`;

  const specPanel = document.getElementById('apidocs-spec-panel');
  if (specPanel) {
    specPanel.addEventListener('toggle', () => {
      if (specPanel.open) hydrateSpecPanel();
    });
    if (specPanel.open) hydrateSpecPanel();
  }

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

  // Try it out 的输入值要跨重渲染保留，否则每次操作都清空
  content.querySelectorAll('[data-tryout-key]').forEach(field => {
    field.addEventListener('input', event => {
      const opId = event.currentTarget.dataset.opKey;
      const store = apiDocsInputs.get(opId) || {};
      store[event.currentTarget.dataset.tryoutKey] = event.currentTarget.value;
      apiDocsInputs.set(opId, store);
    });
  });
}

/** 本页动作（与 API Key 弹窗的 DIALOG_ACTIONS 分离，避免互相污染）。 */
/**
 * OpenAPI 规格面板（页面底部）。
 *
 * 为什么要放在文档页：用户接第一行代码时最需要的是**机器可读的规格** ——
 * `openapi-generator-cli` / `oapi-codegen` / Postman 导入都吃这一份，
 * 有了它就不用照着文档手抄接口签名（这是接入成本最高的一步）。
 *
 * 正文（几百 KB）**懒加载**：`renderApiDocs()` 每次输入过滤词都会重渲染，
 * 无条件塞进 DOM 会明显卡顿，所以只在用户展开时填。
 */
function renderSpecPanel() {
  const info = apiDocsSpec?.info || {};
  const version = info.version || 'unknown';
  const count = flattenOperations(apiDocsSpec).length;
  return th`
    <details class="swagger-spec" id="apidocs-spec-panel">
      <summary>OpenAPI 规格 · <code>openapi.json</code>（v${escapeHtml(String(version))}，${count} 个操作）</summary>
      <div class="swagger-spec-hint">
        用于生成客户端 SDK / 导入 Postman。示例：
        <code>openapi-generator-cli generate -i openapi.json -g python -o ./sdk</code>
      </div>
      <div class="swagger-spec-actions">
        <button class="btn btn-sm" data-action="copy-spec">${icon('copy', { size: 12 })}复制</button>
        <button class="btn btn-sm" data-action="download-spec">${icon('download', { size: 12 })}下载 openapi.json</button>
      </div>
      <pre class="swagger-spec-body" id="apidocs-spec-body"></pre>
    </details>`;
}

/** 展开时才把正文填进去（只填一次）。 */
function hydrateSpecPanel() {
  const panel = document.getElementById('apidocs-spec-panel');
  const body = document.getElementById('apidocs-spec-body');
  if (!panel || !body || !apiDocsSpec) return;
  if (body.textContent) return;
  body.textContent = JSON.stringify(apiDocsSpec, null, 2);
}

/** 规格文本（复制/下载共用同一个来源，避免两处格式不一致）。 */
function apiDocsSpecText() {
  return JSON.stringify(apiDocsSpec || {}, null, 2);
}

function downloadApiDocsSpec() {
  const blob = new Blob([apiDocsSpecText()], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = 'easybot-openapi.json';
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
  showToast(t('已下载 openapi.json（可直接用于生成 SDK）'), 'success');
}

const APIDOCS_ACTIONS = {
  'reload-api-docs': () => loadApiDocs(),
  'copy-spec': el => {
    if (!apiDocsSpec) {
      showToast(t('规格还没加载完成'), 'error');
      return;
    }
    copyWithFeedback(el, apiDocsSpecText(), t('已复制'));
  },
  'download-spec': () => {
    if (!apiDocsSpec) {
      showToast(t('规格还没加载完成'), 'error');
      return;
    }
    downloadApiDocsSpec();
  },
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
  'toggle-tryout': el => {
    const key = el.dataset.opKey;
    if (apiDocsTryOut.has(key)) {
      apiDocsTryOut.delete(key);
      apiDocsResults.delete(key);
    } else {
      apiDocsTryOut.add(key);
      apiDocsCollapsed.delete(key); // 展开，否则看不到表单
    }
    renderApiDocs();
  },
  'cancel-tryout': el => {
    const key = el.dataset.opKey;
    apiDocsTryOut.delete(key);
    apiDocsResults.delete(key);
    renderApiDocs();
  },
  'execute-op': el => {
    const op = flattenOperations(apiDocsSpec).find(item => opKey(item) === el.dataset.opKey);
    if (op) executeOperation(op, el);
  },
  'copy-curl': el => {
    const op = flattenOperations(apiDocsSpec)
      .find(item => item.path === el.dataset.path && item.method === el.dataset.method);
    if (!op) return;
    copyTextToClipboard(curlFor(op))
      .then(() => showToast(t('curl 已复制（把 $BASE / $API_KEY 换成实际值）'), 'success'))
      .catch(() => showToast(t('复制失败，请手动选择文本'), 'error'));
  },
};

document.addEventListener('click', event => {
  const target = event.target.closest('[data-action]');
  if (!target) return;
  const handler = APIDOCS_ACTIONS[target.dataset.action];
  if (handler) handler(target, event);
});
