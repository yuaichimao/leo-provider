//! 设置项与上游请求头。
//!
//! ── 设置项设计原则 ──
//!
//! 每一项都必须是「用户真的会改」的，不做装饰性开关。
//! 默认值按 leo-ai-proxy 网关里实测最稳的那组来。
//!
//! ── 为什么提示词档位和自定义提示词并存 ──
//!
//! 内置三档覆盖 80% 场景（off 原样 / minimal 直答 / full 通用助手）。
//! 剩下 20% 是用户自己有提示词要注入，给他一个 custom 字段直接覆盖。
//! 两者不叠加 —— 叠加会让注入内容过长，实测更容易被识破。

use crate::endpoints;
use agent2api_wasm_sdk::{json, Value};

/// 默认上游根。自建反代时改这里。
pub const KEY_BASE: &str = "baseUrl";
/// 上游版本号，服务端会校验。
pub const KEY_VERSION: &str = "upstreamVersion";
/// 提示词档位：off / minimal / full。
pub const KEY_PROMPT_LEVEL: &str = "promptLevel";
/// 用户自定义提示词，非空时覆盖档位。
pub const KEY_PROMPT_CUSTOM: &str = "promptCustom";
/// 思考档位：off / low / medium / high。
pub const KEY_THINK_LEVEL: &str = "thinkLevel";
/// chatSource 模板选择器（整数）。
pub const KEY_CHAT_SOURCE: &str = "chatSource";
/// 是否在输出侧剥掉「小猿」品牌字样。
pub const KEY_DESENSITIZE: &str = "desensitize";
/// 单次请求超时（毫秒）。
pub const KEY_TIMEOUT: &str = "timeoutMs";

