// ─── API 文档 Tab ──────────────────────────────
// 为什么放在管理后台：Swagger UI（utoipa）用无 nonce 的 `<script src>` 加载，
// 与当前 CSP（`script-src 'nonce-…' 'strict-dynamic'`）不兼容 —— 那条路只会白屏。
// 这里用自带样式的 JS 渲染 `GET /openapi.json`：既保住 nonce-CSP，
// 又让「接口清单」只对已认证的管理会话可见（减少公网攻击面）。

let apiDocsSpec = null;
let apiDocsFilter = '';
let apiDocsTag = '';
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
    const res = await fetch('/openapi.json', {
      headers: { 'Authorization': `Bearer ${apiKey}` },
    });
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
      const tags = Array.isArray(op.tags) && op.tags.length ? op.tags : ['未分类'];
      operations.push({
        path,
        method,
        summary: op.summary || op.description || '',
        tags,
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
    .map(([name, ops]) => ({ name, ops: ops.sort((a, b) => a.path.localeCompare(b.path)) }));
}

function curlFor(op) {
  const parts = [
    `curl -X ${op.method.toUpperCase()} "$BASE${op.path}"`,
    '-H "Authorization: Bearer $API_KEY"',
  ];
  if (op.requestBody) parts.push('-H "Content-Type: application/json" -d \'{...}\'');
  return parts.join(' \\\n  ');
}

function renderOperation(op) {
  const key = `${op.method} ${op.path}`;
  const expanded = apiDocsExpanded.has(key);
  const params = op.parameters.filter(param => param.in !== 'header');
  const schemaRef = op.requestBody?.content?.['application/json']?.schema;
  const requestHint = schemaRef
    ? (schemaRef.$ref ? schemaRef.$ref.split('/').pop() : (schemaRef.type || 'object'))
    : '';
  const responseCodes = Object.keys(op.responses || {}).sort();

  const detail = expanded ? `
    <div class="apidocs-detail">
      ${params.length ? `<div class="apidocs-detail-block">
        <div class="apidocs-detail-title">参数</div>
        ${params.map(param => `<div class="apidocs-param">
          <code>${escapeHtml(String(param.name))}</code>
          <span class="apidocs-param-in">${escapeHtml(String(param.in))}</span>
          ${param.required ? '<span class="apidocs-required">必填</span>' : ''}
          <span class="apidocs-param-desc">${escapeHtml(String(param.description || (param.schema && param.schema.type) || ''))}</span>
        </div>`).join('')}
      </div>` : ''}
      ${requestHint ? `<div class="apidocs-detail-block">
        <div class="apidocs-detail-title">请求体</div>
        <div class="apidocs-param"><code>${escapeHtml(requestHint)}</code>
          <span class="apidocs-param-desc">application/json</span></div>
      </div>` : ''}
      <div class="apidocs-detail-block">
        <div class="apidocs-detail-title">响应</div>
        <div class="apidocs-param">${responseCodes.map(code => `<code class="apidocs-status${code.startsWith('2') ? ' ok' : ''}">${escapeHtml(code)}</code>`).join(' ')}</div>
      </div>
      <div class="apidocs-detail-block">
        <div class="apidocs-detail-title">curl</div>
        <pre class="apidocs-curl">${escapeHtml(curlFor(op))}</pre>
        <button class="btn btn-sm" data-action="copy-curl" data-path="${escapeHtml(op.path)}" data-method="${op.method}">
          ${icon('copy', { size: 12 })}复制
        </button>
      </div>
    </div>` : '';

  return `<div class="apidocs-op${expanded ? ' expanded' : ''}">
    <button class="apidocs-op-head" data-action="toggle-op" data-op-key="${escapeHtml(key)}" aria-expanded="${expanded}">
      <span class="http-method http-method-${op.method}">${op.method.toUpperCase()}</span>
      <code class="apidocs-path">${escapeHtml(op.path)}</code>
      <span class="apidocs-summary">${escapeHtml(op.summary)}</span>
      <span class="apidocs-chevron">${icon('chevronRight', { size: 13 })}</span>
    </button>
    ${detail}
  </div>`;
}

function renderApiDocs() {
  const content = document.getElementById('apidocs-content');
  if (!content || !apiDocsSpec) return;
  const operations = flattenOperations(apiDocsSpec);
  const groups = groupOperations(apiDocsSpec, operations);

  const filter = apiDocsFilter.trim().toLowerCase();
  const visible = groups
    .filter(group => !apiDocsTag || group.name === apiDocsTag)
    .map(group => ({
      name: group.name,
      ops: group.ops.filter(op => !filter
        || op.path.toLowerCase().includes(filter)
        || op.method.includes(filter)
        || op.summary.toLowerCase().includes(filter)),
    }))
    .filter(group => group.ops.length);

  const shown = visible.reduce((sum, group) => sum + group.ops.length, 0);
  const tagOptions = groups
    .map(group => `<option value="${escapeHtml(group.name)}"${apiDocsTag === group.name ? ' selected' : ''}>${escapeHtml(group.name)}（${group.ops.length}）</option>`)
    .join('');

  content.innerHTML = `
    <div class="toolbar-row apidocs-toolbar">
      <input type="search" id="apidocs-search" class="toolbar-input" placeholder="搜索路径或说明，例如 messages / send"
             value="${escapeHtml(apiDocsFilter)}" autocomplete="off">
      <select id="apidocs-tag" class="toolbar-select" style="width:200px">
        <option value="">全部分组</option>
        ${tagOptions}
      </select>
      <span class="toolbar-spacer"></span>
      <span class="toolbar-selection">${shown}/${operations.length} 个接口</span>
      <button class="btn btn-sm" data-action="expand-all-ops">展开全部</button>
      <button class="btn btn-sm" data-action="collapse-all-ops">收起全部</button>
      <a class="btn btn-sm" href="/docs" target="_blank" rel="noopener">${icon('book', { size: 12 })}阅读文档</a>
    </div>
    ${visible.length ? visible.map(group => `
      <section class="apidocs-group">
        <h3 class="apidocs-group-title">${escapeHtml(group.name)}
          <span class="apidocs-group-count">${group.ops.length}</span>
        </h3>
        ${group.ops.map(renderOperation).join('')}
      </section>`).join('')
      : uiEmptyState({
        iconName: 'search',
        title: '没有匹配的接口',
        description: '换一个关键词，或把分组切回「全部分组」。',
      })}
  `;

  const search = document.getElementById('apidocs-search');
  search?.addEventListener('input', event => {
    apiDocsFilter = event.currentTarget.value;
    renderApiDocs();
    // 重新渲染后恢复焦点与光标位置（否则每敲一个字都要重新点输入框）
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
  'toggle-op': el => {
    const key = el.dataset.opKey;
    if (apiDocsExpanded.has(key)) apiDocsExpanded.delete(key);
    else apiDocsExpanded.add(key);
    renderApiDocs();
  },
  'expand-all-ops': () => {
    for (const op of flattenOperations(apiDocsSpec)) apiDocsExpanded.add(`${op.method} ${op.path}`);
    renderApiDocs();
  },
  'collapse-all-ops': () => {
    apiDocsExpanded.clear();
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
