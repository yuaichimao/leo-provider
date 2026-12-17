//! 小猿口算（Leo AI）端点与常量。
//!
//! ── 上游能力边界（实测） ──────────────────────────────────
//!
//! 1. SSE 帧只有 content / index / type 三个字段，
//!    **不存在原生 tool_calls 通道**。工具调用只能走文本标记，
//!    由宿主或上游自己解析，插件不做伪造。
//!
//! 2. 系统提示词在服务端拼装（《小猿 AI 智能学习伙伴问答指南》），
//!    请求体里没有任何 system / prompt / instructions 字段。
//!    所以我们注入的提示词是**追加在 userInput 里**，
//!    不是替换服务端那份。详见 prompt.rs。
//!
//! 3. chatSource 是服务端模板选择器：传字符串一律 400，传整数才通。
//!    不同整数对应不同人设模板（实测 0~6 有效，1 和 6 返回空回复）。

/// 上游 API 根。可在设置里覆盖，用于指向自建反代。
pub const DEFAULT_BASE: &str = "https://xyks.yuanfudao.com";

/// 对话接口（网页版，不需要 App 端签名）。
///
/// 2026-12 起 Android 端点 `/leo-ai-chat/android/chat` 在 cookie 有效时
/// 还会校验客户端签名，插件没有签名能力必然 417；
/// 网页版端点只认 cookie + 浏览器头，与 leo-ai-proxy 面板同一条通道。
pub const CHAT_PATH: &str = "/leo-ai-chat/api/ai-companion/chat?_productId=611&_appId=611&version=3.141.1";

/// 网页对话页地址，用于 Origin / Referer。
pub const WEB_REFERER: &str = "https://xyks.yuanfudao.com/bh5/leo-web-ai-chat/single-chat.html";

/// 网页版浏览器 UA。
pub const WEB_UA: &str =
    "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/120.0.0.0 Mobile Safari/537.36";

/// 图片上传接口。返回一个 fbcontent 的 CDN URL。
pub const UPLOAD_PATH: &str = "/leo-ai-chat/android/image/upload";

/// 登录相关。
pub const LOGIN_PASSWORD_PATH: &str = "/leo-auth/android/login/password";
pub const LOGIN_SMS_SEND_PATH: &str = "/leo-auth/android/login/sms/send";
pub const LOGIN_SMS_PATH: &str = "/leo-auth/android/login/sms";
pub const PROFILE_PATH: &str = "/leo-profile/android/user-info";

/// 默认上游版本号。服务端会校验，版本过低可能被拒。
pub const DEFAULT_VERSION: &str = "3.141.1";

/// 模型目录。上游不支持 /v1/models 枚举，
/// 这里是固定表，全部映射到同一个上游。
pub const MODELS: &[(&str, &str)] = &[
    ("leo-ai-chat", "小猿 Leo AI（默认）"),
    ("leo-fast", "小猿 Leo AI · 快速档"),
    ("leo-think", "小猿 Leo AI · 深度思考"),
];

/// 上游 SSE 帧 type 值。
pub mod frame {
    /// 正文增量
    pub const CONTENT: u64 = 3;
    /// 组合正文增量（部分场景用这个而不是 3）
    pub const COMPOSE_CONTENT: u64 = 15;
    /// 结束帧（用 i64，帧类型会取负值）
    pub const END: i64 = -1;
}

/// 思考档位。上游没有这个参数，是我们用提示词实现的。
pub mod think {
    pub const LOW: &str = "low";
    pub const MEDIUM: &str = "medium";
    pub const HIGH: &str = "high";
    pub const OFF: &str = "off";

    pub fn is_valid(level: &str) -> bool {
        matches!(level, LOW | MEDIUM | HIGH | OFF)
    }
}