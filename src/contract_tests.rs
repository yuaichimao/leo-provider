//! 宿主契约测试。
//!
//! ══════════════════════════════════════════════════════════════
//! 这个文件存在的理由
//! ══════════════════════════════════════════════════════════════
//!
//! 插件和宿主之间有**至少五套**互不相同的 JSON 枚举/结构约定：
//!
//!   1. `ProviderInfo.login_methods` → protocol `LoginMethod`
//!      kind: token / browser / sms / desktop / guest
//!
//!   2. `auth.methods` → 宿主 `LoginMethodMetadata`
//!      type: oauth / api / sms / desktop
//!
//!   3. `auth.methods` 的 prompts → 宿主 `LoginPromptMetadata`
//!      type: text / select
//!
//!   4. `settings_schema` → 宿主 `provider_settings::Schema`
//!      deny_unknown_fields；type: string / number / boolean /
//!      select / upstream_version
//!
//!   5. `wasm.json` 的 requires → 宿主 capability 白名单 + 依赖表
//!
//! 这五套里有三套用的是**同一个词**（sms），两套用的是**同名不同值**
//! （login_methods 里是 token，auth.methods 里是 api）。靠肉眼记是记不住
//! 的 —— 前两版就是在这里翻车的，一次是 `kind: api` 不在第一套里，
//! 一次是 `type: token` 不在第二套里。
//!
//! 所以改成机器检查：这里把宿主的反序列化逻辑原样复刻一遍，
//! 直接拿插件自己的输出喂进去。任何一套枚举写错都会在这里失败，
//! 而不是等装到用户机器上报「无法解析」。

use serde::Deserialize;
use serde_json::{json, Value};

// ─────────────────────────────────────────────────────────────
// 一、握手：ProviderInfo
// ─────────────────────────────────────────────────────────────

/// 复刻宿主 `Vec<ProviderInfo>` 的反序列化（host.rs:94）。
///
/// 这里用 protocol crate 里真实的 `LoginMethod` 与 `ModelRecord`，
/// 不用自己写的替身 —— 替身和真类型不一致时测试就失去意义了。
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ProviderInfo {
    id: String,
    label: String,
    #[serde(default)]
    order: i32,
    #[serde(default)]
    capabilities: Capabilities,
    #[serde(default)]
    login_methods: Vec<agent2api_provider_protocol::account::LoginMethod>,
    #[serde(default)]
    default_models: Vec<agent2api_provider_protocol::model::ModelRecord>,
    #[serde(default)]
    needs_proxy: bool,
    #[serde(default)]
    refusal_finishes: Vec<String>,
    #[serde(default)]
    refusal_markers: Vec<String>,
    #[serde(default)]
    admin_panels: Vec<String>,
    #[serde(default)]
    account_features: Option<agent2api_provider_protocol::provider::AccountFeatures>,
    #[serde(default)]
    checkin: Option<Value>,
    /// WASM 侧扩展：设置声明。不在 protocol crate 里，由宿主单独解析。
    #[serde(default)]
    settings_schema: Option<Value>,
    #[serde(default)]
    settings_group: Option<Value>,
}

/// 复刻宿主 `Capabilities`。字段全 default，多传不报错。
#[derive(Debug, Default, Deserialize)]
#[allow(dead_code)]
struct Capabilities {
    #[serde(default)]
    chat: bool,
    #[serde(default)]
    stateful: bool,
    #[serde(default)]
    refresh: bool,
    #[serde(default)]
    model_refresh: bool,
    #[serde(default)]
    usage: bool,
    #[serde(default)]
    checkin: bool,
    #[serde(default)]
    claims: bool,
    #[serde(default)]
    web_login: bool,
    #[serde(default)]
    sse_model_rewrite: bool,
    #[serde(default)]
    sse_strip_newline_chunks: bool,
    #[serde(default)]
    anonymous_default_session: bool,
    #[serde(default)]
    system_proxy_when_unset: bool,
    #[serde(default)]
    refresh_uses_account: bool,
    #[serde(default)]
    supports_default_model: bool,
}

