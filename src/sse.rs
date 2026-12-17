//! 上游 SSE → OpenAI 流式协议。
//!
//! ══════════════════════════════════════════════════════════════
//! 一、上游帧格式（抓帧实测）
//! ══════════════════════════════════════════════════════════════
//!
//! ```text
//! data: {"type":3,"index":0,"content":"你"}
//! data: {"type":3,"index":0,"content":"好"}
//! data: {"type":-1}
//! ```
//!
//! 帧类型实测出现过：-1, 0, 1, 2, 3, 5, 23, 38。
//! 只有 3（和少数场景的 15）携带正文增量，-1 是结束帧。
//! **所有字段名只有 content / index / type 三个** —— 没有
//! tool_calls、没有 usage、没有 finish_reason。
//!
//! ══════════════════════════════════════════════════════════════
//! 二、为什么要自己维护 saw_end
//! ══════════════════════════════════════════════════════════════
//!
//! 上游中途断流时不发 -1，但 HTTP 状态还是 200，连接也正常关闭。
//! 客户端看到「正常结束」就以为答完了，实际是被截断。
//!
//! 所以这里记录有没有收到 -1：
//!   收到   → finish_reason = "stop"
//!   没收到 → finish_reason = "length"，客户端才知道该续写
//!
//! 这个标记是本插件能给出的最重要信息之一。旧网关把它硬编码成
//! "stop"，导致所有截断都被伪装成正常完成。

use crate::endpoints::frame;
use agent2api_wasm_sdk::{json, Value};

/// 解析状态机。
///
/// ── 为什么要缓冲 ──
///
/// TCP 分片不保证一帧完整到达。可能收到 "data: {\"type\":3,\"con"，
/// 必须等下一片补齐再解析，否则会 JSON 解析失败丢内容。
pub struct StreamState {
    /// 未处理完的字节缓冲
    buffer: Vec<u8>,
    /// 是否收到过结束帧
    pub saw_end: bool,
    /// 累计正文长度（用于统计与空响应判断）
    pub text_len: usize,
    /// 是否已经开始向客户端吐数据
    pub started: bool,
    /// 是否已经发出 [DONE]
    pub done: bool,
}

impl Default for StreamState {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamState {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            saw_end: false,
            text_len: 0,
            started: false,
            done: false,
        }
    }

    /// 喂入一段字节，返回本次解析出的正文增量。
    ///
    /// 返回的 Vec 里每一项都是一段要发给客户端的正文。
    /// 空 Vec 表示这一片没有产出正文（可能是心跳帧或半帧）。
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(bytes);
        let mut out: Vec<String> = Vec::new();

        loop {
            // 找行分隔符
            let Some(pos) = find_newline(&self.buffer) else {
                // 缓冲过长且没有换行：数据异常，丢掉避免内存爆掉
                if self.buffer.len() > 4 * 1024 * 1024 {
                    self.buffer.clear();
                }
                break;
            };

            let line: Vec<u8> = self.buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\r', '\n']).trim();

            if line.is_empty() {
                continue;
            }
            // SSE 注释行
            if line.starts_with(':') {
                continue;
            }
            let Some(payload) = line.strip_prefix("data:") else {
                continue;
            };
            let payload = payload.trim();
            if payload.is_empty() || payload == "[DONE]" {
                if payload == "[DONE]" {
                    self.saw_end = true;
                }
                continue;
            }

            let Ok(value) = serde_json::from_str::<Value>(payload) else {
                // 单帧坏了不影响整条流，跳过
                continue;
            };

            if let Some(text) = extract_delta(&value, &mut self.saw_end) {
                if !text.is_empty() {
                    self.text_len += text.chars().count();
                    out.push(text);
                }
            }
        }

        out
    }

    /// 收尾时把缓冲里残留的不完整帧尝试解析一次。
    ///
    /// ── 为什么需要这一步 ──
    ///
    /// 上游有时最后一段不带换行就断开。正常循环等不到分隔符，
    /// 那一帧就丢了 —— 表现为「回答最后几个字没了」。
    pub fn flush(&mut self) -> Vec<String> {
        if self.buffer.is_empty() {
            return Vec::new();
        }
        let leftover = std::mem::take(&mut self.buffer);
        let text = String::from_utf8_lossy(&leftover);
        let text = text.trim();
        let Some(payload) = text.strip_prefix("data:") else {
            return Vec::new();
        };
        let payload = payload.trim();
        if payload.is_empty() || payload == "[DONE]" {
            return Vec::new();
        }
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            return Vec::new();
        };
        match extract_delta(&value, &mut self.saw_end) {
            Some(t) if !t.is_empty() => {
                self.text_len += t.chars().count();
                vec![t]
            }
            _ => Vec::new(),
        }
    }

    /// 根据是否收到结束帧给出 finish_reason。
    pub fn finish_reason(&self) -> &'static str {
        if self.saw_end {
            "stop"
        } else {
            // 没收到 END 帧 = 中途被掐断（限流/审核/连接断）
            "length"
        }
    }
}

