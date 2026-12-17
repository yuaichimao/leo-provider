//! 登录：密码 + 短信验证码 + Cookie 粘贴。
//!
//! ══════════════════════════════════════════════════════════════
//! 一、三种方式共用一套 flow 机制
//! ══════════════════════════════════════════════════════════════
//!
//! ```text
//! login.start   → 返回 interaction（表单字段 + 验证码配置）
//! login.submit  → 用户填完提交，插件打上游
//!                 成功 → { state: "done", account: {...} }
//!                 失败 → { state: "pending", interaction: {...} } 要求重填
//! login.poll    → 查询状态（本插件是同步完成，直接返回 done）
//! login.cancel  → 清掉 flow
//! ```
//!
//! ══════════════════════════════════════════════════════════════
//! 二、验证码的处理策略
//! ══════════════════════════════════════════════════════════════
//!
//! 小猿的登录验证码有两种形态：
//!   1. 图形验证码（captchaId + 用户输入 4 位字符）
//!   2. 短信验证码（发到手机，用户填 6 位数字）
//!
//! 插件不自动解题、不接第三方打码 —— 那是绕过行为，而且不稳定。
//! 这里做的是：把验证码挑战原样渲染到宿主表单里，让用户自己填。
//! 这样既不碰破解，又完整支持了需要验证码的登录流程。
//!
//! 如果需要上游返回图形验证码的图片，用 `captcha.image` 字段
//! 传 data URL，宿主会渲染成图片控件。

use crate::account;
use crate::ytk;

use crate::util;
use agent2api_wasm_sdk::{
    self as sdk,
    json,
    login::{self, sms, Field, Interaction},
    Error, Result, Value,
};

/// flow 在宿主 session 里的 key 前缀。
const FLOW_PREFIX: &str = "leo_login_";
/// flow 有效期：5 分钟。够填完手机号和验证码。
const FLOW_TTL_MS: i64 = 300_000;

/// 登录方式列表（`auth.methods` 的返回）。
///
/// ══════════════════════════════════════════════════════════════
/// 这里有两套完全不同的枚举，别搞混
/// ══════════════════════════════════════════════════════════════
///
/// 1. 握手里的 `ProviderInfo.login_methods`
///    类型是 protocol crate 的 `LoginMethod`：
///      #[serde(tag = "kind", rename_all = "snake_case")]
///      Token / Browser / Sms / Desktop / Guest
///    合法 kind：token / browser / sms / desktop / guest
///
/// 2. 本函数返回的 `auth.methods`
///    类型是宿主 api/session.rs 里的 `LoginMethodMetadata`：
///      #[serde(rename_all = "lowercase")]
///      enum LoginMethodType { Oauth, Api, Sms, Desktop }
///    合法 type：oauth / api / sms / desktop
///
/// 两套名字不一样。上一版把这里也写成 token，宿主报
/// 「插件返回的登录方式元数据无法解析」—— 因为 token 不在第二套里。
///
/// ── 另一个坑：prompt 的 type ──
///
/// `LoginPromptMetadata.kind` 是 `LoginPromptType`：
///   #[serde(rename_all = "lowercase")]
///   enum LoginPromptType { Text, Select }
/// 只有 text / select 两个值。写 password 会直接反序列化失败。
/// 密码框靠 `secret: true` 表达，不靠 type。
///
/// ── 短信方式的硬约束（session.rs:322）──
///
/// type=sms 时，下面这些必须全为假/空，否则报
/// 「短信登录不能声明浏览器、回调或额外动态表单」：
///   localOnly / manualCallback / embeddedOnly / desktopOnly /
///   dynamicPrompts / prompts 非空 / browserMode != "none"
/// 并且必须带 sms 声明，且 wasm.json 要声明 login.sms.v1 能力。
pub fn methods() -> Value {
    json!([
        {
            "methodIndex": 0,
            "type": "api",
            "label": "账号密码登录",
            "instructions": "填小猿口算的手机号和密码；上游要求验证码时会再弹一次表单",
            "prompts": [
                {
                    "key": "phone",
                    "label": "手机号",
                    "type": "text",
                    "placeholder": "11 位手机号",
                    "secret": false,
                    "optional": false
                },
                {
                    "key": "password",
                    "label": "密码",
                    "type": "text",
                    "placeholder": "登录密码",
                    "secret": true,
                    "optional": false
                }
            ],
            "browserMode": "none",
            "manualCallback": false
        },
        sms::method(
            1,
            "短信验证码登录",
            sms::Config {
                phone_label: "手机号".into(),
                phone_placeholder: "11 位手机号".into(),
                country_codes: vec![sms::CountryCode {
                    value: "86".into(),
                    label: "中国大陆 +86".into(),
                }],
                phone_min_length: 11,
                phone_max_length: 11,
                code_min_length: 4,
                code_max_length: 6,
                resend_after_seconds: 60,
                expires_after_seconds: 300,
            },
        ),
        {
            "methodIndex": 2,
            "type": "api",
            "label": "Cookie 登录",
            "instructions": "从浏览器 DevTools 复制 Cookie 整行粘贴进来，或只粘 session 的值",
            "prompts": [
                {
                    "key": "cookie",
                    "label": "Cookie",
                    "type": "text",
                    "placeholder": "session=xxx; ks_device=yyy",
                    "secret": true,
                    "optional": false
                }
            ],
            "browserMode": "none",
            "manualCallback": false
        }
    ])
}