// ─────────────────────────────────────────────────────────────
// 二、登录方式元数据：auth.methods
// ─────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct LoginMethodsMetadata {
    methods: Vec<LoginMethodMetadata>,
    #[serde(default)]
    instructions: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct LoginMethodMetadata {
    method_index: u64,
    #[serde(rename = "type")]
    kind: LoginMethodType,
    label: String,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    unavailable_reason: Option<String>,
    #[serde(default)]
    prompts: Vec<LoginPromptMetadata>,
    #[serde(default)]
    dynamic_prompts: bool,
    #[serde(default)]
    local_only: bool,
    #[serde(default)]
    manual_callback: bool,
    #[serde(default)]
    callback_input: LoginCallbackInput,
    #[serde(default)]
    validates_callback: bool,
    #[serde(default)]
    embedded_only: bool,
    #[serde(default)]
    desktop_only: bool,
    #[serde(default)]
    browser_mode: Option<String>,
    #[serde(default)]
    sms: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LoginCallbackInput {
    #[default]
    Url,
    Code,
}

/// 注意：这是 `LoginMethodType`，不是 `LoginMethod`。
/// 合法值 oauth / api / sms / desktop —— 没有 token。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LoginMethodType {
    Oauth,
    Api,
    Sms,
    Desktop,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct LoginPromptMetadata {
    key: String,
    #[serde(rename = "type")]
    kind: LoginPromptType,
    label: String,
    #[serde(default)]
    placeholder: String,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    secret: bool,
    #[serde(default, rename = "default")]
    default_value: Option<String>,
    #[serde(default)]
    when: Option<Value>,
    #[serde(default)]
    options: Vec<Value>,
}

/// 只有 text / select。密码框靠 `secret: true` 表达，不用 password。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LoginPromptType {
    Text,
    Select,
}

// ─────────────────────────────────────────────────────────────
// 三、设置：settings_schema（deny_unknown_fields 全字段复刻）
// ─────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Schema {
    version: u32,
    title: Value,
    #[serde(default)]
    description: Value,
    #[serde(default)]
    storage_provider: Option<String>,
    #[serde(default)]
    runtime_overrides: bool,
    fields: Vec<SettingField>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct SettingField {
    key: String,
    label: Value,
    #[serde(default)]
    description: Value,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    default: Value,
    #[serde(default)]
    trim: bool,
    #[serde(default)]
    empty_is_default: bool,
    #[serde(default)]
    min_length: Option<usize>,
    #[serde(default)]
    max_length: Option<usize>,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    minimum: Option<f64>,
    #[serde(default)]
    maximum: Option<f64>,
    #[serde(default)]
    options: Vec<SettingChoice>,
    #[serde(default)]
    source_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct SettingChoice {
    value: Value,
    label: Value,
}

// ─────────────────────────────────────────────────────────────
// 四、复刻宿主的校验规则
// ─────────────────────────────────────────────────────────────

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !matches!(value, "__proto__" | "prototype" | "constructor")
}

fn text(value: &Value, optional: bool) -> bool {
    let valid = |s: &str| s.len() <= 8192 && !s.contains('\0') && (optional || !s.trim().is_empty());
    match value {
        Value::Null => optional,
        Value::String(s) => valid(s),
        Value::Object(m) => {
            !m.is_empty()
                && m.len() <= 16
                && m.iter()
                    .all(|(k, v)| identifier(k) && v.as_str().is_some_and(valid))
        }
        _ => false,
    }
}

/// 复刻 `setting_key`：key 不能含凭据类词。
fn setting_key(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase().replace(['_', '-', '.'], "");
    identifier(key)
        && !key.starts_with("host.")
        && normalized != "key"
        && ![
            "token",
            "secret",
            "password",
            "cookie",
            "authorization",
            "apikey",
            "credential",
        ]
        .iter()
        .any(|w| normalized.contains(w))
}