/// 找第一个换行符的位置。
fn find_newline(buf: &[u8]) -> Option<usize> {
    buf.iter().position(|b| *b == b'\n')
}

/// 从一帧里取出正文增量。
///
/// 只有 frame::CONTENT(3) 和 frame::COMPOSE_CONTENT(15) 携带正文。
/// 其余类型返回 None。
fn extract_delta(value: &Value, saw_end: &mut bool) -> Option<String> {
    let kind = value.get("type").and_then(Value::as_i64)?;

    if kind == frame::END {
        *saw_end = true;
        return None;
    }
    if kind != frame::CONTENT as i64 && kind != frame::COMPOSE_CONTENT as i64 {
        return None;
    }
    value
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// 构造一个 OpenAI 流式 delta 帧。
pub fn sse_delta(id: &str, model: &str, content: &str, reasoning: bool) -> String {
    let field = if reasoning {
        "reasoning_content"
    } else {
        "content"
    };
    let payload = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": crate::payload::now_ms() / 1000,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": { field: content },
            "finish_reason": Value::Null,
        }],
    });
    format!("data: {}\n\n", payload)
}

/// 构造首帧（带 role）。
pub fn sse_role(id: &str, model: &str) -> String {
    let payload = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": crate::payload::now_ms() / 1000,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": "" },
            "finish_reason": Value::Null,
        }],
    });
    format!("data: {}\n\n", payload)
}

/// 构造收尾帧。
pub fn sse_finish(id: &str, model: &str, reason: &str, text_len: usize) -> String {
    let payload = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": crate::payload::now_ms() / 1000,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": reason,
        }],
        // usage 上游不提供，这里按字符数估算
        "usage": {
            "prompt_tokens": 0,
            "completion_tokens": text_len,
            "total_tokens": text_len,
        },
    });
    format!("data: {}\n\n", payload)
}

/// 构造错误帧。
pub fn sse_error(message: &str, code: &str) -> String {
    let payload = json!({
        "error": {
            "message": message,
            "type": "upstream_error",
            "code": code,
        }
    });
    format!("data: {}\n\n", payload)
}

/// SSE 结束标记。
pub const DONE: &str = "data: [DONE]\n\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_frames() {
        let mut s = StreamState::new();
        let out = s.push(b"data: {\"type\":3,\"index\":0,\"content\":\"ni\"}\n\ndata: {\"type\":3,\"index\":0,\"content\":\"hao\"}\n\n");
        assert_eq!(out, vec!["ni", "hao"]);
        assert_eq!(s.text_len, 5);
        assert!(!s.saw_end);
    }

    #[test]
    fn detects_end_frame() {
        let mut s = StreamState::new();
        s.push(b"data: {\"type\":-1}\n\n");
        assert!(s.saw_end);
        assert_eq!(s.finish_reason(), "stop");
    }

    #[test]
    fn missing_end_means_truncated() {
        let mut s = StreamState::new();
        s.push(b"data: {\"type\":3,\"content\":\"x\"}\n\n");
        assert_eq!(s.finish_reason(), "length");
    }

    #[test]
    fn handles_split_chunks() {
        let mut s = StreamState::new();
        // 第一片是不完整帧
        assert!(s.push(b"data: {\"type\":3,\"con").is_empty());
        // 第二片补齐
        let out = s.push(b"tent\":\"ok\"}\n\n");
        assert_eq!(out, vec!["ok"]);
    }

    #[test]
    fn ignores_unknown_frame_types() {
        let mut s = StreamState::new();
        let out = s.push(b"data: {\"type\":38,\"content\":\"ignored\"}\n\n");
        assert!(out.is_empty());
    }

    #[test]
    fn flush_recovers_last_unterminated_frame() {
        let mut s = StreamState::new();
        s.push(b"data: {\"type\":3,\"content\":\"tail\"}");
        let out = s.flush();
        assert_eq!(out, vec!["tail"]);
    }

    #[test]
    fn compose_content_type_15_works() {
        let mut s = StreamState::new();
        let out = s.push(b"data: {\"type\":15,\"content\":\"c15\"}\n\n");
        assert_eq!(out, vec!["c15"]);
    }
}