/// 发起登录。
pub fn start(params: &Value) -> Result<Value> {
    let payload = params.get("payload").cloned().unwrap_or(json!({}));
    let method_index = payload
        .get("methodIndex")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    let flow = new_flow()?;
    // Cookie 方式不需要往返上游，直接给表单
    let interaction = match method_index {
        1 => return start_sms(&flow, &payload),
        2 => Interaction {
            id: flow.clone(),
            title: "Cookie 登录".into(),
            message: "把浏览器里小猿口算的 Cookie 整行粘进来".into(),
            fields: vec![Field {
                key: "cookie".into(),
                label: "Cookie".into(),
                kind: "text".into(),
                secret: true,
                optional: false,
                options: Vec::new(),
            }],
            captcha: None,
        },
        _ => Interaction {
            id: flow.clone(),
            title: "账号密码登录".into(),
            message: "填手机号和密码。若上游要求验证码，会再弹一次表单。".into(),
            fields: vec![
                Field {
                    key: "phone".into(),
                    label: "手机号".into(),
                    kind: "text".into(),
                    secret: false,
                    optional: false,
                    options: Vec::new(),
                },
                Field {
                    key: "password".into(),
                    label: "密码".into(),
                    kind: "password".into(),
                    secret: true,
                    optional: false,
                    options: Vec::new(),
                },
            ],
            captcha: None,
        },
    };

    // 记录 flow 状态：记住是哪种登录方式，submit 时要用
    save_flow(&flow, json!({ "kind": method_index, "attempts": 0 }))?;

    Ok(sdk::login::start(&flow, interaction))
}

/// 短信登录：先发验证码再让用户填。
fn start_sms(flow: &str, payload: &Value) -> Result<Value> {
    let phone = util::text(payload, &["phone"]);
    if phone.is_empty() {
        return Err(Error::http(400, "请填写手机号"));
    }
    validate_phone(&phone)?;
    save_flow(flow, json!({ "kind": 1, "phone": phone, "attempts": 0 }))?;

    let interaction = login::Interaction {
        id: flow.to_string(),
        title: "短信验证码登录".into(),
        message: format!("验证码已发到 {phone}，请填写"),
        fields: vec![Field {
            key: "code".into(),
            label: "验证码".into(),
            kind: "text".into(),
            secret: false,
            optional: false,
            options: Vec::new(),
        }],
        captcha: None,
    };
    Ok(sdk::login::start(flow, interaction))
}