/// 复刻宿主 `Field::normalize`。
///
/// ── 为什么这个必须复刻 ──
///
/// `Schema::validate` 最后一步是：
///
///     } else if field.normalize(&field.default)? != field.default {
///         return Err("插件设置默认值不是规范值".into());
///     }
///
/// 也就是说：**默认值必须经过自己的 normalize 后保持原样**。
///
/// 我第一版契约测试没复刻这条，结果 v0.1.2 装上去就报
/// 「插件设置默认值不是规范值」—— 测试说通过，宿主说不行。
///
/// 踩到的具体组合是 `default: ""` + `empty_is_default: true`：
///   normalize("") → 空串且 empty_is_default → 返回 Null
///   而 default 是 ""
///   Null != "" → 报错
/// 正确的写法是二者只能取一个：要么 default 是 null，要么别开 empty_is_default。
fn normalize(field: &SettingField, value: &Value) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    if value.to_string().len() > 16 * 1024 {
        return Err("设置值超过大小限制".into());
    }
    match field.kind.as_str() {
        "string" => {
            let raw = value.as_str().ok_or("设置值必须是文本")?;
            let text = if field.trim { raw.trim() } else { raw };
            if text.is_empty() && field.empty_is_default {
                return Ok(Value::Null);
            }
            let length = text.chars().count();
            if text.contains(' ')
                || length < field.min_length.unwrap_or(0)
                || length > field.max_length.unwrap_or(8192)
            {
                return Err("文本长度不符合插件声明的范围".into());
            }
            // pattern 需要 regex crate，这里不做完整复刻；
            // 当前插件没用到 pattern，真用到时这里要补上。
            Ok(Value::String(text.into()))
        }
        "number" => {
            let n = value
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or("设置值必须是数字")?;
            if field.minimum.is_some_and(|m| n < m) || field.maximum.is_some_and(|m| n > m) {
                return Err("数字不在插件声明的范围内".into());
            }
            Ok(value.clone())
        }
        "boolean" if value.is_boolean() => Ok(value.clone()),
        "select" if field.options.iter().any(|o| o.value == *value) => Ok(value.clone()),
        "upstream_version" => value
            .as_i64()
            .map(Value::from)
            .ok_or_else(|| "定时拉取间隔必须是整数小时".to_string()),
        _ => Err("设置值不符合插件声明的类型或选项".into()),
    }
}

/// 复刻 `Schema::validate` 的逐条判定。
fn validate_schema(schema: &Schema) -> Result<(), String> {
    if schema.version != 1 {
        return Err(format!("version 必须是 1，实际 {}", schema.version));
    }
    if !text(&schema.title, false) {
        return Err("title 无效".into());
    }
    if !text(&schema.description, true) {
        return Err("description 无效".into());
    }
    if schema.fields.is_empty() || schema.fields.len() > 64 {
        return Err(format!("fields 数量必须在 1..=64，实际 {}", schema.fields.len()));
    }
    let mut keys = std::collections::HashSet::new();
    for f in &schema.fields {
        if !setting_key(&f.key) {
            return Err(format!("设置 key 非法（含凭据词或字符不合法）: {}", f.key));
        }
        if !keys.insert(&f.key) {
            return Err(format!("设置 key 重复: {}", f.key));
        }
        if !text(&f.label, false) {
            return Err(format!("label 无效: {}", f.key));
        }
        if !text(&f.description, true) {
            return Err(format!("description 无效: {}", f.key));
        }
        if !matches!(
            f.kind.as_str(),
            "string" | "number" | "boolean" | "select" | "upstream_version"
        ) {
            return Err(format!("type 非法: {} = {}", f.key, f.kind));
        }
        // 类型专属字段不能乱用
        if f.kind != "string"
            && (f.trim || f.empty_is_default || f.min_length.is_some()
                || f.max_length.is_some() || f.pattern.is_some())
        {
            return Err(format!("非 string 字段用了 string 专属限制: {}", f.key));
        }
        if f.kind != "number" && (f.minimum.is_some() || f.maximum.is_some()) {
            return Err(format!("非 number 字段用了 minimum/maximum: {}", f.key));
        }
        if f.kind != "select" && !f.options.is_empty() {
            return Err(format!("非 select 字段有 options: {}", f.key));
        }
        if f.kind == "select" && f.options.is_empty() {
            return Err(format!("select 字段没有 options: {}", f.key));
        }
        if f.kind != "upstream_version" && f.source_id.is_some() {
            return Err(format!("非 upstream_version 字段有 source_id: {}", f.key));
        }
        // select 的默认值必须是某个选项
        if f.kind == "select"
            && !f.options.iter().any(|o| o.value == f.default)
            && !f.default.is_null()
        {
            return Err(format!("select 默认值不在选项里: {} = {}", f.key, f.default));
        }
        // 选项 value 必须是非空字符串
        for o in &f.options {
            match o.value.as_str() {
                Some(v) if !v.is_empty() && v.len() <= 1024 && !v.contains('\0') => {}
                _ => return Err(format!("选项 value 非法: {}", f.key)),
            }
            if !text(&o.label, false) {
                return Err(format!("选项 label 非法: {}", f.key));
            }
        }
        // 文本长度的自洽
        if f.min_length.unwrap_or(0) > f.max_length.unwrap_or(8192)
            || f.max_length.unwrap_or(8192) > 8192
        {
            return Err(format!("min/max_length 不自洽: {}", f.key));
        }
        // ★ 默认值必须经过自己的 normalize 后保持原样（宿主 schema.rs:185）
        match normalize(f, &f.default) {
            Ok(normalized) if normalized == f.default => {}
            Ok(normalized) => {
                return Err(format!(
                    "默认值不是规范值: {} 的 default={} 归一化后变成 {}",
                    f.key, f.default, normalized
                ))
            }
            Err(e) => {
                return Err(format!("默认值归一化失败: {} 的 default={} → {}", f.key, f.default, e))
            }
        }
    }
    Ok(())
}

