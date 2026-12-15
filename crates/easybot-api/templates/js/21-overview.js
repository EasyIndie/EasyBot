// ─── Overview Tab ──────────────────────────────
// OS 展示文案：version 已包含 name（如 Linux 的 "Linux (Ubuntu 26.04)" + "Ubuntu"）时不再重复拼接
function osDisplayLabel(os) {
  const name = String(os?.name || "");
  const version = String(os?.version || "");
  if (!version) return name;
  if (!name) return version;
  return version.includes(name) ? version : (name + " " + version).trim();
}

let uptimeBase = 0;     // 服务端 uptime（秒），上次刷新时获取
let uptimeRef = 0;      // 本地时间戳（ms），与 uptimeBase 对应

function formatUptime(s) {
  const u = Math.floor(s);
  return u < 60 ? u + 's' : u < 3600 ? Math.floor(u/60) + 'm ' + (u%60) + 's' : Math.floor(u/3600) + 'h ' + Math.floor((u%3600)/60) + 'm';
}

// 每次刷新 stats 时更新基准值
function updateUptimeBase(serverUptime) {
  uptimeBase = serverUptime;
  uptimeRef = Date.now();
  const el = document.getElementById('ov-uptime');
  if (el) el.textContent = formatUptime(serverUptime);
}

// 客户端走秒（1s 更新一次，无 API 请求）
function tickUptime() {
  const el = document.getElementById('ov-uptime');
  if (!el || !uptimeRef) return;
  const now = Date.now();
  const elapsed = (now - uptimeRef) / 1000;
  el.textContent = formatUptime(uptimeBase + elapsed);
}

/**
 * 实例编队快照：**唯一数据源**（Overview / Metrics / 状态 chip 都用它）。
 *
 * - `total` / `connected` 来自 `/health.adapters`（服务端以 bots.yaml 为准，
 *   已删除的实例不计入）；
 * - `bots` 来自 `/api/v1/bots`（配置里的实例列表，含每个实例的状态）；
 * - `health` 原样返回，供页面展示版本/运行时间/会话数。
 */
async function fetchFleetSnapshot() {
  const [health, botsData] = await Promise.all([
    api('/api/v1/health'),
    api('/api/v1/bots?limit=500&offset=0').catch(() => ({ bots: [] })),
  ]);
  const bots = (botsData.bots || []).slice().sort((a, b) => String(a.id).localeCompare(String(b.id)));
  return {
    health,
    bots,
    total: health?.adapters?.total ?? bots.length,
    connected: health?.adapters?.connected ?? bots.filter(bot => bot.connected).length,
  };
}

// 首次加载（带 loading 动画）
async function loadOverview() {
  const loading = document.getElementById('overview-loading');
  const content = document.getElementById('overview-content');
  try {
    loading.style.display = 'block';
    content.style.display = 'none';
    // 先取系统信息，再取统计：生产默认 probe_details=false 时 /health 不含 version/uptime，
    // 统计需要用系统信息补齐；只请求一次 /system，避免重复阻塞（原实现请求两次）。
    const sys = await refreshSystemInfo();
    await refreshOverviewStats(sys);
    loading.style.display = 'none';
    content.style.display = 'block';
  } catch (e) {
    loading.innerHTML = t('加载失败: ') + escapeHtml(e.message);
  }
}