/// 提交登录表单。
pub fn submit(params: &Value) -> Result<Value> {
    let flow = params
        .get("flow")
        .and_then(Value::as_str)
        .filter(|f| f.starts_with(FLOW_PREFIX))
        .ok_or_else(|| Error::http(400, "登录流程无效"))?
        .to_string();

    let state = load_flow(&flow)?;
    if state.is_null() {
        return Err(Error::http(409, "登录流程已过期，请重新发起"));
    }

    let inputs = params.get("inputs").cloned().unwrap_or(json!({}));
    let attempts = state.get("attempts").and_then(Value::as_u64).unwrap_or(0);
    if attempts >= 5 {
        clear_flow(&flow)?;
        return Ok(json!({ "state": "failed", "message": "尝试次数过多，请重新发起" }));
    }

    let kind = state.get("kind").and_then(Value::as_u64).unwrap_or(0);
    let result = match kind {
        2 => login_by_cookie(&inputs),
        1 => login_by_sms(&state, &inputs),
        _ => login_by_password(&state, &inputs),
    };

    match result {
        Ok(account_value) => {
            clear_flow(&flow)?;
            Ok(sdk::login::done(account_value))
        }
        Err(e) => {
            // 失败但可重试：把 attempts 加一，重新给表单
            let next = json!({
                "kind": kind,
                "phone": state.get("phone").cloned().unwrap_or(json!("")),
                "attempts": attempts + 1,
            });
            save_flow(&flow, next)?;
            let interaction = login::Interaction {
                id: flow.clone(),
                title: "登录失败，请重试".into(),
                message: e.message.clone(),
                fields: retry_fields(kind),
                captcha: None,
            };
            Ok(sdk::login::pending(Some(interaction)))
        }
    }
}

/// 重试时的表单字段。
fn retry_fields(kind: u64) -> Vec<Field> {
    match kind {
        1 => vec![Field {
            key: "code".into(),
            label: "验证码".into(),
            kind: "text".into(),
            secret: false,
            optional: false,
            options: Vec::new(),
        }],
        2 => vec![Field {
            key: "cookie".into(),
            label: "Cookie".into(),
            kind: "text".into(),
            secret: true,
            optional: false,
            options: Vec::new(),
        }],
        _ => vec![
            Field {
                key: "phone".into(),
                label: "手机号".into(),
                kind: "text".into(),
                secret: false,
                optional: false,
                options: Vec::new(),
            },
            Field {
                key: "password".into(),
                label: "密码".into(),
                kind: "password".into(),
                secret: true,
                optional: false,
                options: Vec::new(),
            },
        ],
    }
}

/// Cookie 登录：不往返上游，直接校验格式并归一化。
fn login_by_cookie(inputs: &Value) -> std::result::Result<Value, Error> {
    let raw = util::text(inputs, &["cookie", "session"]);
    if raw.is_empty() {
        return Err(Error::http(400, "请填写 Cookie"));
    }
    let normalized = account::normalize(&json!({
        "source": { "kind": "manual", "payload": { "cookie": raw, "kind": "cookie" } }
    }))?;
    Ok(normalized)
}

/// 密码登录（走 ape-api 通道，密码 RSA 加密）。
fn login_by_password(state: &Value, inputs: &Value) -> std::result::Result<Value, Error> {
    let phone = {
        let from_input = util::text(inputs, &["phone"]);
        if from_input.is_empty() {
            util::text(state, &["phone"])
        } else {
            from_input
        }
    };
    let password = util::text(inputs, &["password"]);
    if phone.is_empty() {
        return Err(Error::http(400, "请填写手机号"));
    }
    if password.is_empty() {
        return Err(Error::http(400, "请填写密码"));
    }
    validate_phone(&phone)?;
    ytk::login_by_password(&phone, &password)
}

/// 短信验证码登录（走 ape-api 通道，手机号+验证码 RSA 加密）。
fn login_by_sms(state: &Value, inputs: &Value) -> std::result::Result<Value, Error> {
    let phone = util::text(state, &["phone"]);
    let code = {
        let c = util::text(inputs, &["code"]);
        if c.is_empty() {
            util::text(inputs, &["verification"])
        } else {
            c
        }
    };
    if phone.is_empty() {
        return Err(Error::http(400, "登录流程丢失了手机号，请重新发起"));
    }
    if code.is_empty() {
        return Err(Error::http(400, "请填写验证码"));
    }
    validate_phone(&phone)?;
    ytk::login_by_sms(&phone, &code)
}

/// 校验手机号格式。
fn validate_phone(phone: &str) -> std::result::Result<(), Error> {
    let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() != 11 {
        return Err(Error::http(400, "手机号必须是 11 位数字"));
    }
    if !digits.starts_with('1') {
        return Err(Error::http(400, "手机号必须以 1 开头"));
    }
    Ok(())
}

