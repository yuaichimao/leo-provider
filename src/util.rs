//! 通用工具：取值、清洗、校验。

use serde_json::Value;

/// 从多个候选 key 里取第一个非空字符串。
pub fn text(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| {
            value
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_string()
}

/// 字符串或数字统一转成 String。
pub fn scalar(value: &Value) -> String {
    value
        .as_str()
        .map(str::trim)
        .map(str::to_string)
        .or_else(|| value.as_i64().map(|v| v.to_string()))
        .or_else(|| value.as_u64().map(|v| v.to_string()))
        .unwrap_or_default()
}

/// 去掉控制字符并截断到 max 个字符。
///
/// ── 为什么要去控制字符 ──
///
/// 上游对含 \0 \x1b 这类控制字符的输入会直接 400。
/// 而从剪贴板粘贴的 cookie 经常带 \r \n \t。
pub fn safe_text(value: &str, max: usize) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control() || *ch == '\n')
        .take(max)
        .collect()
}

/// 校验并规范化一个 token / cookie 片段。
///
/// cookie 模式会额外拒绝 `;` 和 `,` —— 那是多个 cookie 的分隔符，
/// 说明用户粘了整行而不是单个值。
pub fn credential(value: &str, cookie: bool) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("凭据不能为空".into());
    }
    if value.len() > 8192 {
        return Err("凭据过长（上限 8192 字节）".into());
    }
    if !value.is_ascii() {
        return Err("凭据含非 ASCII 字符，请只粘贴英文与符号".into());
    }
    let bad = value.bytes().any(|b| {
        b.is_ascii_control() || b.is_ascii_whitespace() || (cookie && matches!(b, b';' | b','))
    });
    if bad {
        return Err(if cookie {
            "Cookie 格式异常：只填单个值，不要带分号、逗号或换行".into()
        } else {
            "凭据格式异常：不要带空格或换行".into()
        });
    }
    Ok(value.to_string())
}

/// 把 "a=1; b=2" 这种整行 cookie 拆成 map。
///
/// 用户从浏览器 DevTools 复制的一般是整行，我们需要取出
/// ks_* 系列设备链字段和 session 字段。
pub fn parse_cookie_header(raw: &str) -> Vec<(String, String)> {
    raw.split(';')
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            let (key, value) = part.split_once('=')?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() {
                return None;
            }
            Some((key.to_string(), value.to_string()))
        })
        .collect()
}

/// 从一批 cookie 里挑出有意义的那些。
///
/// 小猿的真实 cookie 字段名是 `sess` / `userid` / `g_sess` / `persistent` / `ks_*`，
/// 而不是通用的 `session`。所以这里把这些名字都列进白名单，
/// 否则 normalize 会把真正的登录态整个丢掉只剩 ks_* 设备链。
pub fn pick_auth_cookies(pairs: &[(String, String)]) -> Vec<(String, String)> {
    let keep_exact = [
        "session", "sessionid", "sid", "token", "leo_session", "leoaccountid",
        "sess", "userid", "user_id", "g_sess", "persistent", "leouserid",
        "yfd_u", "__sub_user_infos__", "g_loc",
    ];
    pairs
        .iter()
        .filter(|(key, _)| {
            let lower = key.to_lowercase();
            keep_exact.iter().any(|k| lower == k.to_lowercase())
                || lower.starts_with("ks_")
                || lower.starts_with("leo_")
                || lower.starts_with("yfd_")
        })
        .cloned()
        .collect()
}

/// 把 cookie 对拼回 header 字符串。
pub fn join_cookies(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// 从 cookie 里提取 userid。
///
/// 小猿的 userid 有时在 `userId` cookie 里，有时在 JWT 的 payload 里。
/// 找不到就返回空串，上层用哈希兜底。
pub fn extract_user_id(pairs: &[(String, String)]) -> String {
    for (key, value) in pairs {
        let lower = key.to_lowercase();
        if matches!(lower.as_str(), "userid" | "user_id" | "leouserid") {
            let cleaned = value.trim();
            if !cleaned.is_empty() && cleaned.chars().all(|c| c.is_ascii_digit()) {
                return cleaned.to_string();
            }
        }
    }
    // 退化路径：扫 JWT
    for (_, value) in pairs {
        if let Some(id) = jwt_user_id(value) {
            return id;
        }
    }
    String::new()
}

/// 从 JWT 的 payload 段里取 uid / userId 字段。
///
/// 只读不验签 —— 我们只需要一个稳定的账号标识，不校验真实性。
fn jwt_user_id(token: &str) -> Option<String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    let mut parts = token.split('.');
    parts.next()?;
    let payload = parts.next()?;
    let decoded = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let value: Value = serde_json::from_slice(&decoded).ok()?;
    for key in ["uid", "userId", "user_id", "sub"] {
        if let Some(id) = value.get(key) {
            let text = scalar(id);
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

/// 稳定哈希，用于没有 userid 时生成账号标识。
pub fn short_hash(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    digest[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// 从 URL 里取 hostname，用于判断来源域名。
pub fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

/// 通过宿主随机源生成 `len` 个字节。取不到时用时间戳兜底（非加密强随机，仅作 PKCS1 填充）。
pub fn random_bytes(len: usize) -> Vec<u8> {
    use base64::Engine;
    if len == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(len);
    if let Ok(v) = agent2api_wasm_sdk::host("random.bytes", serde_json::json!({ "length": len }))
    {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD
            .decode(v.as_str().unwrap_or(""))
        {
            out.extend_from_slice(&bytes);
        }
    }
    if out.len() < len {
        // 兜底：用当前时间反复哈希补齐，保证非零
        let mut seed = agent2api_wasm_sdk::now()
            .to_string()
            .into_bytes();
        while out.len() < len {
            seed.push((out.len() % 251) as u8);
            use sha2::Digest;
            let h = sha2::Sha256::digest(&seed);
            out.extend_from_slice(&h);
            seed.clear();
        }
        out.truncate(len);
    }
    for b in out.iter_mut() {
        if *b == 0 {
            *b = 0x01;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_parsing() {
        let pairs = parse_cookie_header("session=abc; ks_device=xyz; _ga=1");
        assert_eq!(pairs.len(), 3);
        let kept = pick_auth_cookies(&pairs);
        // session 和 ks_device 保留，_ga 丢掉
        assert_eq!(kept.len(), 2);
        assert_eq!(join_cookies(&kept), "session=abc; ks_device=xyz");
    }

    #[test]
    fn credential_rejects_semicolon() {
        assert!(credential("abc;def", true).is_err());
        assert!(credential("abc-def", true).is_ok());
    }
}