/// 取一个字符串设置项，带默认值。
pub fn str_setting(settings: &Value, key: &str, fallback: &str) -> String {
    settings
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// 取一个布尔设置项。
pub fn bool_setting(settings: &Value, key: &str, fallback: bool) -> bool {
    match settings.get(key) {
        Some(Value::Bool(v)) => *v,
        Some(Value::String(s)) => matches!(s.trim().to_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => fallback,
    }
}

/// 取一个整数设置项。
pub fn int_setting(settings: &Value, key: &str, fallback: i64) -> i64 {
    match settings.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(fallback),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(fallback),
        _ => fallback,
    }
}

/// 上游根地址，去掉末尾斜杠。
pub fn base(settings: &Value) -> String {
    let raw = str_setting(settings, KEY_BASE, endpoints::DEFAULT_BASE);
    raw.trim_end_matches('/').to_string()
}

/// 构造上游请求头。
///
/// ── 这些头是实测能过的组合 ──
///
/// 少任何一个都可能被服务端拒。特别是：
///   - `x-leo-version`：服务端校验版本，过低直接 400
///   - `cookie`：身份
///   - `content-type: application/json`：不接受别的
///
/// User-Agent 用 Android 客户端的形态，不用浏览器 UA ——
/// 上游对浏览器 UA 会走 H5 分支，返回结构不一样。
pub fn headers(settings: &Value, cookie: &str) -> Value {
    let only_version = str_setting(settings, KEY_VERSION, endpoints::DEFAULT_VERSION);
    // 对话走网页版端点（ai-companion/chat），请求头必须是浏览器形态：
    // 浏览器 UA + Origin/Referer + Accept 带 application/json 兜底。
    // 只写 text/event-stream 会被网关 406，Android UA 会走 H5 分支结构不同。
    json!({
        "content-type": "application/json",
        "accept": "text/event-stream, application/json",
        "accept-language": "zh-CN,zh;q=0.9",
        "origin": endpoints::DEFAULT_BASE,
        "referer": endpoints::WEB_REFERER,
        "cookie": cookie,
        "user-agent": endpoints::WEB_UA,
        // 保留版本头，无害；网页端点版本号在 query 里
        "x-leo-version": only_version,
    })
}

/// 给面板用的设置项声明（`ProviderInfo.settings_schema`）。
///
/// ══════════════════════════════════════════════════════════════
/// 宿主对这份 schema 的硬约束（provider_settings/schema.rs）
/// ══════════════════════════════════════════════════════════════
///
/// 1. 字段名是 `settings_schema`，不是 `settings`。
///    写错名字宿主直接当没申报，设置页不显示。
///
/// 2. 宿主结构体是 `#[serde(deny_unknown_fields)]`。
///    多一个字段就整份 schema 解析失败，报「插件设置声明格式无效」。
///    所以这里只能出现：
///      Schema: version / title / description / storage_provider /
///              runtime_overrides / fields
///      Field : key / label / description / type / default / trim /
///              empty_is_default / min_length / max_length / pattern /
///              minimum / maximum / options / source_id
///    没有 `hint`、没有 `optional` —— 说明文字走 `description`。
///
/// 3. `type` 只有五个合法值：
///      string / number / boolean / select / upstream_version
///    写 text / textarea / switch 都会报「插件设置字段、选项或限制无效」。
///
/// 4. 类型专属字段不能乱用：
///      trim / empty_is_default / min_length / max_length / pattern
///        只能给 string
///      minimum / maximum 只能给 number
///      options 只能给 select（且不能为空）
///      source_id 只能给 upstream_version
///
/// 5. key 的命名规则（setting_key）：
///      - 只允许 ASCII 字母数字与 - _
///      - 不能以 host. 开头
///      - 不能含 token / secret / password / cookie / authorization /
///        apikey / credential 这些词（凭据走账号入口，不进设置）
///
/// 6. 声明了 settings.schema.v1 能力就必须真的给 schema，
///    否则报「Wasm 插件声明了设置能力，但没有提供设置说明」。
///
/// 7. 默认值必须经过自己的 normalize 后**保持原样**，否则报
///    「插件设置默认值不是规范值」。
///
///    最阴的一个组合：default: "" + empty_is_default: true。
///      normalize("") → 空串且 empty_is_default → 返回 Null
///      Null != ""  → 报错
///    两者只能取一个。本插件统一不开 empty_is_default，用空串当默认。
pub fn schema() -> Value {
    json!({
        "version": 1,
        "title": "小猿口算 Leo AI",
        "description": "内置提示词、思考档位与上游参数。改动保存后对新请求生效。",
        "fields": [
            {
                "key": KEY_PROMPT_LEVEL,
                "label": "内置提示词",
                "description": "off 原样发给上游；minimal 只要求直答；full 通用助手人格 + 写作规范。",
                "type": "select",
                "default": "full",
                "options": [
                    { "value": "off", "label": "关闭（原样发给上游）" },
                    { "value": "minimal", "label": "轻量（只要直答，不改内容尺度）" },
                    { "value": "full", "label": "完整（通用助手人格 + 写作规范）" }
                ]
            },
            {
                "key": KEY_PROMPT_CUSTOM,
                "label": "自定义提示词",
                "description": "非空时覆盖上面的档位，两者不叠加。留空则用档位。",
                "type": "string",
                // 注意：不能同时用 default:"" 与 empty_is_default:true。
                // 宿主 normalize("") 会返回 Null，而 default 是 ""，两者不等，
                // validate 就报「插件设置默认值不是规范值」。
                // 这里保留空串默认值，不开 empty_is_default。
                "default": "",
                "trim": true,
                "max_length": 8192
            },
            {
                "key": KEY_THINK_LEVEL,
                "label": "思考档位",
                "description": "客户端传 reasoning_effort 时以客户端为准。",
                "type": "select",
                "default": "medium",
                "options": [
                    { "value": "off", "label": "关闭" },
                    { "value": "low", "label": "低（约 77 字）" },
                    { "value": "medium", "label": "中（约 200 字）" },
                    { "value": "high", "label": "高（约 550 字）" }
                ]
            },
            {
                "key": KEY_CHAT_SOURCE,
                "label": "chatSource 模板",
                "description": "服务端模板选择器。0 为默认；2 会切到带工具判断的模板。",
                "type": "number",
                "default": 0,
                "minimum": 0,
                "maximum": 9
            },
            {
                "key": KEY_DESENSITIZE,
                "label": "剥离品牌字样",
                "description": "把输出里的「小猿」替换成「AI 助手」。",
                "type": "boolean",
                "default": true
            },
            {
                "key": KEY_TIMEOUT,
                "label": "超时（毫秒）",
                "description": "单次请求上限，长回答建议不低于 60000。",
                "type": "number",
                "default": 120000,
                "minimum": 5000,
                "maximum": 600000
            },
            {
                "key": KEY_BASE,
                "label": "上游地址",
                "description": "填自建反代的地址（如 https://leosxd.kdns.fr）；留空则直连官方。",
                "type": "string",
                // 同上：不加 empty_is_default，否则默认值归一化后变 null。
                "default": "",
                "trim": true,
                "max_length": 512
            },
            {
                "key": KEY_VERSION,
                "label": "上游版本号",
                "description": "服务端会校验，上游升级后需要同步改这里。",
                "type": "string",
                "default": endpoints::DEFAULT_VERSION,
                "trim": true,
                "max_length": 32
            }
        ]
    })
}

/// 品牌脱敏。
///
/// ── 为什么要做这一步 ──
///
/// 上游服务端提示词把身份写死成「你是小猿口算 APP 中的 AI 智能伙伴」。
/// 入参侧改不了，但输出里反复出现「小猿」会让用户误以为是官方服务。
/// 这里在出站前替换掉。
///
/// 只替换明确的品牌指称，不动普通词汇 —— 过度替换会把正常句子改坏。
pub fn desensitize(text: &str) -> String {
    let mut out = text.to_string();
    // 长词优先，避免「小猿口算」被先换成「AI 助手口算」
    // 整句式的自我描述先整体替换，否则会留下「AI 助手 智能伙伴」这种半截
    for (from, to) in [
        ("小猿口算 APP 中的 AI 智能伙伴", "AI 助手"),
        ("小猿口算APP中的AI智能伙伴", "AI 助手"),
        ("小猿 AI 智能伙伴", "AI 助手"),
        ("小猿AI智能伙伴", "AI 助手"),
        ("小猿口算 APP", "AI 助手"),
        ("小猿口算APP", "AI 助手"),
        ("小猿口算", "AI 助手"),
        ("小猿 AI", "AI 助手"),
        ("小猿AI", "AI 助手"),
        ("猿辅导", "开发团队"),
        ("小猿", "AI 助手"),
    ] {
        out = out.replace(from, to);
    }
    // 替换后可能出现的重复与残句
    for (from, to) in [
        ("AI 助手 AI 助手", "AI 助手"),
        ("AI 助手 智能伙伴", "AI 助手"),
        ("AI 助手智能伙伴", "AI 助手"),
        ("AI 助手的助手", "AI 助手"),
    ] {
        while out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_trims_slash() {
        let s = json!({ "baseUrl": "https://x.com/" });
        assert_eq!(base(&s), "https://x.com");
    }

    #[test]
    fn desensitize_brand() {
        assert_eq!(desensitize("我是小猿口算的AI"), "我是AI 助手的AI");
        assert_eq!(desensitize("小猿 AI 智能伙伴"), "AI 助手");
    }

    #[test]
    fn bool_setting_variants() {
        assert!(bool_setting(&json!({"k": true}), "k", false));
        assert!(bool_setting(&json!({"k": "yes"}), "k", false));
        assert!(!bool_setting(&json!({"k": false}), "k", true));
    }
}