//! 小猿口算（Leo AI）提供商插件。
//!
//! ══════════════════════════════════════════════════════════════
//! 能力声明与理由
//! ══════════════════════════════════════════════════════════════
//!
//! | 能力          | 值     | 理由                                      |
//! |---------------|--------|-------------------------------------------|
//! | chat          | true   | 核心功能                                  |
//! | stateful      | false  | 上游无会话状态，全部靠 userInput 展平     |
//! | refresh       | false  | 上游没有续期接口，cookie 过期只能重登     |
//! | model_refresh | false  | 没有 /models 端点，模型是固定表           |
//! | usage         | false  | 没有额度查询接口                          |
//! | checkin       | false  | 没有签到接口                              |
//! | web_login     | true   | 支持密码 / 短信 / Cookie 三种             |
//!
//! ══════════════════════════════════════════════════════════════
//! 三种登录方式
//! ══════════════════════════════════════════════════════════════
//!
//!   methodIndex 0  账号密码     phone + password
//!   methodIndex 1  短信验证码   phone → 发码 → code
//!   methodIndex 2  Cookie       直接粘贴整行或单个 session 值
//!
//! 验证码策略：把挑战渲染到宿主表单，用户自己填。
//! 不做自动解题、不接第三方打码。
//!
//! ══════════════════════════════════════════════════════════════
//! 内置提示词
//! ══════════════════════════════════════════════════════════════
//!
//! 三档：off（原样）/ minimal（直答）/ full（通用助手人格）。
//! 另有一个 custom 字段可覆盖。详见 prompt.rs 里的三条铁律。

mod account;
mod builtin_chains;
mod chat;
mod endpoints;
mod login;
mod models;
mod payload;
mod prompt;
mod rsa;
mod settings;
mod rsa_key;
mod sse;
mod util;
mod ytk;

use agent2api_wasm_sdk::{self as sdk, json, Error, Result, Value};

/// provider id，必须与 pack.json 里声明的一致。
pub const PROVIDER_ID: &str = "leo";

sdk::export_provider!(handle);

/// 元数据。宿主在 init 时读这份声明。
/// 测试钩子：把 `metadata()` 暴露给 tests/contract.rs。
///
/// 只在 `cargo test` 时编译（`#[cfg(test)]`），wasm 产物里不会有它。
/// 这样做是为了让契约测试拿到**真实**的握手载荷，而不是在测试里
/// 再复制一份 JSON —— 复制的那份永远不会和实际发出去的一致。
#[cfg(test)]
pub(crate) fn metadata_payload_for_test() -> Value {
    metadata()
}

/// 宿主契约测试。见文件头的说明。
#[cfg(test)]
mod contract_tests;

fn metadata() -> Value {
    use sdk::error_rules::{attach, class};

    let meta = json!({
        "id": PROVIDER_ID,
        "label": "小猿口算 Leo AI",
        "order": 80,
        "capabilities": {
            "chat": true,
            // 上游无会话状态：多轮靠客户端传完整 messages，我们自己展平
            "stateful": false,
            // 没有续期接口
            "refresh": false,
            "model_refresh": false,
            "usage": false,
            "checkin": false,
            "claims": false,
            // 支持三种登录
            "web_login": true,
            "sse_model_rewrite": false,
            "refresh_uses_account": false,
            "supports_default_model": true,
            "anonymous_default_session": false,
            "env_credentials": false
        },
        /*
         * login_methods 是 LoginMethod 枚举，#[serde(tag = "kind", rename_all = "snake_case")]。
         *
         * 合法变体只有五个（protocol v3.4.0 crates/provider-protocol/src/account.rs）：
         *   token    { label, placeholder, extra_fields? }
         *   browser  { button, hint? }
         *   sms      { hint? }
         *   desktop  { button, hint? }
         *   guest
         *
         * ── 之前为什么握手失败 ──
         *
         * 原来写的是 { "kind": "api", "label": "..." }。
         * 枚举里没有 api 这个变体，宿主 serde_json::from_value::<Vec<ProviderInfo>>
         * 直接报错，界面就显示「Wasm 握手返回无效提供商信息」。
         *
         * 现在改成合法变体：
         *   账号密码 / Cookie 用 token（都是粘贴型输入，宿主渲染成输入框）
         *   短信验证码用 sms
         */
        "login_methods": [
            {
                "kind": "token",
                "label": "账号密码登录",
                "placeholder": "手机号 + 密码"
            },
            { "kind": "sms", "hint": "手机号验证码登录" },
            {
                "kind": "token",
                "label": "Cookie 登录",
                "placeholder": "粘贴 session=... 整行或单个值"
            }
        ],
        "account_features": {
            "usage": false,
            "identifier": ["userId"],
            "expiry": [],
            "long_lived": false
        },
        "default_models": models::defaults(),
        /*
         * 字段名必须是 settings_schema。
         *
         * 宿主 provider_settings/schema.rs 的 parse() 读的是 provider["settings_schema"]，
         * 不是 provider["settings"]。写成 settings 会被当成「没申报设置」，
         * 设置页里整个提供商卡片都不会出现。
         */
        "settings_schema": settings::schema(),
        // 图标目录（相对包根）。宿主按 logo.png → icon.png → 任意图 的顺序挑，
        // 上限 2 MiB，支持 png/webp/jpg/jpeg/svg。
        "icons": "icons",
    });

    // 错误分类规则：决定网关该换账号还是该放弃
    attach(
        meta,
        vec![
            // 账号失效 / 签名失败：换账号能解决
            class("token_expired", &[401, 403, 417], &["leo_session_expired", "leo_sign_failed"]),
            // 限流：等一会儿或者换账号
            class("quota_limited", &[429], &["leo_rate_limit"]),
            // 内容拦截：换账号没用
            class("content_blocked", &[], &["leo_empty_reply"]),
        ],
        vec![],
    )
}

