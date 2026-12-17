//! 模型目录。
//!
//! ── 为什么是固定表 ──
//!
//! 小猿上游没有 /v1/models 端点，也没有可枚举的模型列表。
//! 它只有一个对话接口，不同的「模型」实际上是同一接口加上
//! 不同的提示词档位 / 思考档位组合。
//!
//! 所以这里把三种常用组合暴露成三个模型名，客户端能选，
//! 但底层都打到同一个上游。这样 OpenAI 客户端不会因为
//! 拿不到模型列表就报错。

use crate::endpoints;
use agent2api_wasm_sdk::{json, Value};

/// 默认模型名。
pub const DEFAULT: &str = "leo-ai-chat";

/// 模型列表（OpenAI /v1/models 格式）。
pub fn list() -> Value {
    let data: Vec<Value> = endpoints::MODELS
        .iter()
        .map(|(id, label)| {
            json!({
                "id": id,
                "object": "model",
                "created": 0,
                "owned_by": "leo",
                // 非标准字段，宿主面板可以用它显示中文名
                "name": label,
            })
        })
        .collect();
    json!({ "object": "list", "data": data })
}

/// 默认模型（供 with_default_model 用）。
pub fn defaults() -> Vec<Value> {
    endpoints::MODELS
        .iter()
        .map(|(id, label)| {
            json!({
                "id": id,
                "label": label,
                "default": *id == DEFAULT,
            })
        })
        .collect()
}

/// 把模型名映射成思考档位覆盖。
///
/// ── 为什么要有这个 ──
///
/// 用户选 `leo-think` 就期望有思考，不该再去翻设置。
/// 但设置里的档位是全局的，模型级别的意图应该优先。
pub fn think_override(model: &str) -> Option<&'static str> {
    match model {
        "leo-think" => Some("high"),
        "leo-fast" => Some("off"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_has_all_models() {
        let v = list();
        assert_eq!(
            v["data"].as_array().unwrap().len(),
            endpoints::MODELS.len()
        );
    }

    #[test]
    fn defaults_has_one_default() {
        let d = defaults();
        let count = d
            .iter()
            .filter(|m| m["default"].as_bool() == Some(true))
            .count();
        assert_eq!(count, 1);
    }

    #[test]
    fn think_override_works() {
        assert_eq!(think_override("leo-think"), Some("high"));
        assert_eq!(think_override("leo-fast"), Some("off"));
        assert_eq!(think_override("leo-ai-chat"), None);
    }
}