// ─────────────────────────────────────────────────────────────
// 五、测试
// ─────────────────────────────────────────────────────────────

/// 拿插件真实的 init 输出（metadata）做握手反序列化。
///
/// `metadata()` 是私有 fn，这里通过 `crate::metadata_payload_for_test()`
/// 取（在 lib.rs 里暴露的测试钩子），避免把内部结构复制一份。
fn plugin_metadata() -> Value {
    crate::metadata_payload_for_test()
}

#[test]
fn handshake_deserializes_as_provider_info() {
    let meta = plugin_metadata();
    let list: Vec<ProviderInfo> = serde_json::from_value(json!([meta.clone()]))
        .unwrap_or_else(|e| panic!("ProviderInfo 反序列化失败（宿主会报「无效提供商信息」）: {e}"));
    assert_eq!(list.len(), 1, "宿主要求恰好一个提供商");
    assert_eq!(list[0].id, "leo", "id 必须与 pack.json 的 providers[].id 一致");
    assert!(list[0].capabilities.chat, "必须声明 chat 能力");
    assert!(
        !list[0].login_methods.is_empty(),
        "至少要有一个登录方式，否则「添加账号」页是空的"
    );
    assert!(
        !list[0].default_models.is_empty(),
        "默认模型清单为空会让模型下拉框是空的"
    );
}

#[test]
fn login_methods_kinds_are_valid() {
    // LoginMethod 枚举：token / browser / sms / desktop / guest
    // 只要有一个非法值，上面 handshake_deserializes_as_provider_info 就会失败，
    // 这里额外确认「三种登录方式都在」且短信用的是 sms。
    let meta = plugin_metadata();
    let methods = meta["login_methods"].as_array().expect("login_methods 应为数组");
    assert_eq!(methods.len(), 3, "应有密码 / 短信 / Cookie 三种");
    let kinds: Vec<&str> = methods
        .iter()
        .map(|m| m["kind"].as_str().unwrap_or("?"))
        .collect();
    assert!(kinds.contains(&"sms"), "短信登录必须是 kind=sms，实际 {kinds:?}");
    for k in &kinds {
        assert!(
            ["token", "browser", "sms", "desktop", "guest"].contains(k),
            "kind={k} 不在 LoginMethod 枚举里"
        );
    }
}