/// 全部方法分发。
///
/// 宿主按方法名调用，未声明的方法返回 unsupported。
fn handle(method: &str, params: Value) -> Result<Value> {
    match method {
        // ── 生命周期 ──
        "init" => Ok(json!([metadata()])),
        "ping" => Ok(json!(true)),
        "provider.info" => Ok(metadata()),

        // ── 设置 ──
        "settings.schema" => Ok(settings::schema()),

        // ── 账号 ──
        "account.normalize" => account::normalize(&params),
        "account.view" => Ok(account::view(params.get("secret").unwrap_or(&Value::Null))),
        "account.identity" => Ok(account::identity(params.get("secret").unwrap_or(&Value::Null))),

        // ── 登录 ──
        "admin.action" if params["action"] == "auth.methods" => Ok(login::methods()),
        "admin.action" if params["action"] == "login.sms.send" => login::sms_send(&params),
        "admin.action" if params["action"] == "login.sms.verify" => login::sms_verify(&params),
        "login.start" => login::start(&params),
        "login.submit" => login::submit(&params),
        "login.poll" => login::poll(&params),
        "login.cancel" => login::cancel(&params),

        // ── 续期（上游不支持） ──
        "token.ensure" => {
            let secret = params.get("secret").unwrap_or(&Value::Null);
            match account::cookie_of_or_current(secret) {
                Ok(cookie) => Ok(json!(cookie)),
                Err(_) => Err(Error::http(401, "小猿账号缺少 cookie，请重新登录")
                    .with_code("leo_session_expired")),
            }
        }
        "token.refresh" => Err(Error::http(
            400,
            "小猿没有续期接口，cookie 过期请重新登录",
        )
        .with_code("refresh_unsupported")),
        "token.expiring" => Ok(json!(false)),

        // ── 模型 ──
        "models.list" => Ok(models::list()),
        "models.refresh" => Ok(models::list()),

        // ── 对话 ──
        "conversation" => {
            chat::forward(&params)?;
            Ok(Value::Null)
        }
        // 同时支持无状态 build_chat 方法名（部分宿主版本用这个）
        "chat" => {
            chat::forward(&params)?;
            Ok(Value::Null)
        }

        // ── 错误处理 ──
        "classify" => Ok(chat::classify(
            params["status"].as_u64().unwrap_or(502) as u16,
            &params["body"],
        )),
        "is_error_response" => Ok(json!(
            params["status"].as_u64().unwrap_or(502) >= 400
        )),
        "error.policy" => Ok(json!({ "stop": chat::should_stop(&params["body"]) })),
        "retry.decision" => Ok(json!({ "action": "default" })),
        "retry_advice" => Ok(Value::Null),
        "cooldown_models" => Ok(json!({ "models": [] })),

        // ── 思考参数 ──
        //
        // 上游没有 reasoning_effort 参数，但我们用提示词模拟思考，
        // 所以这里要告诉宿主「保留客户端的思考参数」，别把它剥掉。
        "reasoning_patch" => Ok(json!({
            "action": "keep",
            "reason": "上游无原生思考参数，插件通过提示词模拟，需要保留客户端设置"
        })),

        // ── 图片 ──
        //
        // 上游有上传接口（/image/upload → CDN URL），但对话侧
        // 是否真的做视觉理解尚未确认。实测红色图会答成蓝色，
        // 像是从 URL 猜的。所以这里声明不支持生成/编辑，
        // 输入侧的 markdown 图片由 payload 如实转发。
        "images.capabilities" => Ok(json!({ "generation": false, "editing": false })),

        _ => Err(Error::unsupported()),
    }
}