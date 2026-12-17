//! 小猿登录（ape-api 通道）与设备链补齐。
//!
//! ── 为什么不用 xyks 的 /leo-auth/* ──
//!
//! 实测 xyks.yuanfudao.com/leo-auth/* 会被网关的 solar-encoder 拦死（406/417），
//! 永远走不通。Android 客户端实际走的是 ape-api.yuanfudao.com：
//!
//! ```text
//! POST /verifier/android/sms        form: phone=RSA(手机号)             → 200 即成功
//! POST /accounts/android/safe/login form: phone=RSA(手机号)
//!                                          verification=RSA(验证码)     → 短信登录
//!                                          autoRegister=true
//!                                   form: phone=明文  password=RSA(密码) → 密码登录
//! ```
//!
//! 两者都下发 Set-Cookie：sess / userid / g_sess / persistent / ks_*。
//! 新账号常常缺 ks_* 设备链，补不上则 PK / 出题恒定 400，
//! 所以登录成功后若缺 ks_*，从内置设备链池随机补一份。

use crate::{account, rsa, util};
use agent2api_wasm_sdk::{http, json, Error, Result, Value};

const APE_BASE: &str = "https://ape-api.yuanfudao.com";
const UA_APP: &str = "okhttp/4.9.2";

/// 内置设备链池（由 tools 脚本从 ks_persistent*.txt 导出）。


/// 构造 ape-api 用的请求头。
fn app_headers() -> Value {
    json!({
        "User-Agent": UA_APP,
        "Content-Type": "application/x-www-form-urlencoded",
    })
}

/// 从 Set-Cookie 响应头里吸收 cookie 对。
fn absorb_set_cookies(pairs: &mut Vec<(String, String)>, values: &[&str]) {
    for raw in values {
        let first = raw.split(';').next().unwrap_or("");
        if let Some((k, v)) = first.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if k.is_empty() || v.is_empty() {
                continue;
            }
            if let Some(existing) = pairs.iter_mut().find(|(key, _)| key == k) {
                existing.1 = v.to_string();
            } else {
                pairs.push((k.to_string(), v.to_string()));
            }
        }
    }
}

