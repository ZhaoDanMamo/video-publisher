# Rust ↔ Python worker 协议

- 传输：一次操作启动一个 Python 子进程；Rust 通过 stdin 写入一行 JSON 请求并关闭 stdin；
  Python 通过 stdout 输出若干行 JSON 事件（每行一个 JSON 对象，UTF-8），最后一行必须是 `result` 事件。
- 所有上游库的 `print`/日志都被重定向到 stderr，stdout 只承载协议 JSON。
- 退出码：协议正常结束时为 0；`result.ok` 表示业务成败。

## 调用方式

```bash
<python> worker/worker.py <ping|login|check|publish|status|works> [--fake]
```

环境变量：

| 变量 | 说明 |
|---|---|
| `VIDEO_PUBLISHER_DATA_DIR` | 应用数据目录（SQLite、Cookie、日志、二维码等） |
| `VIDEO_PUBLISHER_UPSTREAM_DIR` | social-auto-upload 主线目录（默认 `worker/upstream/social-auto-upload`） |
| `VIDEO_PUBLISHER_FAKE` | `1` 时进入演练模式（不访问真实平台） |
| `PLAYWRIGHT_BROWSERS_PATH` | patchright 浏览器目录（项目隔离时指向 `.toolchain/browsers`） |

## 请求（stdin 一行 JSON）

```json
{"platform":"douyin","accountName":"douyin_ab12","headless":true}
```

`publish` 请求由 Rust 在 `normalize_declaration` 之后组装，除 `platform`/`accountName`/`videoPath`/`title`/`desc`/`tags`/`schedule`/`cover*`/`collection`/`shortTitle`/`draft` 外，还包含作品类型与声明字段：

| 字段 | 适用平台 | 说明 |
|---|---|---|
| `contentDeclaration` | 全部 | 抖音=自主声明；快手=作者声明；视频号=视频标注；微博=内容声明（默认值已由 Rust 填充） |
| `videoType` | 微博 | `原创` / `二创` / `转载` |
| `isOriginal` | 视频号 | 是否开启原创声明（bool，默认 false） |
| `originalCategory` | 视频号 | 原创类型（`isOriginal=true` 时必有） |
| `repostSource` | 视频号 | 转载来源（仅视频标注=内容为转载时） |
| `shootDate` / `shootRegion` | 视频号 | 拍摄日期 `YYYY-MM-DD` / 拍摄地点数组 `[国家, 省, 市]`（仅视频标注=内容为自行拍摄时） |
| `extraStatement` | 微博 | 可选补充声明 |

`publish` 请求的 `title` 为选填（可为空字符串）；`worker/declaration_patches.py` 的 `allow_empty_title_on` 放宽上游四平台非空标题校验，空标题时不会写入占位文案。`publish` 的 `result.data.declaration` 会回显本次生效的声明字段（演练模式直接回显请求值，真实模式回显实际提交值）。真实模式 `publish` 的 `result.data.publishStatus` 还会回显平台状态：`{state, label, source, raw, checkedAt}`，`state` 取值 `published`（已发布）/ `reviewing`（审核中/处理中）/ `submitted`（已提交待确认）/ `failed`（平台未通过）/ `draft`（视频号草稿已保存）。`status` 请求携带 `platform`、`accountId`、`accountName`、`title`、`headless`，用于对已完成任务回查平台作品状态（微博暂不支持自动回查），结果同样在 `result.data.publishStatus` 中返回。

真实模式下登录/检测/发布/回查请求会携带 `accountId`，worker 据此使用 `<数据目录>/browser_profiles/<platform>_<accountId>` 作为该账号的持久化 Chromium 档案目录（Cookie 文件作为种子补齐缺失登录态）。

## 事件（stdout 每行一个 JSON）