#[test]
fn auth_methods_deserializes() {
    let methods = crate::login::methods();
    let value = if methods.is_array() {
        json!({ "methods": methods })
    } else {
        methods
    };
    let meta: LoginMethodsMetadata = serde_json::from_value(value)
        .unwrap_or_else(|e| panic!("auth.methods 反序列化失败（宿主会报「登录方式元数据无法解析」）: {e}"));
    assert_eq!(meta.methods.len(), 3);

    let mut indices = std::collections::HashSet::new();
    for m in &meta.methods {
        assert!(
            indices.insert(m.method_index),
            "methodIndex 重复: {}（宿主报「索引无效或重复」）",
            m.method_index
        );
        assert!(m.method_index <= 9_007_199_254_740_991, "索引超出 JS 安全整数");
        assert!(!m.label.trim().is_empty(), "label 不能为空");

        // 短信方式的硬约束
        if matches!(m.kind, LoginMethodType::Sms) {
            assert!(!m.local_only, "短信不能声明 localOnly");
            assert!(!m.manual_callback, "短信不能声明 manualCallback");
            assert!(!m.embedded_only, "短信不能声明 embeddedOnly");
            assert!(!m.desktop_only, "短信不能声明 desktopOnly");
            assert!(!m.dynamic_prompts, "短信不能声明 dynamicPrompts");
            assert!(m.prompts.is_empty(), "短信不能带 prompts");
            assert!(
                m.browser_mode.is_none() || m.browser_mode.as_deref() == Some("none"),
                "短信 browserMode 必须是 none"
            );
            let sms = m.sms.as_ref().expect("短信方式必须带 sms 声明");
            // SmsConfig::validate 的数值范围
            let pmin = sms["phoneMinLength"].as_u64().unwrap_or(0);
            let pmax = sms["phoneMaxLength"].as_u64().unwrap_or(0);
            let cmin = sms["codeMinLength"].as_u64().unwrap_or(0);
            let cmax = sms["codeMaxLength"].as_u64().unwrap_or(0);
            assert!((1..=32).contains(&pmin), "phoneMinLength 越界: {pmin}");
            assert!(pmin <= pmax && pmax <= 32, "phoneMaxLength 越界: {pmax}");
            assert!((1..=16).contains(&cmin), "codeMinLength 越界: {cmin}");
            assert!(cmin <= cmax && cmax <= 16, "codeMaxLength 越界: {cmax}");
            let resend = sms["resendAfterSeconds"].as_u64().unwrap_or(0);
            let expires = sms["expiresAfterSeconds"].as_u64().unwrap_or(0);
            assert!((1..=3600).contains(&resend), "resendAfterSeconds 越界: {resend}");
            assert!((30..=900).contains(&expires), "expiresAfterSeconds 越界: {expires}");
            assert!(
                !sms["phoneLabel"].as_str().unwrap_or("").trim().is_empty(),
                "phoneLabel 不能为空"
            );
            // 区号只能是纯数字，不带 +
            if let Some(codes) = sms["countryCodes"].as_array() {
                for c in codes {
                    let v = c["value"].as_str().unwrap_or("");
                    assert!(
                        !v.is_empty() && v.len() <= 6 && v.bytes().all(|b| b.is_ascii_digit()),
                        "区号必须是纯数字（不带 +），实际 {v:?}"
                    );
                }
            }
        } else {
            assert!(m.sms.is_none(), "非短信方式不能带 sms 声明");
        }

        // prompt 的 key 规则
        let mut keys = std::collections::HashSet::new();
        for p in &m.prompts {
            assert!(!p.key.is_empty() && p.key.len() <= 64, "prompt key 长度非法");
            assert!(
                p.key.bytes().enumerate().all(|(i, b)| {
                    b.is_ascii_alphabetic()
                        || (i > 0 && (b.is_ascii_digit() || b == b'_' || b == b'-'))
                }),
                "prompt key 必须以字母开头且只含字母数字_-: {}",
                p.key
            );
            assert!(
                !matches!(p.key.as_str(), "__proto__" | "prototype" | "constructor" | "signal"),
                "prompt key 是保留字: {}",
                p.key
            );
            assert!(keys.insert(p.key.clone()), "prompt key 重复: {}", p.key);
            assert!(!p.label.trim().is_empty(), "prompt label 不能为空");
        }
    }

    // 三种方式都要在
    let kinds: Vec<&str> = meta
        .methods
        .iter()
        .map(|m| match m.kind {
            LoginMethodType::Oauth => "oauth",
            LoginMethodType::Api => "api",
            LoginMethodType::Sms => "sms",
            LoginMethodType::Desktop => "desktop",
        })
        .collect();
    assert!(kinds.contains(&"api"), "缺账号密码 / Cookie 的 api 方式");
    assert!(kinds.contains(&"sms"), "缺短信方式");
}

