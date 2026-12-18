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
