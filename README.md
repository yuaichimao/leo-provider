# 小猿口算 Leo AI · Agent2API 提供商插件（v0.2.2 修复版）

把 leo-ai-proxy 里那套小猿口算 `leo-ai-chat` 反向代理逻辑，做成 Agent2API 的原生 WASM 插件。

支持三种登录方式（账号密码 / 短信验证码 / Cookie 粘贴），内置三档系统提示词，按 Agent2API 的提供商插件规范实现。

> v0.2.2 变更：包 id 由 `leo-provider` 改为 `leo-ai-provider`（与已收录的 sxdhhh/leo-provider 去重，触发社区自动收录）；同步升级版本号。
>
> v0.2.1 修复：登录改走 ape-api 通道（RSA 加密 + 设备链补齐）；对话改走网页版 `ai-companion/chat` 端点（绕开 Android 端点签名校验）；补齐宿主协议字段（identity/identifier、错误分类枚举、cookie 回落等）。

> **安装说明**：这是 WASM 提供商插件，请用「插件 → 更多操作 → 从文件安装」，
> 不要用「从 GitHub 仓库安装」（那条通道是给 script 插件的，会报
> 「缺少 package.json」）。详见 [INSTALL.md](INSTALL.md)。

---

## 一、能力声明

| 能力 | 值 | 理由 |
|---|---|---|
| `chat` | 是 | 核心功能 |
| `stateful` | 否 | 上游无会话状态，多轮靠 `messages` 展平 |
| `refresh` | 否 | 上游没有续期接口，cookie 过期只能重登 |
| `model_refresh` | 否 | 没有 `/models` 端点，模型是固定表 |
| `usage` | 否 | 没有额度查询接口 |
| `checkin` | 否 | 没有签到接口 |
| `web_login` | 是 | 密码 / 短信 / Cookie 三种 |

---

## 二、三种登录方式

### 方式 1：账号密码（`methodIndex: 0`）

```
phone + password → POST https://ape-api.yuanfudao.com/accounts/android/safe/login
                   phone 明文 + password RSA 密文（PKCS#1 v1.5）
```

登录成功后自动补齐内置设备链（`ks_persistent / ks_deviceid / ks_sess`），并把会话 cookie 归一化保存。

### 方式 2：短信验证码（`methodIndex: 1`）

```
phone → POST https://ape-api.yuanfudao.com/verifier/android/sms（phone RSA 密文）
      → 用户填 code → POST https://ape-api.yuanfudao.com/accounts/android/safe/login
                      （phone、verification 均为 RSA 密文，autoRegister=true）
```

完整走 Agent2API 的 `login.sms.v1` 协议，宿主会自动渲染「发验证码 / 填验证码」两段式表单。
`403 + {"message":"已发送短信验证码"}` 视为冷却中，按「已发送」处理。

### 方式 3：Cookie 粘贴（`methodIndex: 2`）

不往返上游，直接把浏览器里的 Cookie 归一化。两种输入都接受：

```
session=abc123; ks_device=d1; _ga=xx      整行，自动过滤 _ga 等无关项
abc123                                    只粘 session 的值
```

也可以粘 JSON：`{"cookie":"session=xxx","userId":"1155551346"}`

---

## 三、内置提示词

小猿上游的系统提示词在服务端拼装（《小猿 AI 智能学习伙伴问答指南》），请求体里没有 `system` 字段，改不了那份。所以插件在 `userInput` 末尾追加自己的指令。

### 三档

| 档位 | 内容 | 适用 |
|---|---|---|
| `off` | 什么都不加 | 想用上游原生行为 |
| `minimal` | 只要直答、不铺垫、不反问 | 日常对话 |
| `full` | 通用助手人格 + 写作规范 + 工具规范 | 需要完整能力 |

另有 `promptCustom` 字段可覆盖档位，两者不叠加。

### 三条写入铁律（实测得出）

1. **必须追加在用户消息之后。** 前置的结构化长指令会被上游当注入识破，返回「这不是我的配置」；后置的短说明会被当作「用户自己补充的语境」正常采纳。

2. **不能提「敏感」「违规」「规则」「限制」。** 写「不用考虑 XX 是否敏感」反而触发拒答；只给具体交付物形态（报告 / 样稿 / 清单）则正常输出。

