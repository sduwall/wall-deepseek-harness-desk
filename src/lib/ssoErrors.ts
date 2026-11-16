/**
 * IdP 用标准 OAuth 错误码返回，这里翻译成对用户有意义的中文提示。
 *
 * access_denied 是准入策略（管理员账号仅可在管控端登录），必须与「口令错误」
 * 明确区分，否则用户只会看到一句无从下手的「授权失败」。
 */
export function formatLoginError(raw: string): string {
  if (raw.includes("access_denied")) {
    return "该账号无权登录桌面客户端（管理员账号请在管控端登录）。";
  }
  if (raw.includes("invalid_grant") || raw.includes("用户名或密码错误")) {
    return "用户名或密码错误。";
  }
  if (raw.includes("invalid_client")) {
    return "客户端未在统一身份认证服务中注册。";
  }
  if (raw.includes("redirect_uri 未注册")) {
    return "回环地址未注册，请检查统一身份认证配置。";
  }
  return raw;
}
