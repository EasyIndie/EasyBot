// ─── 服务端结构化错误翻译（docs/21 i18n：API 错误 code + details.messageKey + params）──
//
// 服务端 `error.details = { messageKey: "<ASCII 稳定键>", params: { name: value } }`；
// 这里把 ASCII 键映射到 msgid（中文原文）再走 `t()`，译文仍在 `i18n/*.json`。
// 未知键或旧版服务端（无 details）回退 `error.message` 原文（支持整句命中目录）。

function serverErrorMessage(key, params) {
  switch (key) {
    case 'admin_password_not_configured': return t('管理后台未配置密码', params);
    case 'admin_password_invalid': return t('密码错误', params);
    case 'admin_current_password_invalid': return t('当前密码不正确', params);
    case 'api_key_name_empty': return t('name 不能为空', params);
    case 'api_key_name_too_long': return t('name 不能超过 {max} 个字符', params);
    case 'api_key_name_invalid': return t('name 只能包含字母、数字、横线、下划线和空格', params);
    case 'api_key_permissions_too_many': return t('permissions 数量超过上限', params);
    case 'api_key_permissions_duplicate': return t('permissions 不得包含重复项', params);
    case 'api_key_permission_unknown': return t('无效的权限: {permission}', params);
    case 'api_key_limit_reached': return t('API Key 数量已达到上限 ({max})', params);
    case 'api_key_rpm_out_of_range': return t('requests_per_minute 必须在 1 到 1000000 之间', params);
    case 'api_key_not_found': return t('API Key 未找到', params);
    case 'api_key_purge_not_revoked': return t('只能删除已吊销的 Key，且 Key 必须存在', params);
    case 'api_key_role_conflict': return t('role 与 permissions 不能同时指定', params);
    case 'api_key_role_unknown': return t('未知角色: {role}', params);
    case 'message_metadata_too_large': return t('metadata 超过最大大小 {max} 字节', params);
    case 'send_timeout': return t('send_message 超时 ({seconds}s)', params);
    case 'batch_targets_exceeded': return t('最多支持 {max} 个目标，当前 {count} 个', params);
    case 'plugin_install_timeout': return t('插件安装超时（180s）：请检查网络或查看日志', params);
    case 'plugin_uninstall_timeout': return t('插件卸载超时（30s）：插件进程可能未响应，请查看日志', params);
    case 'plugin_enable_timeout': return t('插件启用超时（60s）：请查看日志', params);
    case 'plugin_disable_timeout': return t('插件禁用超时（60s）：请查看日志', params);
    case 'permission_required': return t('需要权限 {perm}', params);
    default: return null;
  }
}

/** 翻译服务端错误：优先结构化 messageKey（带参数），否则整句命中目录，最后原文。 */
function tServer(message, details) {
  const key = details && typeof details.messageKey === 'string' ? details.messageKey : '';
  const params = details && details.params && typeof details.params === 'object' ? details.params : undefined;
  if (key) {
    const translated = serverErrorMessage(key, params);
    if (translated !== null) return translated;
  }
  const base = typeof message === 'string' && message ? message : '';
  if (!base) return key;
  // 整句回退：直接查目录（不经过 t()，因为 base 是运行期变量）
  const translated = i18nLookup(currentLocale, base)
    ?? i18nLookup(I18N_DATA.defaultLocale, base)
    ?? base;
  return i18nFormat(translated, params);
}
