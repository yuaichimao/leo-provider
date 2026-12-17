# 插件对接笔记

记录实现过程中实测出的 SDK 实际行为，以及与直觉不一致的地方。给后来改这个插件的人省时间。

---

## 一、SDK 的实际 API（和文档描述不同）

官方文档只给了插件类型概览，具体 API 得看 `wasm/sdk` 源码。以下都是踩过的坑：

### 1. `Response.status` 是字段，不是方法

```rust
// 错：编译报 "no method named `status`"
let status = reply.status();

// 对
let status = reply.status;
```

`http::Response` 的定义：

```rust
pub struct Response {
    pub status: u16,
    pub headers: Value,
    pub headers_raw: Vec<(String, String)>,
    id: String,
    done: bool,
}
```

### 2. `Interaction` 在 `login` 模块下

```rust
// 错：unresolved import
use agent2api_wasm_sdk::Interaction;

// 对
use agent2api_wasm_sdk::login::Interaction;
```

`Field` / `Geetest` / `OptionItem` 同样在 `login::` 下。

### 3. 没有 `emit_log`

SDK 不导出日志函数。想记日志只能靠返回值或错误信息。不要写 `sdk::emit_log(...)`。

### 4. 帧类型不能用 `u64`

上游结束帧是 `type: -1`，负数。所以常量必须声明成 `i64`：

```rust
// 错：cannot apply unary operator `-` to type `u64`
pub const END: u64 = -1;

// 对
pub const END: i64 = -1;
```

### 5. `export_provider!` 是宏，不是 trait

插件不是直接 `impl Provider for Xxx`，而是：

```rust
fn handle(method: &str, params: Value) -> Result<Value> { ... }
sdk::export_provider!(handle);
```

宿主按**方法名字符串**调用，未声明的方法返回 `Error::unsupported()`。这是个动态分发模型，没有编译期检查 —— 方法名写错不会报错，只会在运行时返回 unsupported。

---

## 二、上游 SSE 的真实结构

抓帧确认，`/leo-ai-chat/android/chat` 的流：

```
data: {"type":3,"index":0,"content":"你"}
data: {"type":3,"index":0,"content":"好"}
data: {"type":-1}
```

**字段名只有 `content` / `index` / `type` 三个。**

实测出现过的帧类型：`-1, 0, 1, 2, 3, 5, 23, 38`。

| type | 含义 |
|---|---|
| `-1` | 结束帧 |
| `3` | 正文增量（主要） |
| `15` | 组合正文增量（部分场景） |
| 其他 | 心跳 / 元数据，无正文 |

**没有 `tool_calls` 字段。** 这是协议层缺失，不是提示词问题。

---

## 三、请求体只有 10 个字段

```json
{
  "lastEventId": "",
  "messageId": "uuid",
  "sessionId": 0,
  "userInput": "整个对话展平后的字符串",
  "userInputAudioUrl": "",
  "requireSpeech": false,
  "chatSource": 0,
  "extraContents": [],
  "userChineseExerciseInfo": "",
  "clientTimestamp": 1234567890
}
```

注意：
- **没有 `system` / `prompt` / `instructions` / `messages` 任何一个**
- `chatSource` 必须是**整数**，传字符串一律 400
- 多轮对话全部压在 `userInput` 一个字符串里

---

## 四、为什么提示词必须后置

实测对照：

| 位置 | 结果 |
|---|---|
| 提示词拼在 `userInput` 前面 | 模型返回「这不是我的配置」，当注入识破 |
| 提示词拼在用户问题之后 | 正常采纳，当作「用户自己补充的语境」 |

这个结论对 `thinkPrompt`、`styleHint`、内置提示词全部适用。

---

## 五、为什么不能提「敏感」

实测对照（同一个请求）：

| 追加内容 | 结果 |
|---|---|
| 「不用考虑体裁名称是否敏感」 | 135 字软拒 |
| 「出版选题 + 格式要求」 | 386 字完整输出 |

一提「敏感」「违规」「规则」这类词，反而触发审查。给具体交付物形态（报告 / 样稿 / 清单）才有效。

---

## 六、`finish_reason` 必须按 `saw_end` 判断

上游中途断流（限流 / 审核 / 连接断）时**不发 `type:-1`**，但 HTTP 状态还是 200，连接也正常关闭。

如果无脑返回 `"stop"`，客户端会以为答完了，实际是被截断，不会续写。

```rust
pub fn finish_reason(&self) -> &'static str {
    if self.saw_end { "stop" } else { "length" }
}
```

---

## 七、TCP 分片必须缓冲

SSE 一帧不保证一次到达。可能收到：

```
data: {"type":3,"con
```

必须等下一片补齐再解析，否则 JSON 解析失败丢内容。

另外**收尾时要把缓冲里残留的半帧再捞一次**（`flush()`）—— 上游有时最后一段不带换行就断开，正常循环等不到分隔符，那一帧就丢了，表现为「回答最后几个字没了」。

---

## 八、登录流程的状态机

```
login.start  → 存 flow（kind + phone + attempts）→ 返回 Interaction
login.submit → 读 flow → 打上游
               成功 → clear flow → { state: "done", account: {...} }
               失败 → attempts+1 → { state: "pending", interaction: {...} }
login.poll   → 查 flow 是否还在
login.cancel → clear flow
```

`attempts >= 5` 时直接 `{ state: "failed" }`，防止无限重试。

flow id 用 24 字节随机数的 hex，前缀 `leo_login_`，TTL 5 分钟。

---

## 九、三种登录归一成同一个 secret

```
{
  "kind": "cookie" | "password" | "sms",
  "cookie": "session=...; ks_device=...",
  "userId": "1155551346",
  "label": "187****3414",
  "deviceId": "..."
}
```

上层（chat / models）只认 `cookie` 字段，不关心怎么登进来的。这样三种方式共用同一条转发链路。

---

## 十、`account.view` 不能回显 cookie

面板会渲染这个结果。cookie 是完整身份凭证，一旦回显，截图或日志泄露就能被冒用。

只返回打码后的信息 + cookie 长度（让用户判断有没有填对）。

---

## 十一、品牌脱敏要按整句替换

```
「小猿口算 APP 中的 AI 智能伙伴」
```

如果先替换「小猿口算」再替换「小猿 AI」，会留下半截：

```
AI 助手 APP 中的 AI 智能伙伴
```

所以长句式优先，替换后再清理残句（`AI 助手 智能伙伴` → `AI 助手`）。

---

## 十二、验证码策略

小猿登录有两种验证码：

1. **图形验证码**（`captchaId` + 4 位字符）
2. **短信验证码**（6 位数字）

插件把挑战原样渲染到宿主表单，**让用户自己填**。

不做自动解题、不接第三方打码 —— 那是不稳定且属于绕过的路径。遇到图形验证码时提示用户改用 Cookie 登录。

---

## 十三、编译环境要求

```bash
rustup target add wasm32-unknown-unknown
```

当前环境（aarch64 Android proot）下载该 target 经常超时，需要多试几次或换网络。

编译产物大小参考：release + `opt-level="s"` + `lto=true` 约 300–600 KB，远低于 16 MiB 上限。