// 事件驱动：仅刷新统计（bot 在线数、会话数等）
async function refreshOverviewStats(systemHint = null) {
  try {
    const fleet = await fetchFleetSnapshot();
    const health = fleet.health;
    if (!health) return;
    // `/health` 默认不返回 version/uptime（`api.probe_details: false`，见 #240）。
    // 管理后台是已认证页面，用 `/system` 补齐这两项，避免生产默认配置下显示空白；
    // 若调用方已取过系统信息（systemHint），直接复用，不重复请求。
    let version = health.version;
    let uptimeSeconds = health.uptime;
    if (version === undefined || typeof uptimeSeconds !== 'number') {
      const system = systemHint || await refreshSystemInfo().catch(() => null);
      version = version ?? system?.binary?.version;
      if (typeof uptimeSeconds !== 'number' && typeof system?.process?.uptime === 'number') {
        uptimeSeconds = system.process.uptime;
      }
    }
    if (typeof uptimeSeconds === 'number') updateUptimeBase(uptimeSeconds);
    const versionText = version || '—';
    const uptime = typeof uptimeSeconds === 'number' ? formatUptime(uptimeSeconds) : '—';
    document.getElementById('ov-stats').innerHTML = th`
      <div class="stat"><div class="val">${escapeHtml(String(versionText))}</div><div class="lbl">版本</div></div>
      <div class="stat"><div class="val" id="ov-uptime">${escapeHtml(uptime)}</div><div class="lbl">运行时间</div></div>
      <div class="stat"><div class="val">${fleet.connected}/${fleet.total}</div><div class="lbl">bot 在线</div></div>
      <div class="stat"><div class="val">${health.sessions?.active ?? 0}</div><div class="lbl">会话</div></div>
    `;
  } catch (e) { /* 静默忽略 */ }
}

// 轮询：系统信息（CPU/内存/磁盘）无事件推送，30s 一次
async function refreshSystemInfo() {
  if (!apiKey) return null;
  try {
    const sys = await api('/api/v1/system').catch(() => null);
    if (!sys) return null;
    const pct = v => renderProgressBar(v);
    document.getElementById('ov-system').innerHTML = th`
      <div class="card card-flat">
        <h3 class="card-title">${icon('monitor')} OS</h3>
        <p class="system-value">${escapeHtml(osDisplayLabel(sys.os))}</p>
        <p class="system-sub">${escapeHtml(String(sys.os.hostname))} · ${escapeHtml(String(sys.os.kernel || ''))}</p>
      </div>
      <div class="card card-flat">
        <h3 class="card-title">${icon('cpu')} CPU</h3>
        <p class="system-value">${escapeHtml(String(sys.cpu.brand))} · ${sys.cpu.cores} 核</p>
        <p class="system-sub">使用率 ${pct(sys.cpu.usage)}</p>
        ${sys.cpu.load_avg_1
          ? th`<p class="system-sub">负载 ${sys.cpu.load_avg_1.toFixed(2)} / ${sys.cpu.load_avg_5.toFixed(2)} / ${sys.cpu.load_avg_15.toFixed(2)}</p>`
          : thc('<p class="system-sub muted-faint">负载 N/A（Windows 无 load average）</p>')}
      </div>
      <div class="card card-flat">
        <h3 class="card-title">${icon('memory')} 内存</h3>
        <p class="system-value">${sys.memory.used_gb.toFixed(1)} GB / ${sys.memory.total_gb.toFixed(1)} GB</p>
        ${pct(sys.memory.percent)}
      </div>
      <div class="card card-flat">
        <h3 class="card-title">${icon('disk')} 磁盘</h3>
        <p class="system-value">${sys.disk.used_gb.toFixed(1)} GB / ${sys.disk.total_gb.toFixed(1)} GB</p>
        ${pct(sys.disk.percent)}
      </div>
    `;
    return sys;
  } catch (e) { /* 静默忽略 */ }
  return null;
}
// 系统信息（CPU/内存/磁盘）无事件推送，30s 一次（与上方注释一致；过密会造成不必要的 sysinfo 采样）
setInterval(() => { if (apiKey && document.getElementById('tab-overview').classList.contains('active')) refreshSystemInfo(); }, 30000);
/// 页头「刷新」：统计 + 系统信息 + 指标一起重取
document.getElementById('overview-refresh')?.addEventListener('click', async event => {
  const button = event.currentTarget;
  if (!beginAction('overview-refresh', button, t('刷新中...'))) return;
  try {
    const sys = await refreshSystemInfo();
    await refreshOverviewStats(sys);
  } finally {
    endAction('overview-refresh', button);
  }
});

