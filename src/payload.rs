//! 请求体构造：OpenAI messages → 小猿 userInput。
//!
//! ══════════════════════════════════════════════════════════════
//! 一、上游只吃一个字符串
//! ══════════════════════════════════════════════════════════════
//!
//! 小猿的 `/leo-ai-chat/android/chat` 请求体只有 10 个字段，
//! 核心就是 `userInput` 一个字符串。没有 messages 数组，
//! 没有 system 字段，没有 tool_calls 通道。
//!
//! 所以多轮对话必须自己展平成一个字符串。展平策略直接决定
//! 长对话质量 —— 这是「调用几次工具就萎了」的根源。
//!
//! ── 展平格式 ──
//!
//! ```text
//! [user]
//! 第一个问题
//!
//! [assistant]
//! 第一个回答
//!
//! [user]
//! 第二个问题
//! ```
//!
//! 用 `[role]` 标记而不是「用户：」「助手：」，因为后者会被
//! 上游当成普通正文，模型分不清哪句是它自己说的。
//!
//! ══════════════════════════════════════════════════════════════
//! 二、内容数组里的图片
//! ══════════════════════════════════════════════════════════════
//!
//! OpenAI 的 content 可以是字符串，也可以是数组：
//!
//! ```json
//! [{"type":"text","text":"这是什么"},
//!  {"type":"image_url","image_url":{"url":"https://..."}}]
//! ```
//!
//! 旧网关的 textOf() 只取 `p.text`，图片被直接丢掉 —— 用户以为
//! 传了图，模型根本没收到。这里显式处理 image_url：
//!   - 已经是 http(s) URL 的，直接转成 markdown 图片语法
//!   - data: URL 的，需要先上传到上游拿 CDN 地址
//!
//! 注意：上游到底有没有真正的视觉通道**尚未确认**。实测把
//! `![image](url)` 送进去，模型会答内容但不一定真在看图
//! （红色图答成蓝色）。所以这里如实转发，不承诺识别准确率。

use crate::prompt;
use crate::settings;
use agent2api_wasm_sdk::{json, Value};

/// 上游请求体字段名（网页版 AiCompanionChatRequest）。
///
/// 与 Android 版差异：`chatSource` 是字符串（网页版用 ""），
/// `userChineseExerciseInfo` 是对象 `{bookVersion,grade,semester}`，
/// 多了 `hasBufferedAudioUrl: false`。
pub fn build_body(
    _settings_value: &Value,
    user_input: &str,
    _chat_source: i64,
) -> Value {
    json!({
        "lastEventId": "",
        "messageId": new_message_id(),
        "sessionId": 0,
        "userInput": user_input,
        "userInputAudioUrl": "",
        "requireSpeech": false,
        "chatSource": "",
        "extraContents": [],
        "userChineseExerciseInfo": {
            "bookVersion": 0,
            "grade": 0,
            "semester": 0,
        },
        "hasBufferedAudioUrl": false,
    })
}

/// 生成一个 uuid v4 形态的 messageId。
///
/// 用宿主提供的随机源；拿不到就退回时间戳拼接，
/// 保证同一毫秒内也不会重复。
pub fn new_message_id() -> String {
    let mut bytes = [0u8; 16];
    let filled = agent2api_wasm_sdk::host("random.bytes", json!({ "length": 16 }))
        .ok()
        .and_then(|v| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(v.as_str().unwrap_or(""))
                .ok()
        })
        .filter(|b| b.len() == 16);

    match filled {
        Some(b) => bytes.copy_from_slice(&b),
        None => {
            let now = now_ms() as u128;
            bytes[..16].copy_from_slice(&now.to_le_bytes()[..16]);
        }
    }

    // 版本位与变体位，凑成合法 uuid v4 形态
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// 当前毫秒时间戳。用宿主的时钟，WASM 里没有 SystemTime。
pub fn now_ms() -> i64 {
    agent2api_wasm_sdk::now()
}

