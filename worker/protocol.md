# Rust ↔ Python worker 协议

- 传输：一次操作启动一个 Python 子进程；Rust 通过 stdin 写入一行 JSON 请求并关闭 stdin；
  Python 通过 stdout 输出若干行 JSON 事件（每行一个 JSON 对象，UTF-8），最后一行必须是 `result` 事件。
- 所有上游库的 `print`/日志都被重定向到 stderr，stdout 只承载协议 JSON。
- 退出码：协议正常结束时为 0；`result.ok` 表示业务成败。

## 调用方式

```bash
<python> worker/worker.py <ping|login|check|publish> [--fake]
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

`publish` 的 `result.data.declaration` 会回显本次生效的声明字段（演练模式直接回显请求值，真实模式回显实际提交值）。

## 事件（stdout 每行一个 JSON）

| 事件 | 字段 | 说明 |
|---|---|---|
| `status` | `message` | 阶段提示 |
| `qr` | `pngBase64`, `message?` | 登录二维码（纯 base64，不含 data URL 前缀） |
| `progress` | `progress` (0-100), `message?` | 发布进度 |
| `result` | `ok` (bool), `message`, `data?` | 最终结果，必须最后输出且只输出一次 |

## 平台键

| 键 | 平台 |
|---|---|
| `douyin` | 抖音 |
| `kuaishou` | 快手 |
| `tencent` | 视频号 |
| `weibo` | 微博 |