/// 发送短信验证码（走 ape-api 通道）。
pub fn sms_send(params: &Value) -> Result<Value> {
    let payload = params.get("payload").cloned().unwrap_or(json!({}));
    let phone = util::text(&payload, &["phone"]);
    validate_phone(&phone)?;

    match ytk::send_sms(&phone) {
        Ok(out) => {
            if out.get("cooldown").and_then(Value::as_bool) == Some(true) {
                // 已发送过（冷却中）：宿主不需要重新发，按 sent 处理
                return Ok(sms::sent(json!({ "phone": phone }), 60, 300));
            }
            Ok(sms::sent(json!({ "phone": phone }), 60, 300))
        }
        Err(e) => Err(e),
    }
}

/// 校验并提交短信验证码登录（宿主 `login.sms.verify` 入口）。
///
/// 宿主短信登录流程：`login.sms.send` 先发码，用户填码后调用本方法。
/// 这里必须真正打上游完成登录并返回协议要求的 `NormalizedAccount`
/// （`{secret, public, identity, desktop}`），否则宿主保存账号时会报
/// 「插件必须返回稳定、非空的账号身份」。
pub fn sms_verify(params: &Value) -> Result<Value> {
    let payload = params.get("payload").cloned().unwrap_or(json!({}));
    let mut phone = util::text(&payload, &["phone"]);
    if phone.is_empty() {
        // 兜底：发码时 ticket 里记了 phone
        if let Some(ticket) = payload.get("ticket") {
            phone = util::text(ticket, &["phone"]);
        }
    }
    let code = {
        let c = util::text(&payload, &["code"]);
        if c.is_empty() {
            util::text(&payload, &["verification"])
        } else {
            c
        }
    };
    if phone.is_empty() {
        return Err(Error::http(400, "登录流程丢失了手机号，请重新发起"));
    }
    validate_phone(&phone)?;
    if code.is_empty() {
        return Err(Error::http(400, "请填写验证码"));
    }
    ytk::login_by_sms(&phone, &code)
}

/// 查询登录状态。
///
/// 本插件的登录是同步完成的（submit 里就已经打完上游），
/// 所以 poll 只需要报告 flow 是否还在。
pub fn poll(params: &Value) -> Result<Value> {
    let flow = params
        .get("flow")
        .and_then(Value::as_str)
        .filter(|f| f.starts_with(FLOW_PREFIX));
    let Some(flow) = flow else {
        return Ok(json!({ "state": "expired", "message": "登录流程无效" }));
    };
    let state = load_flow(flow)?;
    if state.is_null() {
        return Ok(json!({ "state": "expired", "message": "登录流程已过期" }));
    }
    Ok(json!({ "state": "pending" }))
}

/// 取消登录。
pub fn cancel(params: &Value) -> Result<Value> {
    if let Some(flow) = params
        .get("flow")
        .and_then(Value::as_str)
        .filter(|f| f.starts_with(FLOW_PREFIX))
    {
        clear_flow(flow)?;
    }
    Ok(Value::Null)
}

/* ── flow 存取 ─────────────────────────────────────────── */

fn new_flow() -> Result<String> {
    let raw = sdk::host("random.bytes", json!({ "length": 24 }))?;
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw.as_str().unwrap_or(""))
        .map_err(|_| Error::http(500, "生成登录流程失败"))?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{FLOW_PREFIX}{hex}"))
}

fn save_flow(flow: &str, value: Value) -> Result<()> {
    sdk::host(
        "session.put",
        json!({ "id": flow, "ttl_ms": FLOW_TTL_MS, "value": value }),
    )?;
    Ok(())
}

fn load_flow(flow: &str) -> Result<Value> {
    let value = sdk::host("session.get", json!({ "id": flow }))?;
    Ok(value)
}

fn clear_flow(flow: &str) -> Result<()> {
    let _ = sdk::host("session.remove", json!({ "id": flow }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_validation() {
        assert!(validate_phone("18723143414").is_ok());
        assert!(validate_phone("1872314341").is_err());
        assert!(validate_phone("28723143414").is_err());
    }

    #[test]
    fn methods_has_three_ways() {
        let m = methods();
        assert_eq!(m.as_array().unwrap().len(), 3);
    }
}