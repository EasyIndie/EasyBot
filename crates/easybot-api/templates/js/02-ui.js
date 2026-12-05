// ─── 管理后台基础组件（按钮 / 字段 / 提示）──────────────────────
// 为什么抽出来：按钮的「图标 + 文字」间距、字段的「标签 + 输入 + 说明」
// 在几十处重复出现过，字号/间距一旦各写各的就会逐渐歪掉。这里统一产出一份
// 结构，样式集中在 css/components 部分（admin.css），改一处全站生效。

/**
 * 生成一个按钮。
 * @param {{label: string, icon?: string, variant?: 'primary'|'danger'|'ghost',
 *          size?: 'sm', disabled?: boolean, title?: string, dataset?: Record<string,string>,
 *          className?: string, iconSize?: number}} options
 * @returns {string} HTML
 */
function uiButton(options) {
  const {
    label = '', icon: iconName = '', variant = '', size = '', disabled = false,
    title = '', dataset = {}, className = '', iconSize,
  } = options;
  const classes = ['btn'];
  if (variant) classes.push('btn-' + variant);
  if (size) classes.push('btn-' + size);
  if (className) classes.push(className);

  const attrs = [];
  if (disabled) attrs.push('disabled');
  if (title) attrs.push(`title="${escapeHtml(title)}"`);
  for (const [key, value] of Object.entries(dataset)) {
    attrs.push(`data-${escapeHtml(key)}="${escapeHtml(String(value))}"`);
  }
  const glyph = iconName ? icon(iconName, { size: iconSize || (size === 'sm' ? 12 : 14) }) : '';
  return `<button type="button" class="${classes.join(' ')}" ${attrs.join(' ')}>${glyph}${escapeHtml(label)}</button>`;
}

/**
 * 一个表单字段（标签 + 输入 + 说明）。
 * @param {{id: string, label: string, type?: string, value?: string, placeholder?: string,
 *          hint?: string, disabled?: boolean, autocomplete?: string, mono?: boolean,
 *          onInput?: string, tag?: string}} options
 */
function uiField(options) {
  const {
    id, label, type = 'text', value = '', placeholder = '', hint = '',
    disabled = false, autocomplete = 'off', mono = false, tag = '',
  } = options;
  const inputAttrs = [
    `id="${escapeHtml(id)}"`,
    `type="${escapeHtml(type)}"`,
    `value="${escapeHtml(value)}"`,
    placeholder ? `placeholder="${escapeHtml(placeholder)}"` : '',
    `autocomplete="${escapeHtml(autocomplete)}"`,
    disabled ? 'disabled' : '',
    mono ? 'spellcheck="false"' : '',
  ].filter(Boolean).join(' ');
  const tagHtml = tag ? ` <span class="label-tag">${escapeHtml(tag)}</span>` : '';
  const hintHtml = hint ? `<div class="field-hint">${hint}</div>` : '';
  return `<div class="form-group">
      <label for="${escapeHtml(id)}">${escapeHtml(label)}${tagHtml}</label>
      <input ${inputAttrs}>
      ${hintHtml}
    </div>`;
}

/**
 * 提示条（info / warning / danger / success）。
 * @param {{tone?: string, iconName?: string, html: string, className?: string}} options
 */
function uiNote(options) {
  const { tone = 'info', iconName = 'info', html = '', className = '' } = options;
  return `<div class="ui-note ui-note-${escapeHtml(tone)} ${escapeHtml(className)}">
      <span class="ui-note-icon">${icon(iconName, { size: 14 })}</span>
      <div class="ui-note-body">${html}</div>
    </div>`;
}

/**
 * 空态区块（图标 + 标题 + 说明 + 可选动作）。
 */
function uiEmptyState({ iconName = 'bot', title = '', description = '', actionHtml = '' }) {
  return `<div class="ui-empty">
      <div class="ui-empty-icon">${icon(iconName, { size: 28 })}</div>
      <div class="ui-empty-title">${escapeHtml(title)}</div>
      ${description ? `<p class="ui-empty-desc">${description}</p>` : ''}
      ${actionHtml}
    </div>`;
}