// 客户端走秒，运行时间实时更新
setInterval(() => { if (document.getElementById('tab-overview').classList.contains('active')) tickUptime(); }, 1000);
// 指标 10s 自动刷新（仅 Overview 激活时）
setInterval(() => { if (apiKey && document.getElementById('tab-metrics').classList.contains('active')) loadMetrics(true); }, 10000);

// ─── Metrics (可视化 + 原始数据切换) ──────────
let metricsRawText = '';
let metricsView = 'visual'; // 'visual' | 'raw'

// （parsePrometheus / mbar 见 utils.js）

/**
 * 从指标里收集「实例状态」（`adapter_status{bot,platform}`）。
 *
 * 同平台可以有多个 bot 实例（RFC-0002），所以**必须用 `bot` 标签**（实例 id）
 * 区分；早先只取 `platform`，页面上会渲染成一排一模一样的「discord 在线」。
 * 老版本/第三方 exporter 可能没有 `bot` 标签，此时回退到 platform。
 */
function collectInstanceStatuses(values) {
  const items = [];
  for (const v of values) {
    if (v.name !== 'adapter_status') continue;
    items.push({
      bot: v.labels.bot || v.labels.platform || 'unknown',
      platform: v.labels.platform || 'unknown',
      connected: v.value > 0,
    });
  }
  items.sort((a, b) => a.platform.localeCompare(b.platform) || a.bot.localeCompare(b.bot));
  return items;
}

/**
 * 采集探针 / 后台轮询请求（`probe_requests_total`）。
 *
 * 服务端把这些请求从 `http_requests_total` / `http_request_duration_seconds`
 * 里**拆出去了**（#247）：Docker healthcheck 30s、日志页 1s、概览页 5–10s
 * 之类的轮询不携带业务语义，混进主指标会让「业务 HTTP 请求」看起来像 0，
 * 还会把延迟直方图系统性拉低。页面必须分开渲染，否则用户会以为指标丢了。
 */
function collectProbePaths(values) {
  const byPath = new Map();
  for (const v of values) {
    if (v.name !== 'probe_requests_total') continue;
    const path = v.labels.path || 'unknown';
    const status = v.labels.status || '';
    const row = byPath.get(path) || { path, total: 0, errors: 0 };
    row.total += v.value;
    if (!(status.startsWith('2') || status.startsWith('3'))) row.errors += v.value;
    byPath.set(path, row);
  }
  return [...byPath.values()].sort((a, b) => b.total - a.total);
}

