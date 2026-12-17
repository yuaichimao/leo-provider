//! 对话转发。
//!
//! ══════════════════════════════════════════════════════════════
//! 一、流程
//! ══════════════════════════════════════════════════════════════
//!
//! ```text
//! OpenAI 请求
//!   → flatten(messages)          展平成 userInput
//!   → build_body()               构造上游 10 字段请求体
//!   → http::open_raw(POST)       发请求，拿原始流
//!   → StreamState.push()         逐片解析
//!   → sse_delta()                转成 OpenAI 帧吐给客户端
//!   → sse_finish(saw_end)        按是否收到 END 帧标 stop/length
//! ```
//!
//! ══════════════════════════════════════════════════════════════
//! 二、为什么先攒一段再吐
//! ══════════════════════════════════════════════════════════════
//!
//! 上游可能先返回几个空帧或非正文帧。如果第一片就直接
//! stream_head(200)，客户端会先收到一个空的开头，之后再出错
//! 就没法改了 —— HTTP 状态码已经发出去了。
//!
//! 所以攒到第一段真实正文才发头。这样上游一上来就报错时，
//! 我们还能返回正确的错误状态码。

use crate::account;
use crate::endpoints;
use crate::payload;
use crate::settings;
use crate::sse::{self, StreamState};
use agent2api_wasm_sdk::{self as sdk, http, json, Error, Result, Value};

/// 转发一次对话。
///
/// @param params  宿主传来的 conversation 参数，含 secret / messages / settings
pub fn forward(params: &Value) -> Result<()> {
    let settings_v = params.get("settings").cloned().unwrap_or(json!({}));
    let body_in = params.get("body").cloned().unwrap_or(json!({}));
    let model = body_in
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("leo-ai-chat")
        .to_string();
    let stream_wanted = body_in
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    // 1. 取 cookie
    let cookie = account::cookie_of_or_current(params.get("secret").unwrap_or(&Value::Null))?;

    // 2. 展平 messages
    let messages = body_in.get("messages").cloned().unwrap_or(json!([]));
    let user_input = payload::flatten(&messages, &settings_v, &body_in);
    if user_input.trim().is_empty() {
        return Err(Error::http(400, "messages 里没有可用内容").with_code("leo_empty_input"));
    }

    // 3. 构造上游请求
    let chat_source = settings::int_setting(&settings_v, settings::KEY_CHAT_SOURCE, 0);
    let upstream_body = payload::build_body(&settings_v, &user_input, chat_source);
    let url = format!("{}{}", settings::base(&settings_v), endpoints::CHAT_PATH);
    let headers = settings::headers(&settings_v, &cookie);
    let timeout = settings::int_setting(&settings_v, settings::KEY_TIMEOUT, 120_000).max(5_000) as u64;

    let raw = serde_json::to_vec(&upstream_body)
        .map_err(|_| Error::http(500, "请求体序列化失败"))?;

    let mut response = http::open_raw_timeout("POST", &url, headers, Some(&raw), timeout)?;

    // 4. 状态码检查
    let status = response.status;
    if status == 401 || status == 403 {
        return Err(Error::http(401, "小猿账号已失效，请重新登录").with_code("leo_session_expired"));
    }
    if status == 417 {
        return Err(Error::http(401, "上游签名校验失败，请重新登录或更新版本号")
            .with_code("leo_sign_failed"));
    }
    if status == 429 {
        return Err(Error::http(429, "上游限流，请稍后重试").with_code("leo_rate_limit"));
    }
    if status >= 400 {
        let detail = response
            .bytes(8 * 1024)
            .map(|b| String::from_utf8_lossy(&b).to_string())
            .unwrap_or_default();
        return Err(Error::http(502, format!("上游返回 {status}: {}", truncate(&detail, 300)))
            .with_code("leo_upstream_error"));
    }

    // 5. 逐片解析并转发
    let id = format!("chatcmpl-{}", payload::new_message_id().replace('-', ""));
    let desensitize = settings::bool_setting(&settings_v, settings::KEY_DESENSITIZE, true);
    let mut state = StreamState::new();
    let mut head_sent = false;

    loop {
        let chunk = match response.read() {
            Ok(Some(bytes)) => bytes,
            Ok(None) => break,
            Err(e) => {
                // 已经吐过内容就不能再改状态码，只能发错误帧收尾
                if head_sent {
                    let _ = sdk::stream_bytes(sse::sse_error(&e.message, "leo_stream_broken").as_bytes());
                    let _ = sdk::stream_bytes(sse::DONE.as_bytes());
                    return Ok(());
                }
                return Err(e);
            }
        };

        for piece in state.push(&chunk) {
            let text = if desensitize {
                settings::desensitize(&piece)
            } else {
                piece
            };
            if !head_sent {
                sdk::stream_head(200)?;
                sdk::stream_bytes(sse::sse_role(&id, &model).as_bytes())?;
                head_sent = true;
            }
            sdk::stream_bytes(sse::sse_delta(&id, &model, &text, false).as_bytes())?;
        }
    }

    // 6. 收尾：把缓冲里残留的半帧再捞一次
    for piece in state.flush() {
        let text = if desensitize {
            settings::desensitize(&piece)
        } else {
            piece
        };
        if !head_sent {
            sdk::stream_head(200)?;
            sdk::stream_bytes(sse::sse_role(&id, &model).as_bytes())?;
            head_sent = true;
        }
        sdk::stream_bytes(sse::sse_delta(&id, &model, &text, false).as_bytes())?;
    }

    // 7. 空响应判定
    //
    // 上游有时 200 + 空帧就结束（内容被审核拦掉但不报错）。
    // 这种情况如果不报错，客户端会收到一个空的正常回答。
    if state.text_len == 0 {
        if head_sent {
            sdk::stream_bytes(
                sse::sse_error("上游返回了空内容（可能被审核拦截）", "leo_empty_reply").as_bytes(),
            )?;
            sdk::stream_bytes(sse::DONE.as_bytes())?;
            return Ok(());
        }
        return Err(Error::http(502, "上游返回了空内容（可能被审核拦截）")
            .with_code("leo_empty_reply"));
    }

    // 8. 正常收尾
    if !head_sent {
        sdk::stream_head(200)?;
        sdk::stream_bytes(sse::sse_role(&id, &model).as_bytes())?;
    }
    let reason = state.finish_reason();
    sdk::stream_bytes(sse::sse_finish(&id, &model, reason, state.text_len).as_bytes())?;
    sdk::stream_bytes(sse::DONE.as_bytes())?;

    // 非流式请求也走同一条流式链路，宿主会聚合。
    // 上游只有 SSE，没有一次性返回的端点，所以这里不做分支。
    let _ = stream_wanted;

    Ok(())
}

