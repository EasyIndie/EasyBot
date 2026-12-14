// ─── Config Tab（只读）──────────────────────────────
// 配置**不支持运行时热更新**：`PUT /api/v1/config` 一律 409（需要审阅后重启）。
// 之前这里有一个「编辑 → 保存」流程，保存必然失败，等于给用户一个假按钮
// （点下去只得到「保存会被拒绝」）。现在只保留只读视图 + 复制 / 下载：
// 想改配置就去改 gateway.yaml 并重启，页面只负责「让你看见当前生效的到底是什么」。
let configData = null;

async function loadConfig() {
  const loading = document.getElementById('config-loading');
  const view = document.getElementById('config-view');
  try {
    loading.style.display = 'block';
    view.style.display = 'none';
    configData = await api('/api/v1/config');
    view.textContent = JSON.stringify(configData, null, 2);
    loading.style.display = 'none';
    view.style.display = 'block';
  } catch (e) {
    loading.innerHTML = t('加载失败: ') + escapeHtml(e.message);
  }
}

document.getElementById('config-refresh').addEventListener('click', () => loadConfig());

document.getElementById('config-copy').addEventListener('click', event => {
  if (configData === null) {
    showToast(t('配置还没加载完成'), 'error');
    return;
  }
  copyWithFeedback(event.currentTarget, JSON.stringify(configData, null, 2));
});

document.getElementById('config-download').addEventListener('click', () => {
  if (configData === null) {
    showToast(t('配置还没加载完成'), 'error');
    return;
  }
  const blob = new Blob([JSON.stringify(configData, null, 2)], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = 'easybot-config.json';
  document.body.appendChild(link);
  link.click();
  link.remove();
  // 立刻 revoke 在部分浏览器会取消下载，延后释放
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
  showToast(t('已下载当前生效配置（不含凭据）'), 'success');
});