/// 表单 URL 编码。
fn form_encode(params: &[(String, String)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", encode_uri_component(k), encode_uri_component(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// 最小百分号编码（RFC 3986）。
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub struct PostReply {
    pub status: u16,
    pub text: String,
}

/// 向 ape-api 发一个表单 POST，并把 Set-Cookie 收进 `jar`。
pub fn post_form(url: &str, form: &[(String, String)], jar: &mut Vec<(String, String)>) -> Result<PostReply> {
    let body = form_encode(form);
    let mut headers = app_headers();
    if let Some(obj) = headers.as_object_mut() {
        obj.insert("Content-Length".into(), json!(body.len()));
    }
    let reply = http::open_raw_timeout(
        "POST",
        url,
        headers,
        Some(body.as_bytes()),
        30_000,
    )?;
    let status = reply.status;
    absorb_set_cookies(jar, &reply.header_values("set-cookie"));
    let text = String::from_utf8_lossy(&reply.bytes(256 * 1024)?).to_string();
    Ok(PostReply { status, text })
}

/// 登录后补齐设备链：缺 ks_persistent / ks_deviceid 时从内置池随机挑一份。
fn fill_chain(jar: &mut Vec<(String, String)>) -> bool {
    let has_chain = jar.iter().any(|(k, _)| {
        k == "ks_persistent" || k == "ks_deviceid" || k == "ks_sess"
    });
    if has_chain {
        return false;
    }
    let parsed: Value = match serde_json::from_str(crate::builtin_chains::CHAINS_JSON) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let Some(chains) = parsed.as_array() else {
        return false;
    };
    if chains.is_empty() {
        return false;
    }
    let seed = util::random_bytes(4);
    let idx = ((seed[0] as usize) << 8 | seed[1] as usize) % chains.len();
    if let Some(cookies) = chains[idx].get("cookies").and_then(Value::as_array) {
        for c in cookies {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("");
            let value = c.get("value").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() && !value.is_empty() {
                if let Some(existing) = jar.iter_mut().find(|(k, _)| k == name) {
                    existing.1 = value.to_string();
                } else {
                    jar.push((name.to_string(), value.to_string()));
                }
            }
        }
        return true;
    }
    false
}

/// 从 cookie 对里组装最终 secret。
fn build_account(jar: &mut Vec<(String, String)>, phone: &str, kind: &str) -> Result<Value> {
    let filled = fill_chain(jar);
    let pairs = util::parse_cookie_header(&util::join_cookies(jar));
    let kept = util::pick_auth_cookies(&pairs);
    let kept = if kept.is_empty() { pairs } else { kept };
    let cookie = util::join_cookies(&kept);
    if cookie.is_empty() {
        return Err(Error::http(502, "登录成功但上游没有返回 cookie，请改用 Cookie 登录"));
    }
    let user_id = util::extract_user_id(&kept);
    let label = account::mask_phone(phone);
    let device_id = jar
        .iter()
        .find(|(k, _)| k == "ks_deviceid")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let _ = kind;
    let _ = filled;
    Ok(account::build_normalized(
        kind.to_string(),
        cookie,
        &user_id,
        &label,
        &device_id,
    ))
}

/// 发送短信验证码。
pub fn send_sms(phone: &str) -> Result<Value> {
    let encrypted = rsa::encrypt(phone).map_err(|e| Error::http(400, e))?;
    let mut jar: Vec<(String, String)> = Vec::new();
    let url = format!("{APE_BASE}/verifier/android/sms");
    let reply = post_form(&url, &[("phone".into(), encrypted)], &mut jar)?;
    if reply.status == 200 {
        return Ok(json!({ "ok": true }));
    }
    // 连续发码：403 {"message":"已发送短信验证码"} 是冷却，不是失败
    if reply.status == 403 && reply.text.contains("已发送短信验证码") {
        return Ok(json!({ "ok": true, "cooldown": true }));
    }
    let msg = serde_json::from_str::<Value>(&reply.text)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| reply.text.chars().take(150).collect());
    Err(Error::http(502, format!("发送验证码失败（HTTP {}）：{msg}", reply.status)))
}

/// 短信验证码登录 → 账号 secret。
pub fn login_by_sms(phone: &str, code: &str) -> Result<Value> {
    let phone_enc = rsa::encrypt(phone).map_err(|e| Error::http(400, e))?;
    let code_enc = rsa::encrypt(code).map_err(|e| Error::http(400, e))?;
    let mut jar: Vec<(String, String)> = Vec::new();
    let url = format!("{APE_BASE}/accounts/android/safe/login");
    let reply = post_form(
        &url,
        &[
            ("phone".into(), phone_enc),
            ("verification".into(), code_enc),
            ("autoRegister".into(), "true".into()),
        ],
        &mut jar,
    )?;
    if reply.status != 200 {
        let msg = serde_json::from_str::<Value>(&reply.text)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| reply.text.chars().take(200).collect());
        return Err(Error::http(401, format!("登录失败（HTTP {}）：{msg}", reply.status)));
    }
    build_account(&mut jar, phone, "sms")
}

/// 密码登录 → 账号 secret。
pub fn login_by_password(phone: &str, password: &str) -> Result<Value> {
    let pwd_enc = rsa::encrypt(password).map_err(|e| Error::http(400, e))?;
    let mut jar: Vec<(String, String)> = Vec::new();
    let url = format!("{APE_BASE}/accounts/android/safe/login");
    let reply = post_form(
        &url,
        &[
            ("phone".into(), phone.to_string()),
            ("password".into(), pwd_enc),
        ],
        &mut jar,
    )?;
    if reply.status != 200 {
        let msg = serde_json::from_str::<Value>(&reply.text)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| reply.text.chars().take(200).collect());
        return Err(Error::http(401, format!("登录失败（HTTP {}）：{msg}", reply.status)));
    }
    build_account(&mut jar, phone, "password")
}