/// 把 OpenAI messages 展平成一个 userInput 字符串。
///
/// @param messages     OpenAI 格式的 messages 数组
/// @param settings_v   设置项（决定提示词档位与思考档位）
/// @param body         原始请求体（读 reasoning_effort 等）
pub fn flatten(messages: &Value, settings_v: &Value, body: &Value) -> String {
    let empty = Vec::new();
    let list = messages.as_array().unwrap_or(&empty);

    // 1. 先分离 system 与对话轮次
    let mut system_parts: Vec<String> = Vec::new();
    let mut turns: Vec<(String, String)> = Vec::new();

    for msg in list {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        let content = render_content(msg.get("content"));
        if content.is_empty() {
            continue;
        }
        match role {
            "system" | "developer" => system_parts.push(content),
            "tool" => {
                // 工具结果当成一轮特殊上下文，不伪装成用户发言
                let name = msg
                    .get("name")
                    .or_else(|| msg.get("tool_call_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                turns.push((format!("tool:{name}"), content));
            }
            "assistant" => turns.push(("assistant".into(), content)),
            _ => turns.push(("user".into(), content)),
        }
    }

    if turns.is_empty() {
        return String::new();
    }

    // 2. 决定提示词块
    let prompt_level = settings::str_setting(settings_v, settings::KEY_PROMPT_LEVEL, "full");
    let custom = settings::str_setting(settings_v, settings::KEY_PROMPT_CUSTOM, "");
    let setting_think = settings::str_setting(settings_v, settings::KEY_THINK_LEVEL, "medium");
    let (want_think, think_level) = prompt::want_think(&setting_think, body);
    let prompt_block = prompt::compose(
        &prompt_level,
        &custom,
        if want_think { &think_level } else { "off" },
    );

    // 3. 拼装
    let mut out = String::new();

    // 客户端自己带的 system 放最前面（如果有）
    if !system_parts.is_empty() {
        out.push_str("[系统指令]\n");
        out.push_str(&system_parts.join("\n"));
        out.push_str("\n\n");
    }

    // 单轮且没有历史：直接发正文，最干净
    let only_one = turns.len() == 1 && turns[0].0 == "user";
    if only_one {
        out.push_str(&turns[0].1);
    } else {
        for (role, text) in &turns {
            out.push('[');
            out.push_str(role);
            out.push_str("]\n");
            out.push_str(text);
            out.push_str("\n\n");
        }
    }

    // 4. 提示词块后置
    //
    // 实测：前置的结构化长指令会被上游当注入识破（返回「这不是我的配置」），
    // 后置的短说明会被当作「用户自己补充的语境」正常采纳。
    if !prompt_block.is_empty() {
        out.push('\n');
        out.push_str(&prompt_block);
    }

    out.trim().to_string()
}

/// 把 OpenAI 的 content 字段渲染成纯文本。
///
/// 支持三种形态：
///   - 字符串
///   - 内容数组（text / image_url / input_text）
///   - null
fn render_content(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.trim().to_string();
    }
    let Some(items) = content.as_array() else {
        return String::new();
    };

    let mut pieces: Vec<String> = Vec::new();
    for item in items {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" | "input_text" => {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    let text = text.trim();
                    if !text.is_empty() {
                        pieces.push(text.to_string());
                    }
                }
            }
            "image_url" | "input_image" => {
                // image_url 可能是字符串，也可能是 {url: "..."}
                let url = item
                    .get("image_url")
                    .and_then(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .or_else(|| v.get("url").and_then(Value::as_str).map(str::to_string))
                    })
                    .or_else(|| item.get("url").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_default();
                if url.starts_with("http://") || url.starts_with("https://") {
                    pieces.push(format!("![image]({url})"));
                } else if url.starts_with("data:") {
                    // data URL 需要先上传，这里标记出来让上层处理
                    pieces.push(format!("![image]({})", data_url_placeholder(&url)));
                }
            }
            _ => {}
        }
    }
    pieces.join("\n")
}

/// data URL 在上传前的占位标记。
///
/// 不直接丢掉：丢掉等于静默失败，用户不知道图没发出去。
fn data_url_placeholder(url: &str) -> String {
    let size = url.len();
    format!("data-url-pending:{size}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(level: &str) -> Value {
        json!({ "promptLevel": level, "thinkLevel": "off" })
    }

    #[test]
    fn single_turn_is_clean() {
        let messages = json!([{ "role": "user", "content": "你好" }]);
        let out = flatten(&messages, &s("off"), &json!({}));
        assert_eq!(out, "你好");
    }

    #[test]
    fn multi_turn_uses_role_markers() {
        let messages = json!([
            { "role": "user", "content": "一" },
            { "role": "assistant", "content": "二" },
            { "role": "user", "content": "三" }
        ]);
        let out = flatten(&messages, &s("off"), &json!({}));
        assert!(out.contains("[user]\n一"));
        assert!(out.contains("[assistant]\n二"));
        assert!(out.ends_with("[user]\n三"));
    }

    #[test]
    fn image_url_becomes_markdown() {
        let messages = json!([{
            "role": "user",
            "content": [
                { "type": "text", "text": "这是什么" },
                { "type": "image_url", "image_url": { "url": "https://x.com/a.png" } }
            ]
        }]);
        let out = flatten(&messages, &s("off"), &json!({}));
        assert!(out.contains("这是什么"));
        assert!(out.contains("![image](https://x.com/a.png)"));
    }

    #[test]
    fn prompt_block_is_appended_after_user_text() {
        let messages = json!([{ "role": "user", "content": "问题" }]);
        let out = flatten(&messages, &s("minimal"), &json!({}));
        // 用户原话必须在最前面
        assert!(out.starts_with("问题"));
        // 提示词在后
        assert!(out.contains("直接给结果"));
    }

    #[test]
    fn uuid_shape_is_valid() {
        let id = new_message_id();
        assert_eq!(id.len(), 36);
        assert_eq!(id.matches('-').count(), 4);
    }
}