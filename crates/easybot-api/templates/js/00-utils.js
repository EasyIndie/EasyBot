// EasyBot 前端纯函数工具集（无顶层 DOM 访问，可被 vitest 单独加载测试）
// 由 build.rs 在 admin.js 之前内联到 gen/admin.html；function 声明会被提升，故 admin.js 可直接调用。

// ─── 消息类型标签 ──────────────────────────────
const MSG_TYPE_LABELS = {
  Text: '文本', Image: '图片', Audio: '音频', Video: '视频', File: '文件',
  Sticker: '贴纸', Animation: 'GIF', RichText: '富文本', Interactive: '卡片',
  Share: '分享', Location: '位置', Contact: '名片', Link: '链接',
  System: '系统', Unknown: '其他',
};
function msgTypeLabel(raw_data) {
  const t = raw_data?.msg_type;
  return t ? (MSG_TYPE_LABELS[t] || t) : '文本';
}

// 消息类型 → badge CSS 类名映射
const MSG_TYPE_BADGE = {
  Text: 'badge-type-text', Image: 'badge-type-image', Audio: 'badge-type-audio',
  Video: 'badge-type-video', File: 'badge-type-file', Sticker: 'badge-type-sticker',
  Animation: 'badge-type-anim', RichText: 'badge-type-rich', Interactive: 'badge-type-card',
  Share: 'badge-type-share', Location: 'badge-type-loc', Contact: 'badge-type-contact',
  Link: 'badge-type-link', System: 'badge-type-system', Unknown: 'badge-type-unknown',
};
function msgTypeBadgeClass(raw_data) {
  const t = raw_data?.msg_type;
  return MSG_TYPE_BADGE[t] || 'badge-type-text';
}

// ─── 状态 / 徽章 class 计算 ────────────────────
// 统一状态徽章 class 计算（返回修饰类名，配合 "badge" 基类使用）
// permanent: 是否永久停用（凭据拒绝等）。用于区分 "Failed" 的两种语义：
//   永久 → 红色（已停用，需人工介入）；瞬时 → 黄色（自动重连中，会自动恢复）
// 统一「这个 bot 到底正不正常」的展示语义（Bots / Adapters / WS 增量更新共用）。
//
// 设计原则：**空闲不是故障**。长期没人说话的 bot（Discord/飞书/QQ 常态）也是正常的，
// 不能显示成「传输异常」。返回 { text, cls, title }：
//
//   运行中   Connected + 无失败              （绿）
//   重试中   Connected + 有失败记录           （黄）
//   异常     Down / Created 等不可用状态      （红）
//   重连中   Failed 且非永久失败              （黄）
//   已停止   Stopped                          （灰）
//   连接中   Starting / Connecting / Reconnecting（蓝）
function adapterStatusView(state, connected, health, permanentFailure, retryAttempt) {
  const st = String(state || '');
  const retry = Number(retryAttempt || 0);
  const retryHint = retry > 0 ? `（已重试 ${retry} 次）` : '';

  if (st === 'Stopped') {
    return { text: '已停止', cls: 'badge-gray', title: '实例已停止，未连接到平台' };
  }
  if (st === 'Failed') {
    if (permanentFailure) {
      return { text: '失败', cls: 'badge-red', title: '凭据被拒绝等永久失败，需人工处理' };
    }
    return { text: '重连中', cls: 'badge-yellow', title: '连接失败，正在自动重连' + retryHint };
  }
  if (st === 'Connected' && connected) {
    if (health === 'Down') {
      return { text: '异常', cls: 'badge-red', title: '后台任务无心跳，健康监测将介入重连' };
    }
    if (health === 'Degraded') {
      return { text: '重试中', cls: 'badge-yellow', title: '连接仍在，但传输层近期有失败' + retryHint };
    }
    // Healthy 或未知（旧插件/未上报）都视为正常
    return { text: '运行中', cls: 'badge-green', title: '已连接平台，工作正常（空闲属正常，不代表故障）' };
  }
  if (st === 'Connecting' || st === 'Starting' || st === 'Reconnecting') {
    return { text: '连接中', cls: 'badge-blue', title: '正在建立连接' };
  }
  return { text: st || '未知', cls: 'badge-gray', title: '' };
}