/// 截断字符串用于错误信息，避免把整页 HTML 塞进错误里。
fn truncate(text: &str, max: usize) -> String {
    let cleaned = text.replace(['\n', '\r'], " ");
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max).collect::<String>() + "…"
    }
}

/// 错误分类：给网关决定要不要换账号重试。
///
/// ⚠️ 返回的 `kind` 必须是宿主认识的四个枚举值：
/// `quota_limited` / `token_expired` / `content_blocked` / `fatal`。
/// 写成自定义名字（如 auth / rate_limit / content）会被宿主判
/// 「插件返回的错误分类无法解析：unknown variant ...」。
pub fn classify(status: u16, body: &Value) -> Value {
    let message = body
        .get("message")
        .or_else(|| body.get("msg"))
        .or_else(|| body.get("error"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let code = body
        .get("code")
        .map(|v| v.to_string())
        .unwrap_or_default();

    // 账号问题：换账号能解决
    let auth_like = status == 401
        || status == 403
        || status == 417
        || code.contains("401")
        || message.contains("登录")
        || message.contains("token")
        || message.contains("cookie");
    if auth_like {
        return json!({
            "kind": "token_expired",
            "status": status,
            "message": message,
        });
    }

    // 限流：等一会儿或者换账号
    if status == 429 || message.contains("频繁") || message.contains("限流") {
        return json!({
            "kind": "quota_limited",
            "status": status,
            "message": message,
        });
    }

    // 内容拦截：换账号也没用，停止重试
    if message.contains("成长中") || message.contains("不支持") {
        return json!({
            "kind": "content_blocked",
            "status": status,
            "message": message,
        });
    }

    json!({ "kind": "fatal", "status": status, "message": message })
}

/// 是否应该停止重试。
///
/// 内容拦截类错误换账号没用，重试只会白烧配额。
pub fn should_stop(body: &Value) -> bool {
    let kind = classify(
        body.get("status").and_then(Value::as_u64).unwrap_or(502) as u16,
        body,
    );
    matches!(kind["kind"].as_str(), Some("content_blocked"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_auth_codes() {
        let v = classify(401, &json!({}));
        assert_eq!(v["kind"], "token_expired");
        let v = classify(417, &json!({}));
        assert_eq!(v["kind"], "token_expired");
    }

    #[test]
    fn classify_rate_limit() {
        let v = classify(429, &json!({}));
        assert_eq!(v["kind"], "quota_limited");
    }

    #[test]
    fn classify_content_block() {
        let v = classify(200, &json!({ "message": "抱歉，小猿还在成长中" }));
        assert_eq!(v["kind"], "content_blocked");
    }

    #[test]
    fn truncate_keeps_short() {
        assert_eq!(truncate("abc", 10), "abc");
        assert!(truncate(&"x".repeat(50), 10).ends_with('…'));
    }
}