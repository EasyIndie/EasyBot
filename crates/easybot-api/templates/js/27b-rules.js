// ─── Rules Tab（声明式规则包：Guard / Transform / Observe；E13 / #276）──
//
// 页面结构：
//   顶部统计卡（规则包 / 已启用 / 规则总数 / 最近命中）
//   → 解析错误（若有）
//   → 规则包表（模式 / 失败策略 / 规则数 / 所属插件 / 状态 / 启停）
//   → 安装示例提示（跳转插件页）
//   → 命中日志（按规则包 / 条数筛选，刷新）

// 页面级 UI 状态（页签重新加载时保留筛选条件）
let rulesUi = { packs: [], pluginState: {}, packFilter: '', hitLimit: 100 };

function ruleModeLabel(mode) {
  if (mode === 'guard') return t('守卫');
  if (mode === 'transform') return t('改写');
  if (mode === 'observe') return t('观察');
  return String(mode || '');
}

function ruleModeBadge(mode) {
  const tone = mode === 'guard' ? 'badge-yellow' : mode === 'transform' ? 'badge-blue' : 'badge-gray';
  return `<span class="badge ${tone}">${escapeHtml(ruleModeLabel(mode))}</span>`;
}

function ruleDirectionLabel(direction) {
  if (direction === 'inbound') return t('入站');
  if (direction === 'outbound') return t('出站');
  return String(direction || '');
}

function ruleOutcomeBadge(outcome) {
  const raw = String(outcome || '');
  if (raw === 'applied') return thc('<span class="badge badge-green">已生效</span>');
  if (raw === 'blocked') return thc('<span class="badge badge-red">已阻断</span>');
  if (raw === 'timeout') return thc('<span class="badge badge-yellow">超时</span>');
  if (raw === 'skipped') return thc('<span class="badge badge-gray">未执行</span>');
  return `<span class="badge badge-gray mono">${escapeHtml(raw || '-')}</span>`;
}

// 规则文件所属的已安装插件目录名（source 形如 `<plugin>/rules/xxx.yaml`；旧布局回退 p.name）
function rulePluginKey(p) {
  const src = String(p.source || '').replace(/\\/g, '/');
  const first = src.split('/')[0];
  return first && rulesUi.pluginState[first] ? first : String(p.name || '');
}

function rulePluginOf(p) {
  return rulesUi.pluginState[rulePluginKey(p)] || null;
}

function rulesHitsUrl() {
  const parts = [`limit=${rulesUi.hitLimit}`];
  if (rulesUi.packFilter) {
    parts.push(`pack=${encodeURIComponent(rulesUi.packFilter)}`);
  }
  return '/api/v1/rules/hits?' + parts.join('&');
}

