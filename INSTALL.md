# 安装方式（重要）

## 报错原因：用错了安装通道

在插件商店里输入 `github:yuaichimao/leo-provider` 会报：

```
安装「github:yuaichimao/leo-provider」失败：插件包缺少 package.json
```

**这不是包的问题。** `github:owner/repo` 这个前缀属于 **script 插件通道**（QuickJS 沙箱），它要求仓库里有 `package.json` + JS 入口，是给定时任务插件用的。

⚠️ 从 UI 上看，"从 GitHub 仓库安装"和"从文件安装"都在插件页，很容易以为是同一套规范。实际是两条完全独立的路径。

---

## 两条通道的对比

| | script 插件 | WASM 插件（本插件） |
|---|---|---|
| 沙箱 | QuickJS-NG | WASM（无 WASI） |
| 清单 | `package.json` | `pack.json` + `wasm.json` |
| 入口 | JS 文件（`main`/`exports`） | `.wasm` 二进制 |
| `github:` 前缀 | ✅ 支持 | ❌ 不支持 |
| 安装接口 | `/api/plugins/scripts/install` | `/api/plugins/install` |
| UI 入口 | 插件页 → 从 GitHub 仓库安装 | 插件页 → 更多操作 → **从文件安装** |

报错文本 `插件包缺少 package.json` 来自：

```
desktop-tauri/src-tauri/server/src/server/core/plugin_host/script/packages.rs:237
```

`github:` 前缀的解析在：

```
desktop-tauri/src-tauri/server/src/server/core/plugin_host/script/source.rs:39
```

两个文件都在 `plugin_host/script/` 下 —— 一眼就能看出它只服务 script 插件。

---

## 正确的安装方式

### 方式一：从文件安装（推荐，立即可用）

1. 下载 Release 的 zip：

   ```
   https://github.com/yuaichimao/leo-provider/releases/download/v0.2.2/leo-ai-provider-0.2.2-wasm32-unknown-unknown.zip
   ```

2. Agent2API → **插件** → **更多操作** → **从文件安装**

3. 选择 zip，确认权限清单，安装

前端会把 zip 转 base64 POST 到 `/api/plugins/install`，走 `prepare_pack` 校验。我们的包已通过全部校验（见 `scripts/preflight.py`）。

### 方式二：等官方收录（需要签名）

商店里的「安装」按钮走的是另一条路：

```
POST /api/plugins/install-from-release  { id, target }
```

它不做 GitHub 解析，而是**按 id 去官方索引里查**：

```
https://cdn.agent2api.dev/agent2api/feeds/plugins/catalog.json
```

当前索引有 43 个插件，**全部 `requireSigned: true`**。

也就是说：**进商店必须有官方私钥的 ed25519 签名**，签名私钥不在开源仓库里。

签名校验逻辑在：

```
desktop-tauri/src-tauri/server/src/server/core/plugin_host/install.rs:99  verify_signature()
```

公钥表是编译期常量 `OFFICIAL_PUBKEYS`，只有官方发布者能签。

### 方式三：自建插件源（也需要签名）

文档里提到的「自定义插件源」托管 `catalog.json`，但装包时仍然走同一个 `verify_signature`。自建源能解决"我的插件在你的列表里"，解决不了"包没签名"。

---

## 签名状态与限制

`pack.json` 里没有 `signature` 字段时，`verify_signature` 返回：

```rust
SignatureState::Unsigned, None
```

**Unsigned 是允许安装的** —— 所以文件安装能过。

但商店收录要求 `requireSigned: true`，没有官方签名就进不了商店列表。

---

## 本插件当前状态

| 项目 | 状态 |
|---|---|
| 包结构合法（prepare_pack 全过） | ✅ 21 项校验通过 |
| 文件安装 | ✅ 可直接装 |
| GitHub 直装（`github:` 前缀） | ❌ 不适用（那是 script 通道） |
| 商店收录 | ⏸ 需官方签名，私钥不在开源仓库 |
| 自建插件源 | ⏸ 同样需要签名 |

---

## 自检命令

```bash
# 打包
./scripts/pack.sh

# 模拟宿主 prepare_pack 校验（21 项）
./scripts/preflight.py

# 按官方收录清单核验（14 项）
GH_TOK=xxx ./scripts/verify.py
```

`preflight.py` 是把 `install.rs` 的校验规则用 Python 重写了一遍，改包前跑一次能提前发现问题。