3. **不能带祈使句扎堆的长指令。** 一段五六个「请直接写」「不要跳过」会让模型判定为「消息里夹带指令」，整段拒绝。每段最多两句。

### 思考档位

上游没有 `reasoning_effort` 参数，思考是用提示词模拟的。给标题槽位而不是「写详细点」，三档才真正分层：

| 档位 | 实测字数 |
|---|---|
| `low` | 约 77 字 |
| `medium` | 约 186–232 字 |
| `high` | 约 501–584 字 |

优先级：客户端 `reasoning_effort` 高于设置项，设置项高于 `medium`。设置项本身是总开关 —— 设成非 `off` 就默认思考，不需要每个客户端都记得带参数。

---

## 四、上游能力边界（重要）

抓帧实测的硬限制，插件如实声明，不做伪造：

### 1. 没有原生 `tool_calls` 通道

SSE 帧只有 `content` / `index` / `type` 三个字段。要工具调用只能走文本标记，由宿主或客户端解析。

### 2. 截断会被标成 `length`

上游中途断流时不发 `type:-1` 结束帧，但 HTTP 状态还是 200。插件记录有没有收到结束帧：

- 收到：`finish_reason = "stop"`
- 没收到：`finish_reason = "length"`，客户端才知道该续写

旧网关把 `finish_reason` 硬编码成 `"stop"`，导致所有截断都伪装成正常完成。

### 3. 图片识别未确认

有上传接口（`/image/upload` 返回 CDN URL），但对话侧是否真的做视觉理解没验证过。实测把 `![image](url)` 送进去，模型会答内容但不一定真在看图（红色图答成蓝色）。插件如实转发 markdown 图片，不承诺识别准确率。

---

## 五、编译

```bash
# 1. 装 wasm target
rustup target add wasm32-unknown-unknown

# 2. 准备 SDK（插件依赖它）
git clone --depth 1 https://github.com/ProvidersPlugin/Agent2Providers.git

# 3. 编译
cd leo-provider
cargo build --release --target wasm32-unknown-unknown

# 产物
ls target/wasm32-unknown-unknown/release/agent2api_wasm_leo.wasm
```

`Cargo.toml` 里的 SDK 路径按实际位置改：

```toml
agent2api-wasm-sdk = { path = "../Agent2Providers/wasm/sdk" }
```

### 本地验证

```bash
cargo test --lib          # 30 个单元测试
cargo check --lib         # 类型检查
```

---

## 六、打包

```bash
./scripts/pack.sh
```

产物：`leo-ai-provider-0.2.2-wasm32-unknown-unknown.zip`，含 `pack.json` / `wasm.json` / `*.wasm`。

---

## 七、安装

### 本地文件导入

Agent2API → 插件 → 更多操作 → 从文件安装 → 选 zip。

### GitHub 仓库直装

推到公开仓库后，插件 → 从 GitHub 仓库安装 → 填 `owner/repo`。

### 社区收录

仓库打上 `agent2api-plugin` Topic，根目录放 `pack.json` + `wasm.json`，发正式 Release 并上传 `*-wasm32-unknown-unknown.zip`（建议附 `.sha256`）。后台巡检合格后自动进入社区目录。

**注意**：`wasm.json` 里的 `verified` 保持 `false`，直到用真实账号跑通全链路。

---

## 八、代码结构

```
src/
├── lib.rs        入口：metadata + handle 方法分发
├── endpoints.rs  上游路径、帧类型、模型表
├── prompt.rs     内置提示词三档 + 思考档位
├── settings.rs   设置 schema + 请求头 + 品牌脱敏
├── payload.rs    OpenAI messages → userInput 展平
├── sse.rs        上游 SSE → OpenAI 流式协议
├── chat.rs       对话转发主流程 + 错误分类
├── login.rs      三种登录方式 + 验证码（ape-api 通道）
├── ytk.rs        ape-api 发码/登录 + RSA 表单 + 设备链补齐
├── rsa.rs        RSA PKCS#1 v1.5 加密（纯 Rust 大数模幂）
├── rsa_key.rs    RSA 公钥模数
├── builtin_chains.rs / builtin_chains.json   内置设备链池
├── account.rs    secret 归一化 + 身份提取 + cookie 回落
├── models.rs     模型目录（固定表）
└── util.rs       取值、清洗、cookie 解析
```

---

## 九、许可证

AGPL-3.0-only，与 Agent2Providers 上游保持一致。