// ─── Rules Tab（声明式规则包：Guard / Transform / Observe；E13 / #276）──

function ruleModeLabel(mode) {
  if (mode === 'guard') return t('守卫');
  if (mode === 'transform') return t('改写');
  if (mode === 'observe') return t('观察');
  return String(mode || '');
}

async function loadRules() {
  const loading = document.getElementById('rules-loading');
  const content = document.getElementById('rules-content');
  if (!loading || !content) return;
  const signal = getTabController('rules');
  try {
    loading.style.display = 'block';
    content.style.display = 'none';
    const [snapshot, hits] = await Promise.all([
      api('/api/v1/rules', { signal }),
      api('/api/v1/rules/hits?limit=100', { signal }),
    ]);
    renderRules(snapshot || {}, (hits && hits.hits) || []);
    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (e) {
    if (e.name === 'AbortError') return;
    loading.innerHTML = escapeHtml(t('加载失败: ')) + escapeHtml(e.message);
  }
}

function renderRulePackRow(p) {
  const name = escapeHtml(String(p.name || ''));
  const version = escapeHtml(String(p.version || ''));
  const mode = `<span class="badge badge-blue">${escapeHtml(ruleModeLabel(p.mode))}</span>`;
  const failPolicy = p.fail_policy === 'closed'
    ? (p.fail_closed_authorized
      ? thc('<span class="badge badge-green">closed</span>')
      : thc('<span class="badge badge-yellow">closed</span>') + ' ' + thc('<span class="badge badge-gray">未授权</span>'))
    : escapeHtml(String(p.fail_policy || 'open'));
  const budget = p.budget_ms ? `${escapeHtml(String(p.budget_ms))} ms` : '-';
  return `<tr>
    <td><div class="cell-primary">${name}</div><div class="cell-sub mono">${version}</div></td>
    <td>${mode}</td>
    <td>${failPolicy}</td>
    <td>${escapeHtml(String(p.rules ?? 0))}</td>
    <td>${budget}</td>
    <td class="cell-muted mono">${escapeHtml(String(p.source || ''))}</td>
  </tr>`;
}

function renderRuleHitRow(h) {
  const ts = h.timestamp ? new Date(h.timestamp).toLocaleTimeString() : '-';
  return `<tr>
    <td class="cell-muted">${escapeHtml(ts)}</td>
    <td>${escapeHtml(String(h.pack || ''))}</td>
    <td class="mono">${escapeHtml(String(h.rule || ''))}</td>
    <td>${escapeHtml(String(h.action || ''))}</td>
    <td>${escapeHtml(ruleModeLabel(h.mode))}</td>
    <td>${escapeHtml(String(h.direction || ''))}</td>
    <td class="mono">${escapeHtml(String(h.chat_id || '-'))}</td>
    <td>${escapeHtml(String(h.outcome || ''))}</td>
  </tr>`;
}

function renderRules(snapshot, hits) {
  const content = document.getElementById('rules-content');
  if (!content) return;
  if (snapshot.enabled === false) {
    content.innerHTML = thc('<div class="card card-flat"><div class="table-empty">规则引擎未启用</div></div>');
    return;
  }
  const packs = snapshot.packs || [];
  const errors = snapshot.errors || [];
  const generation = snapshot.generation || 0;
  const packsHtml = packs.length
    ? packs.map(renderRulePackRow).join('')
    : thc('<tr><td colspan="6" class="table-empty">尚未加载规则包（把 YAML 放到 plugins/rules/&lt;pack&gt;/rules/，或用 easybot plugin install 安装 kind: rules 规则包）</td></tr>');
  const errorsHtml = errors.length
    ? `<div class="card card-flat">
        <h3 class="card-title">${icon('alert')} ${escapeHtml(t('解析错误'))}</h3>
        <ul>${errors.map(e => `<li class="mono">${escapeHtml(String(e.source || ''))}: ${escapeHtml(String(e.message || ''))}</li>`).join('')}</ul>
      </div>`
    : '';
  const hitsHtml = hits.length
    ? hits.map(renderRuleHitRow).join('')
    : thc('<tr><td colspan="8" class="table-empty">暂无命中记录</td></tr>');
  const headers = [t('时间'), t('规则包'), t('规则'), t('动作'), t('模式'), t('方向'), t('会话'), t('结果')];
  content.innerHTML = `
    ${errorsHtml}
    <div class="card card-flat">
      <h3 class="card-title">${icon('layers')} ${escapeHtml(t('规则包'))}
        <span class="cell-sub">${escapeHtml(t('快照代次'))}: ${escapeHtml(String(generation))}</span></h3>
      <div class="table-wrapper"><table>
        <thead><tr>
          <th>${escapeHtml(t('名称'))}</th>
          <th>${escapeHtml(t('模式'))}</th>
          <th>${escapeHtml(t('失败策略'))}</th>
          <th>${escapeHtml(t('规则数'))}</th>
          <th>${escapeHtml(t('预算(ms)'))}</th>
          <th>${escapeHtml(t('来源'))}</th>
        </tr></thead>
        <tbody>${packsHtml}</tbody>
      </table></div>
    </div>
    <div class="card card-flat">
      <h3 class="card-title">${icon('list')} ${escapeHtml(t('命中日志'))}</h3>
      <div class="table-wrapper"><table>
        <thead><tr>${headers.map(h => `<th>${escapeHtml(h)}</th>`).join('')}</tr></thead>
        <tbody>${hitsHtml}</tbody>
      </table></div>
    </div>`;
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