function renderMetricsVisual(parsed, fleet) {
  const values = Object.values(parsed);
  let httpTotal = 0, wsConn = 0;
  let msgInbound = 0, msgOutbound = 0;
  let adaptersConnected = 0, adaptersTotal = 0;
  const httpByPath = {};
  const msgByPlatform = {};

  for (const v of values) {
    if (v.name === 'http_requests_total') {
      httpTotal += v.value;
      const key = (v.labels.method||'') + ' ' + (v.labels.path||'');
      const status = v.labels.status || '';
      if (!httpByPath[key]) httpByPath[key] = { method: v.labels.method || '', path: v.labels.path || '', ok: 0, clientErr: 0, serverErr: 0, total: 0 };
      httpByPath[key].total += v.value;
      if (status.startsWith('2') || status.startsWith('3') || status === '101') httpByPath[key].ok += v.value;
      else if (status.startsWith('4')) httpByPath[key].clientErr += v.value;
      else httpByPath[key].serverErr += v.value;
    }
    if (v.name === 'active_websocket_connections') wsConn = v.value;
    if (v.name === 'messages_inbound_total') {
      msgInbound += v.value; const p = v.labels.platform||'unknown';
      if (!msgByPlatform[p]) msgByPlatform[p] = { inbound:0, outbound:0 };
      msgByPlatform[p].inbound += v.value;
    }
    if (v.name === 'messages_outbound_total') {
      msgOutbound += v.value; const p = v.labels.platform||'unknown';
      if (!msgByPlatform[p]) msgByPlatform[p] = { inbound:0, outbound:0 };
      msgByPlatform[p].outbound += v.value;
    }
    if (v.name === 'adapter_status' && v.value > 0) {
      adaptersConnected++;
    }
  }

  // 实例状态**只认配置里的实例**（`/api/v1/bots`）：
  // 指标序列里可能还留着已删除实例的 label（Prometheus GaugeVec 不会自删），
  // 用它渲染就会出现「配置里没有、页面上有」的幽灵实例。
  const fleetBots = (fleet?.bots || []).map(bot => ({
    bot: bot.id,
    platform: bot.platform,
    connected: !!bot.connected,
  }));
  const instanceStatuses = fleetBots.length ? fleetBots : collectInstanceStatuses(values);
  // 计数统一取 `/health`（服务端以 bots.yaml 为准）；取不到时才退回指标序列
  if (fleet && typeof fleet.total === 'number') {
    adaptersTotal = fleet.total;
    adaptersConnected = fleet.connected;
  } else {
    adaptersTotal = instanceStatuses.length;
  }

  document.getElementById('metrics-cards').innerHTML = th`
    <div class="stat"><div class="val">${httpTotal.toFixed(0)}</div><div class="lbl">业务 HTTP 请求</div></div>
    <div class="stat"><div class="val">${wsConn.toFixed(0)}</div><div class="lbl">WebSocket 连接</div></div>
    <div class="stat"><div class="val" style="font-size:20px">${msgInbound.toFixed(0)}<span style="font-size:12px;color:var(--success)"> ↓</span> ${msgOutbound.toFixed(0)}<span style="font-size:12px;color:var(--accent)"> ↑</span></div><div class="lbl">入站 / 出站消息</div></div>
    <div class="stat"><div class="val">${adaptersConnected}/${adaptersTotal}</div><div class="lbl">bot 在线</div></div>
  `;

  let detail = '';

  // HTTP 明细
  const httpEntries = Object.entries(httpByPath).sort((a,b) => b[1].total - a[1].total);
  if (httpEntries.length) {
    const maxHttp = Math.max(...httpEntries.map(e => e[1].total), 1);
    detail += '<div class="card card-flat"><h3 class="card-title">' + icon('globe') + thc(' HTTP 请求明细</h3><div class="metrics-rows">');
    for (const [, h] of httpEntries) {
      const w = (h.total/maxHttp*100).toFixed(0);
      const errs = h.clientErr + h.serverErr;
      const c = h.serverErr > 0 ? 'red' : (errs > 0 && errs/h.total > 0.1 ? 'yellow' : 'blue');
      // 4xx 多为客户端/探测行为（如对 POST-only 端点发 GET → 405），
      // 与 5xx（服务端故障）分开显示，避免混成一个「err」看不出严重性。
      const errBadges = [
        h.serverErr > 0 ? th`<span class="http-err http-err-5xx" title="服务端错误（5xx）">${h.serverErr.toFixed(0)}×5xx</span>` : '',
        h.clientErr > 0 ? th`<span class="http-err http-err-4xx" title="客户端错误（4xx，例如方法不对/未授权/不存在）">${h.clientErr.toFixed(0)}×4xx</span>` : '',
      ].join('');
      detail += `<div style="display:flex;align-items:center;gap:8px;margin-bottom:4px">
        <span style="width:60px;flex-shrink:0;color:var(--text-muted)">${escapeHtml(h.method)}</span>
        <span style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--text-primary)">${escapeHtml(h.path)}</span>
        ${mbar(w,c)}<span style="width:50px;text-align:right;font-variant-numeric:tabular-nums">${h.total.toFixed(0)}</span>
        <span style="width:96px;text-align:right;display:inline-flex;gap:4px;justify-content:flex-end">${errBadges}</span></div>`;
    }
    detail += '</div></div>';
  }

  // 探针 / 后台轮询（`probe_requests_total`）：单独一块，避免被误读成「业务请求丢了」。
  // 高轮询频率的端点（日志页 1s）计数会很大，属正常。
  const probeEntries = collectProbePaths(values);
  if (probeEntries.length) {
    const maxProbe = Math.max(...probeEntries.map(e => e.total), 1);
    detail += th`<div class="card card-flat"><h3 class="card-title">${icon('activity')} 探针 / 轮询请求</h3>`
      + th`<div style="margin-bottom:8px;color:var(--text-muted);font-size:12px">healthcheck 与后台页面轮询，不计入上面的 HTTP 请求统计</div>`
      + th`<div class="metrics-rows">`;
    for (const p of probeEntries) {
      const c = p.errors > 0 ? 'red' : 'blue';
      detail += th`<div style="display:flex;align-items:center;gap:8px;margin-bottom:4px">
        <span style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--text-primary)">${escapeHtml(p.path)}</span>
        ${mbar((p.total/maxProbe*100).toFixed(0),c)}<span style="width:50px;text-align:right;font-variant-numeric:tabular-nums">${p.total.toFixed(0)}</span>
        <span style="width:96px;text-align:right">${p.errors > 0 ? th`<span class="http-err http-err-5xx" title="非 2xx/3xx 响应，探针可能已失败">${p.errors.toFixed(0)}×err</span>` : ''}</span></div>`;
    }
    detail += '</div></div>';
  }

  // 消息按平台
  const msgEntries = Object.entries(msgByPlatform).sort((a,b) => (b[1].inbound+b[1].outbound)-(a[1].inbound+a[1].outbound));
  if (msgEntries.length) {
    const maxMsg = Math.max(...msgEntries.map(e => e[1].inbound+e[1].outbound), 1);
    detail += '<div class="card card-flat"><h3 class="card-title">' + icon('chat') + thc(' 消息按平台统计</h3><div class="metrics-rows">');
    for (const [plat, m] of msgEntries) {
      const total = m.inbound + m.outbound;
      detail += `<div style="display:flex;align-items:center;gap:8px;margin-bottom:6px">
        <span style="width:70px;flex-shrink:0;color:var(--text-primary)">${escapeHtml(plat)}</span>
        ${mbar((total/maxMsg*100).toFixed(0),'green')}
        <span style="width:70px;text-align:right">${total.toFixed(0)}</span>
        <span style="color:var(--success);font-size:11px">↓${m.inbound.toFixed(0)}</span>
        <span style="color:var(--accent);font-size:11px">↑${m.outbound.toFixed(0)}</span></div>`;
    }
    detail += '</div></div>';
  }

  // 实例状态（指标名仍是 adapter_status，属对外契约，不改）
  if (instanceStatuses.length) {
    detail += '<div class="card card-flat"><h3 class="card-title">' + icon('zap') + thc(' 实例状态</h3><div class="metrics-chips">');
    for (const a of instanceStatuses) {
      detail += `<span class="instance-chip" title="${escapeHtml(String(a.platform))} · ${a.connected ? t('在线') : t('离线')}">
        <span style="color:${a.connected?'var(--success)':'var(--danger)'}">${icon('dot', { size: 9 })}</span>
        ${platformHtml(a.platform, { size: 13 })}
        <strong>${escapeHtml(String(a.bot))}</strong>
        <span style="color:var(--text-muted);font-size:11px">${a.connected?t('在线'):t('离线')}</span>
      </span>`;
    }
    detail += '</div></div>';
  }

  // 请求平均耗时
  const durCounts = values.filter(v => v.name === 'http_request_duration_seconds_count');
  const durSums = values.filter(v => v.name === 'http_request_duration_seconds_sum');
  if (durCounts.length && durSums.length) {
    const durByPath = {};
    for (const v of durCounts) { const k = (v.labels.method||'')+' '+(v.labels.path||''); if(!durByPath[k])durByPath[k]={count:0,sum:0}; durByPath[k].count = v.value; }
    for (const v of durSums) { const k = (v.labels.method||'')+' '+(v.labels.path||''); if(!durByPath[k])durByPath[k]={count:0,sum:0}; durByPath[k].sum = v.value; }
    const durEntries = Object.entries(durByPath).filter(e=>e[1].count>0).sort((a,b)=>b[1].sum/b[1].count - a[1].sum/a[1].count);
    if (durEntries.length) {
      const maxAvg = Math.max(...durEntries.map(e=>e[1].sum/e[1].count), 0.001);
      detail += '<div class="card card-flat"><h3 class="card-title">' + icon('clock') + thc(' 请求平均耗时</h3><div class="metrics-rows">');
      for (const [key, d] of durEntries) {
        const avg = d.sum/d.count, p = key.split(' ');
        const c = avg<0.1?'green':avg<0.5?'yellow':'red';
        detail += `<div style="display:flex;align-items:center;gap:8px;margin-bottom:4px">
          <span style="width:50px;flex-shrink:0;color:var(--text-muted)">${escapeHtml(p[0]||'')}</span>
          <span style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--text-primary)">${escapeHtml(p.slice(1).join(' ')||'/')}</span>
          ${mbar((avg/maxAvg*100).toFixed(0),c)}
          <span style="width:60px;text-align:right;font-variant-numeric:tabular-nums">${(avg*1000).toFixed(1)}ms</span></div>`;
      }
      detail += '</div></div>';
    }
  }

  document.getElementById('metrics-detail').innerHTML = detail;
}