#[test]
fn settings_schema_is_valid() {
    let raw = plugin_metadata();
    let value = raw
        .get("settings_schema")
        .expect("必须用 settings_schema 这个键名，否则宿主当没申报");
    assert!(!value.is_null(), "settings_schema 不能是 null");

    let schema: Schema = serde_json::from_value(value.clone())
        .unwrap_or_else(|e| panic!("settings_schema 反序列化失败（deny_unknown_fields）: {e}"));
    validate_schema(&schema).unwrap_or_else(|e| panic!("settings_schema 校验失败: {e}"));

    // 内置提示词必须出现在设置里 —— 这是本插件的核心卖点
    let keys: Vec<&str> = schema.fields.iter().map(|f| f.key.as_str()).collect();
    assert!(
        keys.contains(&"promptLevel"),
        "设置里缺少内置提示词档位，实际字段: {keys:?}"
    );
    assert!(
        keys.contains(&"promptCustom"),
        "设置里缺少自定义提示词，实际字段: {keys:?}"
    );
}

/// 逐字段穷举默认值归一化。
///
/// `settings_schema_is_valid` 已经覆盖了这条，但它在第一个坏字段就 return，
/// 报不出「一共有几个字段有问题」。这个测试把所有坏字段一次列全，
/// 改起来不用反复试。
#[test]
fn every_setting_default_survives_normalize() {
    let raw = plugin_metadata();
    let value = raw.get("settings_schema").expect("缺 settings_schema");
    let schema: Schema = serde_json::from_value(value.clone())
        .unwrap_or_else(|e| panic!("settings_schema 反序列化失败: {e}"));

    let mut broken = Vec::new();
    for f in &schema.fields {
        match normalize(f, &f.default) {
            Ok(n) if n == f.default => {}
            Ok(n) => broken.push(format!(
                "{} (type={}) default={} → 归一化成 {}（不等）",
                f.key, f.kind, f.default, n
            )),
            Err(e) => broken.push(format!(
                "{} (type={}) default={} → normalize 报错: {}",
                f.key, f.kind, f.default, e
            )),
        }
    }
    assert!(
        broken.is_empty(),
        "以下设置项的默认值会被宿主判为「不是规范值」：
  {}",
        broken.join("
  ")
    );
}

#[test]
fn settings_field_types_are_host_supported() {
    // 显式钉住五个合法 type，防止以后又写成 text / switch / textarea
    let raw = plugin_metadata();
    let value = raw.get("settings_schema").unwrap();
    let fields = value["fields"].as_array().unwrap();
    for f in fields {
        let t = f["type"].as_str().unwrap_or("");
        assert!(
            ["string", "number", "boolean", "select", "upstream_version"].contains(&t),
            "设置字段 {} 的 type={t} 不是宿主支持的值",
            f["key"]
        );
        // 绝不能出现 hint / optional —— deny_unknown_fields 会炸
        assert!(f.get("hint").is_none(), "字段 {} 用了 hint，应改用 description", f["key"]);
        assert!(f.get("optional").is_none(), "字段 {} 用了 optional", f["key"]);
        assert!(f.get("kind").is_none(), "字段 {} 用了 kind，应为 type", f["key"]);
    }
}