| 事件 | 字段 | 说明 |
|---|---|---|
| `status` | `message` | 阶段提示 |
| `qr` | `pngBase64`, `message?` | 登录二维码（纯 base64，不含 data URL 前缀） |
| `progress` | `progress` (0-100，可为小数), `message?` | 发布进度；worker 通过 `progress.py` 定时小步推进并映射上游日志阶段（受当前阶段上限约束），避免长时间不动后大段跳变 |
| `sms_required` | `input` (固定 `sms_code`), `message` | 平台要求短信验证码；Rust 将该任务标记为 `awaitingInput = "sms_code"`，桌面端弹出输入框 |
| `sms_submitted` | `message` | worker 已读取并提交用户输入的验证码，Rust 清除等待状态 |
| `result` | `ok` (bool), `message`, `data?` | 最终结果，必须最后输出且只输出一次 |

### 抖音短信验证码输入

- 任务等待验证时，Rust 把 `task.awaitingInput` 设为 `sms_code`；桌面端弹窗通过 `task_submit_sms_code` 命令校验后把 4–8 位数字验证码写入 `<VIDEO_PUBLISHER_DATA_DIR>/verify_code.txt`（0600），并清除等待状态。
- `worker/douyin_sms.py` 包装上游 `_read_verify_code`：在抖音发布循环中实时读取并删除上述文件；若没有，则兼容读取 `worker/upstream/social-auto-upload/verify_code.txt`；仍没有验证码时输出 `sms_required`（同一轮等待只发一次），读到验证码后输出 `sms_submitted`。如果平台判定验证码错误/过期，下一轮会再次输出 `sms_required` 供重新输入。
- 发布结束（成功/失败）时 worker 与 Rust 都会清理残留的 `verify_code.txt`。

### 平台发布状态回显

- 真实发布时 `publish_status.py` 注册浏览器上下文关闭前钩子：在提交成功、关闭浏览器前扫描当前管理页/发布结果页的可见状态文本（优先按作品标题定位到对应卡片），并在 `result.data.publishStatus` 中返回 `published` / `reviewing` / `submitted` / `failed` / `draft`。
- Rust 不改变任务状态（仍为 `success` 表示提交动作完成），但前端任务中心会根据 `result.publishStatus.state` 显示「已发布 / 审核中 / 已提交 / 平台未通过 / 草稿已保存」徽标；任务消息也使用对应文案。
- 已完成任务可调用 `status` 回查：worker 打开平台作品管理页（抖音 `/creator-micro/content/manage`、快手 `/article/manage/video?status=0`、视频号 `/platform/post/list`），按标题匹配读取最新状态；微博暂不支持自动回查，返回错误提示到平台后台查看。
- 桌面端账号矩阵不经过 worker 登录：由 Tauri 后端 `src-tauri/src/embedded.rs` 在应用内创建真实子 WKWebView 加载平台官方登录/管理页；登录成功后由 Rust 将 WKWebView 的 Cookie 与 localStorage 整理成 Playwright `storage_state` 格式（`{cookies:[{name,value,domain,path,expires,httpOnly,secure,sameSite}], origins:[{origin,localStorage:[{name,value}]}]}`）加密写入数据库，并在 worker 运行时解密为 `cookies/{platform}_{alias}.json` 种子；域 Cookie 保留 `.douyin.com` 这类前导点。
- worker `login` 请求（`account_login_start` 备用接口 / CLI）仍保留：按设置里的 `headless` 运行，在平台真实登录页提取二维码并通过 `qr` 事件推送；生成的同一 storage_state 格式 Cookie 文件由 Rust 加密入库。
- `works` 请求：`{action: "list", platform, accountId, accountName, headless}` → `result.data.works`（`[{workId,title,publishTime,url,coverUrl,workType,status,statusState}]`，`coverUrl` 从平台列表 JSON 自动提取）；`action: "delete"` 额外携带 `workId`/`title`，复用同一账号持久化浏览器档案打开作品管理页，按标题定位卡片 → 菜单/复选删除 → 确认弹窗 → 重新拉取列表确认作品消失，结果 `{deleted,workId,title,checkedAt}`。当前支持抖音 / 快手 / 视频号，微博返回未适配提示。

## 平台键

| 键 | 平台 |
|---|---|
| `douyin` | 抖音 |
| `kuaishou` | 快手 |
| `tencent` | 视频号 |
| `weibo` | 微博 |