async function loadMetrics(isRefresh) {
  const loading = document.getElementById('metrics-loading');
  const contentArea = document.getElementById('metrics-content-area');
  const visual = document.getElementById('metrics-visual');
  const pre = document.getElementById('metrics-content');
  const status = document.getElementById('metrics-status');
  const err = document.getElementById('metrics-error');
  try {
    if (!isRefresh) {
      loading.style.display = 'block';
      contentArea.style.display = 'none';
    }
    err.style.display = 'none';
    status.textContent = isRefresh ? '' : t('加载中...');
    const res = await fetch('/api/v1/metrics', { headers: { 'Authorization': `Bearer ${apiKey}` } });
    if (!res.ok) throw new Error(await res.text());
    const text = await res.text();
    metricsRawText = text;
    pre.textContent = text;
    const parsed = parsePrometheus(text);
    // 计数/实例状态与 Overview 同源（见 fetchFleetSnapshot 注释）
    const fleet = await fetchFleetSnapshot().catch(() => null);
    renderMetricsVisual(parsed, fleet);
    if (!isRefresh) {
      loading.style.display = 'none';
      contentArea.style.display = 'block';
    }
    visual.style.display = metricsView === 'visual' ? 'block' : 'none';
    pre.style.display = metricsView === 'visual' ? 'none' : 'block';
    status.textContent = tf`共 ${Object.keys(parsed).length} 条指标数据`;
  } catch (e) {
    if (!isRefresh) {
      loading.innerHTML = t('加载失败: ') + escapeHtml(e.message);
      visual.style.display = 'none';
      pre.style.display = 'none';
    }
    err.textContent = t('加载失败: ') + escapeHtml(e.message);
    err.style.display = 'block';
    status.textContent = '';
  }
}

// 切换可视化 / 原始数据视图
document.getElementById('metrics-toggle-view').addEventListener('click', () => {
  const btn = document.getElementById('metrics-toggle-view');
  const visual = document.getElementById('metrics-visual');
  const pre = document.getElementById('metrics-content');
  if (metricsView === 'visual') {
    metricsView = 'raw';
    btn.innerHTML = icon('chart') + t('可视化');
    visual.style.display = 'none';
    pre.style.display = 'block';
  } else {
    metricsView = 'visual';
    btn.innerHTML = icon('code') + t('原始数据');
    visual.style.display = 'block';
    pre.style.display = 'none';
  }
});