// 相对时间：「刚刚 / 3 分钟前 / 2 小时前 / 3 天前」；无效或空 → "-"
// 用于 Bots 表格的「最近消息」列，让空闲 bot 一眼可辨（空闲不是故障）。
function formatRelativeTime(tsMs) {
  if (!tsMs || !Number.isFinite(Number(tsMs))) return '-';
  const diff = Date.now() - Number(tsMs);
  if (diff < 0) return '刚刚';
  const sec = Math.floor(diff / 1000);
  if (sec < 60) return '刚刚';
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min} 分钟前`;
  const hour = Math.floor(min / 60);
  if (hour < 24) return `${hour} 小时前`;
  const day = Math.floor(hour / 24);
  if (day < 30) return `${day} 天前`;
  const month = Math.floor(day / 30);
  if (month < 12) return `${month} 个月前`;
  return `${Math.floor(month / 12)} 年前`;
}

function statusBadgeClass(status, connected, health, permanent) {
  if (connected) {
    // 适配器已连接但传输层不健康 → 警告色
    if (health === 'Degraded' || health === 'Down') return 'badge-yellow';
    return 'badge-green';
  }
  if (status === 'Failed') return permanent ? 'badge-red' : 'badge-yellow';
  if (status === 'Connecting' || status === 'Starting' || status === 'Disconnecting' || status === 'Stopping') return 'badge-blue';
  if (status === 'Reconnecting') return 'badge-yellow';
  return 'badge-gray';
}

// 平台 → badge class
function platformBadgeClass(p) { return 'badge-platform-' + p; }

// 会话类型 → badge class
function chatTypeBadgeClass(t) { return 'badge-chattype-' + t; }

// 消息角色 → badge class
function msgRoleBadgeClass(r) {
  const map = { 'User': 'badge-role-User', 'Assistant': 'badge-role-Assistant' };
  return map[r] || 'badge-gray';
}

// ─── 文本 / 格式化工具 ─────────────────────────
// 截断长文本（用于失败原因副标题）
function truncateText(s, max) {
  return s.length > max ? s.slice(0, max - 1) + '…' : s;
}

// 毫秒 → 人类可读时长（如 "1m30s"）
function fmtDuration(ms) {
  const s = Math.max(1, Math.round(ms / 1000));
  if (s < 60) return s + 's';
  const m = Math.floor(s / 60);
  return m + 'm' + (s % 60 ? `${s % 60}s` : '');
}

// 生成适配器卡片副标题的"重试/失败原因"文本（无信息时返回 ''）
function adapterRetryText(a) {
  const permanent = a.permanent_failure || false;
  const parts = [];
  if (a.status === 'Failed') {
    if (permanent) {
      parts.push('已停用（不再自动重试）');
    } else {
      const label = a.retry_attempt > 0 ? `自动重连中 (第 ${a.retry_attempt} 次)` : '自动重连中';
      parts.push(label);
    }
  }
  if (a.last_error) {
    parts.push(truncateText(String(a.last_error), 60));
  }
  return parts.join(' · ');
}

// 统一进度条 HTML（百分比，标签）
function renderProgressBar(percent, label) {
  const c = percent < 60 ? 'fill-green' : percent < 80 ? 'fill-yellow' : 'fill-red';
  return `<div class="progress-bar"><div class="fill ${c}" style="width:${percent}%"></div></div><span style="font-size:13px">${label || percent.toFixed(1) + '%'}</span>`;
}

// ─── Prometheus 指标工具 ───────────────────────
// 解析 Prometheus text/plain 格式，返回 { metricKey: { name, labels, value } }
function parsePrometheus(text) {
  const out = {};
  const lines = text.split('\n');
  for (const line of lines) {
    if (!line || line.startsWith('#')) continue;
    const m = line.match(/^([a-zA-Z_][a-zA-Z0-9_:]*)(?:\{([^}]*)\})?\s+(-?[0-9]+(?:\.[0-9]+)?(?:e[+-]?[0-9]+)?)/);
    if (!m) continue;
    const name = m[1];
    const labelsStr = m[2] || '';
    const value = parseFloat(m[3]);
    const labels = {};
    if (labelsStr) {
      labelsStr.split(',').forEach(pair => {
        const kv = pair.match(/(\w+)="([^"]*)"/);
        if (kv) labels[kv[1]] = kv[2];
      });
    }
    const key = name + (labelsStr ? '{' + labelsStr + '}' : '');
    out[key] = { name, labels, value };
  }
  return out;
}

function mbar(pct, color) {
  return `<div class="mbar" style="flex:1"><div class="fill mbar-fill-${color}" style="width:${Math.min(pct,100)}%"></div></div>`;
}

// ─── HTML 转义 ─────────────────────────────────
function escapeHtml(str) {
  const div = document.createElement('div');
  div.textContent = str;
  return div.innerHTML;
}
