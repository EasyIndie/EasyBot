// ─── Plugins Tab ──────────────────────────────

// 加载已安装插件 + 市场目录（任一失败视为整体失败：未启用特性时两者均 400）
async function loadPlugins() {
  const loading = document.getElementById('plugins-loading');
  const content = document.getElementById('plugins-content');
  const signal = getTabController('plugins');
  try {
    loading.style.display = 'block';
    content.style.display = 'none';
    const [installed, catalog] = await Promise.all([
      api('/api/v1/plugins', { signal }),
      api('/api/v1/plugins/catalog', { signal }),
    ]);
    renderPlugins(installed.plugins || [], catalog.plugins || []);
    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (e) {
    if (e.name === 'AbortError') return;
    if (e.message.includes('Plugin system is not enabled')) {
      loading.innerHTML = '<div class="card" style="color:var(--text-muted);text-align:center;padding:24px">' + icon('package', { size: 24 }) + thc('<br>插件系统未启用<br><span style="font-size:12px">当前构建未开启 <code>plugin-system</code> 特性</span></div>');
    } else {
      loading.innerHTML = t('加载失败: ') + escapeHtml(e.message);
    }
  }
}

// 已安装插件行
function renderInstalledRow(p) {
  let stateBadge;
  if (p.load_error) stateBadge = th`<span class="badge badge-red" title="${escapeHtml(String(p.load_error))}">加载失败</span>`;
  else if (!p.enabled) stateBadge = thc('<span class="badge badge-gray">已禁用</span>');
  else if (p.kind === 'rules') stateBadge = thc('<span class="badge badge-green" title="声明式规则包由规则引擎加载（可在「规则」页启停/查看命中）">已加载</span>');
  else if (p.platform) stateBadge = thc('<span class="badge badge-green">已加载</span>');
  else stateBadge = thc('<span class="badge badge-yellow">未加载</span>');
  let sigBadge = thc('<span class="badge badge-gray">未签名</span>');
  if (p.signed) {
    sigBadge = p.signature_valid
      ? thc('<span class="badge badge-green" title="ed25519 签名校验通过（只证作者与完整性，不证安全）">') + icon('check', { size: 11 }) + thc(' 已验证</span>')
      : thc('<span class="badge badge-red" title="签名校验失败">') + icon('x', { size: 11 }) + thc(' 验签失败</span>');
  }
  const name = escapeHtml(String(p.name || ''));
  const display = escapeHtml(String(p.display_name || p.name || ''));
  const loadError = p.load_error ? `<div style="font-size:11px;color:var(--danger);margin-top:3px;max-width:320px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" title="${escapeHtml(String(p.load_error))}">${escapeHtml(String(p.load_error))}</div>` : '';
  // 规则包 / 可更新 / 能力证据 / 协议协商 / 更新说明（Epic #260 UI）
  const kindBadge = p.kind === 'rules' ? thc('<span class="badge badge-gray">规则包</span>') : '';
  let updateBadge = '';
  if (p.has_update) {
    updateBadge = thc('<span class="badge badge-blue" title="有新版本可用">') + escapeHtml(tf`可更新 ${String(p.latest_version || '')}`) + thc('</span>');
  }
  let metaLines = '';
  if (Array.isArray(p.capabilities) && p.capabilities.length) {
    const verified = p.capabilities.filter(c => c.runtime === 'verified').length;
    metaLines += `<div style="font-size:11px;color:var(--text-faint)">${escapeHtml(tf`能力 ${p.capabilities.length} 项（已验证 ${verified}）`)}</div>`;
  }
  if (p.negotiation) {
    metaLines += `<div style="font-size:11px;color:var(--text-faint)">${escapeHtml(tf`协议 v${String(p.negotiation.negotiated_protocol || '')}`)}</div>`;
  }
  if (p.changelog) {
    const first = String(p.changelog).split('\n').slice(0, 3).join(' · ');
    metaLines += `<div style="font-size:11px;color:var(--text-faint)">${escapeHtml(t('更新说明'))}: ${escapeHtml(first)}</div>`;
  }
  return th`<tr data-plugin="${name}">
    <td><div style="font-weight:600;color:var(--text-primary)">${display} ${kindBadge} ${updateBadge}</div>
      <div style="font-size:11px;color:var(--text-faint);font-family:var(--font-mono)">${name}</div>${metaLines}${loadError}</td>
    <td style="font-size:12px;color:var(--text-secondary)">${escapeHtml(String(p.version || ''))}</td>
    <td style="font-size:12px;color:var(--text-secondary)">${escapeHtml(String(p.publisher || '-'))}</td>
    <td>${sigBadge}</td>
    <td>${stateBadge}</td>
    <td style="white-space:nowrap">
      <button class="btn btn-sm plugin-action" data-action="${p.enabled ? 'disable' : 'enable'}" data-name="${name}">${p.enabled ? t('禁用') : t('启用')}</button>
      <button class="btn btn-sm btn-danger plugin-action" data-action="uninstall" data-name="${name}">卸载</button>
    </td>
  </tr>`;
}

// 市场目录行
function renderCatalogRow(c) {
  const verified = c.verified
    ? thc('<span class="badge badge-blue" title="官方验证（只证身份，不证安全）">') + icon('check', { size: 11 }) + thc(' 官方</span>')
    : thc('<span class="badge badge-gray">社区</span>');
  const qualified = c.publisher ? `${c.publisher}/${c.name}` : c.name;
  return th`<tr data-catalog-name="${escapeHtml(qualified)}">
    <td><div class="cell-primary">${escapeHtml(String(c.display_name || c.name || ''))}</div>
      <div class="cell-sub mono">${escapeHtml(String(c.name || ''))}</div></td>
    <td class="cell-muted">${escapeHtml(String(c.publisher || '-'))} ${verified}</td>
    <td class="cell-desc">${escapeHtml(String(c.description || '-'))}</td>
    <td class="cell-tags">${(c.tags || []).map(tag => `<span class="badge badge-gray">${escapeHtml(String(tag))}</span>`).join(' ') || '-'}</td>
    <td><button class="btn btn-sm btn-primary plugin-action" data-action="install" data-name="${escapeHtml(qualified)}">安装</button></td>
  </tr>`;
}

function renderPlugins(installed, catalog) {
  const content = document.getElementById('plugins-content');
  content.innerHTML = th`
    <div class="card card-flat">
      <h3 class="card-title">${icon('package')} 已安装插件</h3>
      <div class="table-wrapper"><table>
        <thead><tr><th>插件</th><th>版本</th><th>发布者</th><th>签名</th><th>状态</th><th class="col-actions">操作</th></tr></thead>
        <tbody>${installed.length ? installed.map(renderInstalledRow).join('') : thc('<tr><td colspan="6" class="table-empty">还没有安装插件。可以在下面的市场里搜索，或用 <code>easybot plugin install</code>。</td></tr>')}</tbody>
      </table></div>
    </div>
    <div class="card card-flat">
      <h3 class="card-title">${icon('cart')} 插件市场</h3>
      <div class="toolbar-row" style="margin-bottom:10px">
        <input type="text" id="plugin-install-name" class="toolbar-input" placeholder="按名称安装（publisher/name）" autocomplete="off"
               title="也可输入发布者限定名，如 easybot/slack">
        <button class="btn btn-sm btn-primary" id="plugin-install-btn">${icon('download', { size: 12 })}安装</button>
      </div>
      <div class="toolbar-row" style="margin-bottom:10px">
        <input type="search" id="plugin-search" class="toolbar-input search-input" placeholder="搜索市场插件（名称 / 描述 / 标签）..." autocomplete="off">
        <button class="btn btn-sm" id="plugin-search-btn">${icon('search', { size: 12 })}搜索</button>
      </div>
      <div class="table-wrapper"><table>
        <thead><tr><th>插件</th><th>发布者</th><th>描述</th><th>标签</th><th class="col-actions">操作</th></tr></thead>
        <tbody id="catalog-rows">${catalog.length ? catalog.map(renderCatalogRow).join('') : thc('<tr><td colspan="5" class="table-empty">市场中暂无插件（检查网络或 registries 配置）。</td></tr>')}</tbody>
      </table></div>
    </div>`;
  document.getElementById('plugin-search-btn').addEventListener('click', searchCatalog);
  document.getElementById('plugin-search').addEventListener('keydown', e => { if (e.key === 'Enter') searchCatalog(); });
  document.getElementById('plugin-install-btn').addEventListener('click', () => installByName());
  document.getElementById('plugin-install-name').addEventListener('keydown', e => { if (e.key === 'Enter') installByName(); });
  bindPluginActions();
}

function bindPluginActions() {
  document.querySelectorAll('#tab-plugins .plugin-action').forEach(button => {
    button.addEventListener('click', () => {
      if (button.dataset.action === 'install') doInstall(button.dataset.name, button);
      else pluginAction(button.dataset.action, button.dataset.name, button);
    });
  });
}

// 信任发布者确认弹窗（对齐 VS Code 语义：本次信任仅用于本次安装，不写 .trust）
function showTrustConfirm(name, publisher, onDone) {
  const modalKey = 'plugin-trust';
  if (!beginModal(modalKey)) return;
  const overlay = document.createElement('div');
  overlay.className = 'modal-overlay';
  overlay.dataset.modalKey = modalKey;
  overlay.innerHTML = th`
    <div class="modal-card" style="max-width:480px">
      <div class="modal-header"><h3>${icon('shield')} 信任发布者</h3><button class="modal-close" title="取消">&times;</button></div>
      <div style="padding:16px;font-size:13px;line-height:1.8;color:var(--text-secondary)">
        <p>插件 <strong>${escapeHtml(name)}</strong> 的发布者 <strong>${escapeHtml(publisher || t('未知'))}</strong> 不在受信任列表。</p>
        <p>${icon('alert')} 签名只能证明<b>作者与完整性</b>，<b>不能证明代码安全</b>。插件以宿主权限运行，无沙箱隔离。</p>
        <p style="color:var(--text-muted)">确认后本次安装继续；不会自动加入长期信任（如需长期信任，请使用 CLI <code>plugin trust</code>）。</p>
      </div>
      <div style="display:flex;justify-content:flex-end;gap:8px;padding:12px 16px;border-top:1px solid var(--border-muted)">
        <button class="btn" id="trust-cancel-btn">取消</button>
        <button class="btn btn-primary" id="trust-install-btn">信任并安装</button>
      </div>
    </div>`;
  document.body.appendChild(overlay);
  const close = () => { overlay.remove(); finishModal(modalKey); };
  overlay.querySelector('.modal-close').onclick = () => { close(); onDone(false); };
  overlay.querySelector('#trust-cancel-btn').onclick = () => { close(); onDone(false); };
  overlay.querySelector('#trust-install-btn').onclick = () => { close(); onDone(true); };
}

async function doInstall(name, button) {
  const key = `plugin:install:${name}`;
  if (!beginAction(key, button, t('安装中...'))) return;
  try {
    let resp = await api('/api/v1/plugins/install', { method: 'POST', body: { name, channel: 'stable', trust: false } });
    if (resp.needs_trust_confirmation) {
      const ok = await new Promise(resolve => showTrustConfirm(resp.name || name, resp.publisher, resolve));
      if (!ok) { showToast(t('已取消安装'), 'info'); return; }
      resp = await api('/api/v1/plugins/install', { method: 'POST', body: { name, channel: 'stable', trust: true } });
    }
    const what = resp.upgraded
      ? tf`已升级 ${resp.name} v${resp.version}`
      : tf`已安装 ${resp.name} v${resp.version}`;
    if (resp.load_error) {
      // 安装成功但没跑起来：把原因直说（此前只显示「已安装」，用户以为坏了）
      showToast(tf`${what}，但加载失败：${resp.load_error}`, 'error');
    } else if (resp.platform) {
      showToast(tf`${what}，已加载平台 ${resp.platform}（可直接在 Bots 页创建实例）`, 'success');
    } else {
      showToast(tf`${what}（插件处于禁用状态，启用后生效）`, 'info');
    }
  } catch (e) {
    showToast(e.message, 'error');
  } finally {
    endAction(key, button);
    loadPlugins();
  }
}

function installByName() {
  const name = document.getElementById('plugin-install-name').value.trim();
  if (!name) { showToast(t('请输入插件名'), 'error'); return; }
  doInstall(name, document.getElementById('plugin-install-btn'));
}

async function searchCatalog() {
  const q = document.getElementById('plugin-search').value.trim();
  const rows = document.getElementById('catalog-rows');
  rows.innerHTML = thc('<tr><td colspan="5" style="text-align:center;color:var(--text-muted)">搜索中...</td></tr>');
  try {
    const data = await api('/api/v1/plugins/catalog?query=' + encodeURIComponent(q));
    rows.innerHTML = data.plugins.length
      ? data.plugins.map(renderCatalogRow).join('')
      : thc('<tr><td colspan="5" style="text-align:center;color:var(--text-muted)">无匹配插件</td></tr>');
    bindPluginActions();
  } catch (e) {
    rows.innerHTML = `<tr><td colspan="5" style="text-align:center;color:var(--danger)">${escapeHtml(e.message)}</td></tr>`;
  }
}

async function pluginAction(action, name, button) {
  const key = `plugin:${action}:${name}`;
  if (!beginAction(key, button, t('处理中...'))) return;
  try {
    if (action === 'uninstall') {
      if (!(await confirmDialog(tf`确定卸载插件 ${name} ？\n\n卸载后该插件的会话/消息数据由 TTL 保留策略清理，不会立即删除。`, { title: t('卸载插件'), danger: true, confirmText: t('卸载') }))) return;
      await api(`/api/v1/plugins/${encodeURIComponent(name)}`, { method: 'DELETE' });
      showToast(tf`已卸载 ${name}`, 'success');
    } else if (action === 'enable') {
      await api(`/api/v1/plugins/${encodeURIComponent(name)}/enable`, { method: 'POST' });
      showToast(tf`已启用 ${name}（已重新加载并连接）`, 'success');
    } else if (action === 'disable') {
      await api(`/api/v1/plugins/${encodeURIComponent(name)}/disable`, { method: 'POST' });
      showToast(tf`已禁用 ${name}`, 'success');
    }
    loadPlugins();
  } catch (e) {
    showToast(e.message, 'error');
  } finally {
    endAction(key, button);
  }
}

// 页头「刷新」：重新拉取已安装插件 + 市场目录
document.getElementById('plugins-refresh')?.addEventListener('click', async event => {
  const button = event.currentTarget;
  if (!beginAction('plugins-refresh', button, t('刷新中...'))) return;
  try {
    await loadPlugins();
  } finally {
    endAction('plugins-refresh', button);
  }
});