async function loadRules() {
  const loading = document.getElementById('rules-loading');
  const content = document.getElementById('rules-content');
  if (!loading || !content) return;
  const signal = getTabController('rules');
  try {
    loading.style.display = 'block';
    content.style.display = 'none';
    const [snapshot, hits, plugins] = await Promise.all([
      api('/api/v1/rules', { signal }),
      api(rulesHitsUrl(), { signal }),
      api('/api/v1/plugins', { signal }).catch(() => ({ plugins: [] })),
    ]);
    const map = {};
    for (const p of (plugins && plugins.plugins) || []) map[p.name] = p;
    rulesUi.pluginState = map;
    rulesUi.packs = (snapshot && snapshot.packs) || [];
    if (rulesUi.packFilter && !rulesUi.packs.some(p => p.name === rulesUi.packFilter)) {
      rulesUi.packFilter = '';
    }
    renderRules(snapshot || {}, (hits && hits.hits) || []);
    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (e) {
    if (e.name === 'AbortError') return;
    loading.innerHTML = escapeHtml(t('加载失败: ')) + escapeHtml(e.message);
  }
}

function ruleFailPolicyCell(p) {
  const policy = p.fail_policy === 'closed' ? 'closed' : 'open';
  if (policy === 'open') {
    return `<span class="badge badge-gray" title="${escapeHtml(t('失败策略 open：规则包超时或异常时放行消息'))}">open</span>`;
  }
  const closed = '<span class="badge badge-green" title="' + escapeHtml(t('失败策略 closed：规则包超时或异常时阻断消息（已受信发布者授权）')) + '">closed</span>';
  if (p.fail_closed_authorized) return closed;
  const unauthorized = `<span class="badge badge-yellow" title="${escapeHtml(t('失败策略 closed：规则包超时或异常时阻断消息'))}">closed</span>`;
  return unauthorized + ' ' + thc('<span class="badge badge-gray">未授权</span>');
}

function renderRulePackRow(p) {
  const name = escapeHtml(String(p.name || ''));
  const version = escapeHtml(String(p.version || ''));
  const source = escapeHtml(String(p.source || ''));
  const pluginKey = rulePluginKey(p);
  const plugin = rulePluginOf(p);
  const rulesCount = escapeHtml(String(p.rules ?? 0));
  const budget = p.budget_ms
    ? `<div class="cell-sub">${escapeHtml(t('预算'))} ${escapeHtml(String(p.budget_ms))} ms</div>`
    : '';

  let pluginCell;
  let stateCell;
  let actionCell;
  if (plugin) {
    const sig = plugin.signature_valid
      ? thc('<span class="badge badge-green" title="ed25519 签名校验通过（只证作者与完整性，不证安全）">已验证</span>')
      : (plugin.signed
        ? thc('<span class="badge badge-red" title="签名校验失败">验签失败</span>')
        : thc('<span class="badge badge-gray">未签名</span>'));
    pluginCell = `<div class="cell-primary mono" style="font-size:12px">${escapeHtml(pluginKey)}</div>` +
      `<div class="cell-sub">${sig} <span class="mono">v${escapeHtml(String(plugin.version || ''))}</span></div>`;
    const enabled = !!plugin.enabled;
    stateCell = enabled
      ? thc('<span class="badge badge-green">已启用</span>')
      : thc('<span class="badge badge-gray">已禁用</span>');
    const label = enabled ? t('禁用') : t('启用');
    actionCell = `<button class="btn btn-sm rules-action" data-name="${escapeHtml(pluginKey)}" data-action="${enabled ? 'disable' : 'enable'}">${escapeHtml(label)}</button>`;
  } else {
    pluginCell = thc('<span class="badge badge-gray">本地目录</span>');
    stateCell = thc('<span class="badge badge-gray">—</span>');
    actionCell = '<span class="cell-muted">—</span>';
  }

  return `<tr data-rule-pack="${name}">
    <td>
      <div class="cell-primary">${name}</div>
      <div class="cell-sub mono">${version}</div>
      <div class="rule-source" title="${source}">${source}</div>
    </td>
    <td>${ruleModeBadge(p.mode)}</td>
    <td>${ruleFailPolicyCell(p)}</td>
    <td>${rulesCount}${budget}</td>
    <td>${pluginCell}</td>
    <td>${stateCell}</td>
    <td class="col-actions">${actionCell}</td>
  </tr>`;
}

function renderRuleHitRow(h) {
  const ts = h.timestamp ? new Date(h.timestamp).toLocaleString() : '-';
  const directionTone = h.direction === 'inbound' ? 'badge-blue' : 'badge-gray';
  return `<tr data-rule-hit="${escapeHtml(String(h.rule || ''))}">
    <td class="cell-muted" style="white-space:nowrap">${escapeHtml(ts)}</td>
    <td>${escapeHtml(String(h.pack || ''))}</td>
    <td class="mono">${escapeHtml(String(h.rule || ''))}</td>
    <td><span class="badge badge-gray mono">${escapeHtml(String(h.action || ''))}</span></td>
    <td>${ruleModeBadge(h.mode)}</td>
    <td><span class="badge ${directionTone}">${escapeHtml(ruleDirectionLabel(h.direction))}</span></td>
    <td class="mono cell-muted">${escapeHtml(String(h.chat_id || '-'))}</td>
    <td>${ruleOutcomeBadge(h.outcome)}</td>
  </tr>`;
}

function renderRules(snapshot, hits) {
  const content = document.getElementById('rules-content');
  if (!content) return;
  if (snapshot.enabled === false) {
    content.innerHTML = thc('<div class="card card-flat"><div class="table-empty">规则引擎未启用</div></div>');
    return;
  }
  const packs = rulesUi.packs;
  const errors = snapshot.errors || [];
  const generation = snapshot.generation || 0;
  const enabledPacks = packs.filter(p => (rulePluginOf(p) ? !!rulePluginOf(p).enabled : true)).length;
  const totalRules = packs.reduce((sum, p) => sum + (Number(p.rules) || 0), 0);

  const errorsHtml = errors.length
    ? `<div class="card card-flat rules-errors-card">
        <h3 class="card-title">${icon('alert')} ${escapeHtml(t('解析错误'))}
          <span class="badge badge-red" style="margin-left:6px">${escapeHtml(String(errors.length))}</span></h3>
        <ul class="rules-error-list">${errors.map(e => `<li><strong>${escapeHtml(String(e.source || ''))}</strong><br>${escapeHtml(String(e.message || ''))}</li>`).join('')}</ul>
      </div>`
    : '';

  const packsHtml = packs.length
    ? packs.map(renderRulePackRow).join('')
    : thc('<tr><td colspan="7" class="table-empty">尚未加载规则包（把 YAML 放到 plugins/rules/&lt;pack&gt;/rules/，或用 easybot plugin install 安装 kind: rules 规则包）</td></tr>');

  const headers = [t('时间'), t('规则包'), t('规则'), t('动作'), t('模式'), t('方向'), t('会话'), t('结果')];
  const packOptions = ['<option value="">' + escapeHtml(t('全部规则包')) + '</option>']
    .concat(packs.map(p => `<option value="${escapeHtml(String(p.name || ''))}"${p.name === rulesUi.packFilter ? ' selected' : ''}>${escapeHtml(String(p.name || ''))}</option>`))
    .join('');
  const limitOptions = [50, 100, 200, 500]
    .map(n => `<option value="${n}"${n === rulesUi.hitLimit ? ' selected' : ''}>${n}</option>`)
    .join('');

  const hitsHtml = hits.length
    ? hits.map(renderRuleHitRow).join('')
    : thc('<tr><td colspan="8" class="table-empty">暂无命中记录</td></tr>');

  content.innerHTML = `
    <div class="grid-4 rules-stats">
      <div class="stat"><div class="val">${packs.length}</div><div class="lbl">${escapeHtml(t('规则包'))}</div></div>
      <div class="stat"><div class="val">${enabledPacks}/${packs.length}</div><div class="lbl">${escapeHtml(t('已启用'))}</div></div>
      <div class="stat"><div class="val">${totalRules}</div><div class="lbl">${escapeHtml(t('规则总数'))}</div></div>
      <div class="stat"><div class="val">${generation}</div><div class="lbl">${escapeHtml(t('快照代次'))}</div></div>
    </div>
    ${errorsHtml}
    <div class="card card-flat">
      <h3 class="card-title">${icon('layers')} ${escapeHtml(t('规则包'))}
        <span class="cell-sub" style="font-weight:400;margin-left:6px">${escapeHtml(tf`共 ${packs.length} 个规则文件`)}</span></h3>
      <div class="table-wrapper"><table>
        <thead><tr>
          <th>${escapeHtml(t('规则包'))}</th>
          <th>${escapeHtml(t('模式'))}</th>
          <th>${escapeHtml(t('失败策略'))}</th>
          <th>${escapeHtml(t('规则数'))}</th>
          <th>${escapeHtml(t('所属插件'))}</th>
          <th>${escapeHtml(t('状态'))}</th>
          <th class="col-actions">${escapeHtml(t('操作'))}</th>
        </tr></thead>
        <tbody>${packsHtml}</tbody>
      </table></div>
      <div class="rules-callout">
        <div class="rules-callout-copy">
          <strong>${escapeHtml(t('安装规则包'))}</strong>：
          ${escapeHtml(t('在「插件」页安装 kind: rules 规则包（市场示例 EasyIndie/easybot-hello-rules），或在终端执行 easybot plugin install <目录> --file；仓库自带最小示例 examples/rules/rule-pack。'))}
        </div>
        <button class="btn btn-sm btn-primary" id="rules-goto-plugins">${icon('package', { size: 12 })} ${escapeHtml(t('打开插件页'))}</button>
      </div>
    </div>
    <div class="card card-flat">
      <h3 class="card-title">${icon('list')} ${escapeHtml(t('命中日志'))}
        <span class="cell-sub" style="font-weight:400;margin-left:6px">${escapeHtml(tf`当前显示 ${hits.length} 条`)}</span></h3>
      <div class="toolbar-row" style="margin-bottom:10px">
        <label class="cell-sub" for="rules-hit-pack">${escapeHtml(t('规则包'))}</label>
        <select class="toolbar-select" id="rules-hit-pack">${packOptions}</select>
        <label class="cell-sub" for="rules-hit-limit">${escapeHtml(t('条数'))}</label>
        <select class="toolbar-select" id="rules-hit-limit">${limitOptions}</select>
        <button class="btn btn-sm" id="rules-hits-refresh">${icon('refresh', { size: 12 })} ${escapeHtml(t('刷新'))}</button>
      </div>
      <div class="table-wrapper"><table>
        <thead><tr>${headers.map(h => `<th>${escapeHtml(h)}</th>`).join('')}</tr></thead>
        <tbody>${hitsHtml}</tbody>
      </table></div>
    </div>`;

  content.querySelectorAll('.rules-action').forEach(button => {
    button.addEventListener('click', async () => {
      if (!beginAction('rules-toggle:' + button.dataset.name, button, t('处理中...'))) return;
      try {
        await api(
          `/api/v1/plugins/${encodeURIComponent(button.dataset.name)}/${button.dataset.action}`,
          { method: 'POST' },
        );
        await loadRules();
      } catch (e) {
        showToast(e.message, 'error');
        endAction('rules-toggle:' + button.dataset.name, button);
      }
    });
  });
  content.querySelector('#rules-hit-pack')?.addEventListener('change', event => {
    rulesUi.packFilter = event.target.value;
    loadRules();
  });
  content.querySelector('#rules-hit-limit')?.addEventListener('change', event => {
    rulesUi.hitLimit = Number(event.target.value) || 100;
    loadRules();
  });
  content.querySelector('#rules-hits-refresh')?.addEventListener('click', () => loadRules());
  content.querySelector('#rules-goto-plugins')?.addEventListener('click', () => switchTab('plugins'));
}

// 页头「重新加载规则」：POST /api/v1/rules/reload（解析 → 校验 → 原子替换快照）
document.getElementById('rules-reload')?.addEventListener('click', async event => {
  const button = event.currentTarget;
  if (!beginAction('rules-reload', button, t('重新加载中...'))) return;
  try {
    await api('/api/v1/rules/reload', { method: 'POST' });
    await loadRules();
  } catch (e) {
    showToast(e.message, 'error');
  } finally {
    endAction('rules-reload', button);
  }
});
