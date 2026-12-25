//! 账号矩阵右侧的真实内嵌浏览器（Tauri 子 WebView / macOS WKWebView）。
//!
//! 设计要点：
//! - 使用 Tauri `unstable` 的 `Window::add_child` 在主窗口内容区内创建独立的子 WebView，
//!   直接加载抖音 / 快手 / 视频号 / 微博的真实网页（未登录即平台官方二维码登录页，已登录即
//!   创作者中心页面，可查看账号信息与作品并直接撤销/删除）。
//! - 每个账号使用独立的 `WKWebsiteDataStore`（`profile_identifier`，由 platform + accountId
//!   稳定派生），避免同平台多账号 Cookie / localStorage 串用。
//! - 打开已有账号时，将数据库中加密保存的 Playwright storage_state 解密后注入子 WebView
//!   （Cookie 通过 `set_cookie`，localStorage 通过初始化脚本）；检测到登录成功后把最新
//!   Cookie + localStorage 反向写成同一 storage_state 格式并重新加密入库，供 Python worker
//!   发布、检测与作品管理复用。
//! - 新账号扫码登录：先在独立档案中打开平台登录页，检测到登录成功后创建账号记录并同步
//!   登录态；失败或离开时不会写入半成品账号。

use crate::core::{relative_cookie_name, Core};
use crate::crypto;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::models::{is_valid_platform, EmbeddedBounds, EmbeddedStatus};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::webview::cookie::{Cookie, SameSite};
use tauri::webview::{NewWindowResponse, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Rect, Url, Webview, WebviewUrl};

#[cfg(target_os = "macos")]
use block2::RcBlock;
#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::runtime::AnyObject;
#[cfg(target_os = "macos")]
use objc2_foundation::{
    ns_string, NSArray, NSDate, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieExpires,
    NSHTTPCookieName, NSHTTPCookiePath, NSHTTPCookiePropertyKey, NSHTTPCookieSameSiteLax,
    NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteStrict, NSHTTPCookieSecure,
    NSHTTPCookieValue, NSHTTPCookieVersion, NSMutableDictionary, NSString,
};
#[cfg(target_os = "macos")]
use objc2_web_kit::WKWebView;

#[derive(Clone, Default)]
pub struct EmbeddedState {
    inner: Arc<Mutex<EmbeddedInner>>,
}

#[derive(Default)]
struct EmbeddedInner {
    session: Option<Session>,
    seq: u64,
    /// 主 WKWebView 内容区相对原生视图的安全区偏移（macOS 标题栏/刘海等，逻辑像素）。
    content_inset: (f64, f64),
}

struct Session {
    label: String,
    platform: String,
    account_id: String,
    account_name: String,
    /// 新扫码账号：登录成功落库前为 true。
    pending_login: bool,
    logged_in: bool,
    /// 本次会话中是否已经在平台页面观察到未登录（用于区分“首次打开已登录账号”与“重新扫码登录”）。
    saw_logged_out: bool,
    cookies_synced: bool,
    /// 连续命中登录判定的轮询次数：至少连续两轮才确认，避免页面重定向瞬间误判
    login_streak: u8,
    just_saved: bool,
    title: String,
    last_error: Option<String>,
    previous_state: Value,
    post_login_nav_at: Option<Instant>,
}

// ---------------------------------------------------------------------------
// 平台地址与登录态判定
// ---------------------------------------------------------------------------

/// 已登录时展示账号信息 / 作品资产的平台管理页（也作为“返回管理页”的目标）。
pub fn entry_url(platform: &str) -> &'static str {
    match platform {
        "douyin" => "https://creator.douyin.com/creator-micro/content/manage",
        "kuaishou" => "https://cp.kuaishou.com/article/manage/video?status=0",
        "tencent" => "https://channels.weixin.qq.com/platform/post/list",
        "weibo" => "https://weibo.com/",
        _ => "https://creator.douyin.com/",
    }
}

/// 未登录 / 扫码登录时的入口地址（尽量直达平台官方扫码页）。
pub fn login_url(platform: &str) -> &'static str {
    match platform {
        // 抖音创作者中心未登录时直接在 creator.douyin.com 展示扫码登录，登录后停留/跳转管理页
        "douyin" => "https://creator.douyin.com/creator-micro/content/manage",
        // 快手 cp 首页未登录只是介绍页，直达 passport 扫码页并回调到创作者平台
        "kuaishou" => "https://passport.kuaishou.com/pc/account/login/?sid=kuaishou.web.cp.api&callback=https%3A%2F%2Fcp.kuaishou.com%2Frest%2Finfra%2Fsts%3FfollowUrl%3Dhttps%253A%252F%252Fcp.kuaishou.com%252Farticle%252Fmanage%252Fvideo%253Fstatus%253D0%26setRootDomain%3Dtrue",
        // 视频号助手未登录访问管理页会自动跳转到 /login.html 扫码页
        "tencent" => "https://channels.weixin.qq.com/platform/post/list",
        // 微博直接打开发送二维码的 passport 登录页，登录成功后跳回 weibo.com
        "weibo" => "https://passport.weibo.com/sso/signin?entry=miniblog&source=miniblog&url=https%3A%2F%2Fweibo.com%2F",
        _ => "https://creator.douyin.com/",
    }
}

fn cookie_auth_names(platform: &str) -> &'static [&'static str] {
    match platform {
        "douyin" => &["sessionid", "sessionid_ss"],
        "kuaishou" => &["passToken", "kuaishou.web.cp.api", "kuaishou.web.cp.api_st", "kuaishou.web.cp.api_ph", "userId"],
        "weibo" => &["SUB"],
        _ => &[],
    }
}

fn is_kuaishou_auth_cookie(name: &str) -> bool {
    name == "passToken" || name == "userId" || name.starts_with("kuaishou.web.cp.api")
}

fn cookies_have_auth<'a, I>(platform: &str, cookies: I) -> bool
where
    I: Iterator<Item = (&'a str, &'a str)>,
{
    let names = cookie_auth_names(platform);
    for (name, value) in cookies {
        if value.trim().is_empty() {
            continue;
        }
        if platform == "kuaishou" {
            if is_kuaishou_auth_cookie(name) {
                return true;
            }
        } else if names.contains(&name) {
            return true;
        }
    }
    false
}

/// 根据当前 URL 与子 WebView 的 Cookie 判断平台登录态。
pub fn is_logged_in(platform: &str, url: &str, cookies: &[Cookie<'static>]) -> bool {
    let raw = url.trim();
    if raw.is_empty() || raw == "about:blank" {
        return false;
    }
    let parsed = match Url::parse(raw) {
        Ok(u) => u,
        Err(_) => return false,
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    let has_auth = cookies_have_auth(platform, cookies.iter().map(|c| (c.name(), c.value())));

    match platform {
        "douyin" => host.ends_with("douyin.com") && has_auth,
        "kuaishou" => {
            host.ends_with("kuaishou.com")
                && !host.starts_with("passport.")
                && !path.contains("/pc/account/login")
                && has_auth
        }
        "tencent" => {
            host == "channels.weixin.qq.com"
                && path.starts_with("/platform")
                && !path.contains("login")
        }
        "weibo" => {
            (host == "weibo.com" || host.ends_with(".weibo.com"))
                && !host.starts_with("passport.")
                && !path.starts_with("/newlogin")
                && !path.starts_with("/login")
                && !path.starts_with("/signup")
                && !path.starts_with("/sso")
                && has_auth
        }
        _ => false,
    }
}

fn state_has_auth_cookie(platform: &str, state: &Value) -> bool {
    let items = state.get("cookies").and_then(Value::as_array);
    let Some(items) = items else { return false };
    let pairs: Vec<(&str, &str)> = items
        .iter()
        .filter_map(|c| {
            let name = c.get("name")?.as_str()?;
            let value = c.get("value").and_then(Value::as_str).unwrap_or("");
            Some((name, value))
        })
        .collect();
    if platform == "weibo" {
        return items.iter().any(|c| {
            c.get("value")
                .and_then(Value::as_str)
                .map(|v| !v.is_empty())
                .unwrap_or(false)
        });
    }
    cookies_have_auth(platform, pairs.into_iter())
}

fn has_any_cookie(state: &Value) -> bool {
    state
        .get("cookies")
        .and_then(Value::as_array)
        .map(|items| {
            items.iter().any(|c| {
                c.get("name")
                    .and_then(Value::as_str)
                    .map(|n| !n.is_empty())
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn target_url_for_existing(platform: &str, state: &Value, status: &str) -> String {
    match platform {
        // 快手 cp 首页/管理页未登录只显示平台介绍，没有二维码；没有登录 Cookie 时直达 passport 扫码页
        "kuaishou" => {
            if state_has_auth_cookie(platform, state) && status != "invalid" {
                entry_url(platform).to_string()
            } else {
                login_url(platform).to_string()
            }
        }
        // 微博首页游客也会落到 newlogin 且带游客 SUB；没有 Cookie 或已失效时直达 passport 二维码页
        "weibo" => {
            if has_any_cookie(state) && status != "invalid" {
                entry_url(platform).to_string()
            } else {
                login_url(platform).to_string()
            }
        }
        _ => entry_url(platform).to_string(),
    }
}

fn post_login_manage_target(platform: &str) -> Option<(&'static str, &'static str)> {
    match platform {
        "douyin" => Some((entry_url("douyin"), "/creator-micro/content/manage")),
        "kuaishou" => Some((entry_url("kuaishou"), "/article/manage/video")),
        "tencent" => Some((entry_url("tencent"), "/platform/post/list")),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 内嵌档案标识 / 视口
// ---------------------------------------------------------------------------

fn fnv1a64(data: &[u8], seed: u64) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ seed;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 为账号派生的稳定 16 字节 WKWebsiteDataStore 标识；不同账号完全隔离。
pub fn profile_id(platform: &str, account_id: &str) -> [u8; 16] {
    let key = format!("videopublisher:embedded:{platform}:{account_id}");
    let a = fnv1a64(key.as_bytes(), 0x9e37_79b9_7f4a_7c15);
    let b = fnv1a64(key.as_bytes(), 0x517c_c1b7_2722_0a95);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_be_bytes());
    out[8..].copy_from_slice(&b.to_be_bytes());
    // 设置 UUID v4 版本/variant 位，兼容 WKWebsiteDataStore 的 NSUUID 语义
    out[6] = (out[6] & 0x0f) | 0x40;
    out[8] = (out[8] & 0x3f) | 0x80;
    out
}

fn clean_bounds(bounds: EmbeddedBounds) -> EmbeddedBounds {
    let fix = |v: f64| if v.is_finite() { v } else { 0.0 };
    EmbeddedBounds {
        x: fix(bounds.x).max(0.0),
        y: fix(bounds.y).max(0.0),
        width: fix(bounds.width).max(0.0),
        height: fix(bounds.height).max(0.0),
    }
}

// ---------------------------------------------------------------------------
// storage_state（Playwright 格式）<-> WKWebView Cookie / localStorage
// ---------------------------------------------------------------------------

fn empty_state() -> Value {
    json!({ "cookies": [], "origins": [] })
}

#[derive(Clone, Debug)]
struct StoredCookie {
    name: String,
    value: String,
    domain: String,
    path: String,
    expires: f64,
    http_only: bool,
    secure: bool,
    same_site: Option<String>,
}

fn cookies_from_state(state: &Value) -> Vec<StoredCookie> {
    let mut out = Vec::new();
    let Some(items) = state.get("cookies").and_then(Value::as_array) else {
        return out;
    };
    for c in items {
        let Some(name) = c.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let value = c.get("value").and_then(Value::as_str).unwrap_or("");
        let domain = c
            .get("domain")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let path = c
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .unwrap_or("/")
            .to_string();
        let expires = c.get("expires").and_then(Value::as_f64).unwrap_or(-1.0);
        let http_only = c.get("httpOnly").and_then(Value::as_bool).unwrap_or(false);
        let secure = c.get("secure").and_then(Value::as_bool).unwrap_or(false);
        let same_site = c
            .get("sameSite")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        out.push(StoredCookie {
            name: name.to_string(),
            value: value.to_string(),
            domain,
            path,
            expires,
            http_only,
            secure,
            same_site,
        });
    }
    out
}

fn parse_same_site(raw: &str) -> Option<SameSite> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lax" => Some(SameSite::Lax),
        "strict" => Some(SameSite::Strict),
        "none" | "no_restriction" => Some(SameSite::None),
        _ => None,
    }
}

/// `cookie::Cookie::domain()` 会去掉 Domain 前导点（`.douyin.com` → `douyin.com`）。
/// Windows WebView2 的 `webview.cookies()` 返回的就是这种 Cookie；若直接写入 storage_state，
/// Playwright/Chromium 会把 `douyin.com` 当作 host-only Cookie，不会随 `creator.douyin.com`
/// 等子域请求发送，导致“内嵌浏览器已登录，但 worker 发布提示 cookie 失效”。
/// 这里对非 IP、多级域名统一恢复前导点（host-only Cookie 扩为同域子域 Cookie，不影响发送）。
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn restore_leading_dot_domain(raw: &str) -> String {
    let d = raw.trim();
    if d.is_empty() || d.starts_with('.') || d.starts_with('[') || d.contains(':') {
        return d.to_string();
    }
    let labels: Vec<&str> = d.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|p| p.is_empty()) {
        return d.to_string();
    }
    if labels.iter().all(|p| p.chars().all(|c| c.is_ascii_digit())) {
        return d.to_string(); // IPv4
    }
    format!(".{d}")
}

#[cfg(not(target_os = "macos"))]
fn stored_cookie_to_tauri(c: &StoredCookie) -> Option<Cookie<'static>> {
    if c.name.trim().is_empty() || c.domain.trim().is_empty() {
        return None;
    }
    let mut b = Cookie::build((c.name.clone(), c.value.clone()))
        .domain(c.domain.clone())
        .path(c.path.clone())
        .secure(c.secure)
        .http_only(c.http_only);
    if c.expires > 0.0 {
        if let Ok(dt) = tauri::webview::cookie::time::OffsetDateTime::from_unix_timestamp(c.expires as i64) {
            b = b.expires(tauri::webview::cookie::Expiration::DateTime(dt));
        }
    }
    // WKHTTPCookieStore 对未声明 SameSite 的 Cookie 也会回报 None；非 Secure Cookie
    // 标成 SameSite=None 在 Chromium 中无效，这里按浏览器默认回退为 Lax。
    if let Some(ss) = c.same_site.as_deref().and_then(parse_same_site) {
        let normalized = if ss == SameSite::None && !c.secure {
            SameSite::Lax
        } else {
            ss
        };
        b = b.same_site(normalized);
    }
    Some(b.build())
}

#[cfg(any(not(target_os = "macos"), test))]
fn tauri_cookie_to_json(c: &Cookie<'static>) -> Option<Value> {
    let name = c.name().trim();
    if name.is_empty() {
        return None;
    }
    let domain = restore_leading_dot_domain(c.domain().unwrap_or(""));
    let path = c.path().filter(|p| !p.is_empty()).unwrap_or("/").to_string();
    let expires = c
        .expires_datetime()
        .map(|dt| dt.unix_timestamp() as f64)
        .unwrap_or(-1.0);
    let secure = c.secure().unwrap_or(false);
    let same_site = match c.same_site() {
        Some(SameSite::Lax) => "Lax",
        Some(SameSite::Strict) => "Strict",
        Some(SameSite::None) if secure => "None",
        _ => "Lax",
    };
    Some(json!({
        "name": name,
        "value": c.value(),
        "domain": domain,
        "path": path,
        "expires": expires,
        "httpOnly": c.http_only().unwrap_or(false),
        "secure": secure,
        "sameSite": same_site,
    }))
}

fn stored_cookie_to_json(c: &StoredCookie) -> Value {
    let normalized_same_site = match c.same_site.as_deref().and_then(parse_same_site) {
        Some(SameSite::Lax) => "Lax",
        Some(SameSite::Strict) => "Strict",
        Some(SameSite::None) if c.secure => "None",
        _ => "Lax",
    };
    json!({
        "name": c.name,
        "value": c.value,
        "domain": c.domain,
        "path": if c.path.is_empty() { "/" } else { c.path.as_str() },
        "expires": c.expires,
        "httpOnly": c.http_only,
        "secure": c.secure,
        "sameSite": normalized_same_site,
    })
}

/// 直接从 WKWebView 的 WKHTTPCookieStore 读取 Cookie。
///
/// 不能使用 Tauri `Webview::cookies()` 的返回值做持久化：它基于 `cookie::Cookie`，
/// 读取/写入时都会去掉 Domain 的前导点（`.douyin.com` → `douyin.com`），
/// 会把域 Cookie 错误降级成 host-only Cookie，导致注入后无法随子域请求发送。
#[cfg(target_os = "macos")]
fn read_stored_cookies(webview: &Webview) -> Option<Vec<StoredCookie>> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<StoredCookie>>();
    webview
        .with_webview(move |pw| unsafe {
            let wk = &*(pw.inner() as *const WKWebView);
            let store = wk.configuration().websiteDataStore().httpCookieStore();
            let block = RcBlock::new(move |cookies: std::ptr::NonNull<NSArray<NSHTTPCookie>>| {
                let arr = cookies.as_ref();
                let mut out = Vec::new();
                for c in arr.iter() {
                    let name = c.name().to_string();
                    let domain = c.domain().to_string();
                    if name.trim().is_empty() || domain.trim().is_empty() {
                        continue;
                    }
                    let raw_path = c.path().to_string();
                    let path = if raw_path.is_empty() { "/".to_string() } else { raw_path };
                    let expires = if c.isSessionOnly() {
                        -1.0
                    } else {
                        c.expiresDate()
                            .map(|d| d.timeIntervalSince1970())
                            .unwrap_or(-1.0)
                    };
                    let same_site = c.sameSitePolicy().map(|p| p.to_string()).and_then(|p| {
                        match p.to_ascii_lowercase().as_str() {
                            "lax" => Some("Lax".to_string()),
                            "strict" => Some("Strict".to_string()),
                            "none" => Some("None".to_string()),
                            _ => None,
                        }
                    });
                    out.push(StoredCookie {
                        name,
                        value: c.value().to_string(),
                        domain,
                        path,
                        expires,
                        http_only: c.isHTTPOnly(),
                        secure: c.isSecure(),
                        same_site,
                    });
                }
                let _ = tx.send(out);
            });
            store.getAllCookies(&block);
        })
        .ok()?;
    rx.recv_timeout(Duration::from_secs(3)).ok()
}

#[cfg(not(target_os = "macos"))]
fn read_stored_cookies(webview: &Webview) -> Option<Vec<StoredCookie>> {
    let cookies = webview.cookies().ok()?;
    Some(
        cookies
            .iter()
            .filter_map(|c| {
                let name = c.name().to_string();
                // cookie crate 的 domain() 会去掉前导点，Windows 需恢复才能保存为域 Cookie
                let domain = restore_leading_dot_domain(c.domain().unwrap_or(""));
                if name.trim().is_empty() || domain.trim().is_empty() {
                    return None;
                }
                let same_site = match c.same_site() {
                    Some(SameSite::Lax) => Some("Lax".to_string()),
                    Some(SameSite::Strict) => Some("Strict".to_string()),
                    Some(SameSite::None) => Some("None".to_string()),
                    None => None,
                };
                Some(StoredCookie {
                    name,
                    value: c.value().to_string(),
                    domain,
                    path: c.path().filter(|p| !p.is_empty()).unwrap_or("/").to_string(),
                    expires: c
                        .expires_datetime()
                        .map(|d| d.unix_timestamp() as f64)
                        .unwrap_or(-1.0),
                    http_only: c.http_only().unwrap_or(false),
                    secure: c.secure().unwrap_or(false),
                    same_site,
                })
            })
            .collect(),
    )
}

#[cfg(target_os = "macos")]
unsafe fn build_ns_cookie(c: &StoredCookie) -> Option<Retained<NSHTTPCookie>> {
    let name = NSString::from_str(&c.name);
    let value = NSString::from_str(&c.value);
    let path = NSString::from_str(if c.path.is_empty() { "/" } else { &c.path });
    // 保留前导点：Domain=.douyin.com 才能随 creator.douyin.com 等子域请求发送
    let domain = NSString::from_str(&c.domain);
    let version = ns_string!("0");
    let bool_true = ns_string!("TRUE");
    let bool_false = ns_string!("FALSE");

    let props: Retained<NSMutableDictionary<NSHTTPCookiePropertyKey, AnyObject>> =
        NSMutableDictionary::from_slices(
            &[
                NSHTTPCookieName,
                NSHTTPCookieValue,
                NSHTTPCookiePath,
                NSHTTPCookieDomain,
                NSHTTPCookieVersion,
            ],
            &[&name, &value, &path, &domain, version],
        );
    props.insert(NSHTTPCookieSecure, if c.secure { bool_true } else { bool_false });
    // NSHTTPCookie 只要出现 HttpOnly 键就会把 Cookie 标记为 HttpOnly（即使值为 "FALSE"）：
    // HttpOnly Cookie 对页面脚本不可见，而视频号助手前端会用 document.cookie 判定登录态，
    // 误标后访问 /platform 会被重定向回 /login.html。因此仅在确实为 HttpOnly 时才写入该属性。
    if c.http_only {
        props.insert(ns_string!("HttpOnly"), bool_true);
    }
    if c.expires > 0.0 {
        let dt = NSDate::dateWithTimeIntervalSince1970(c.expires);
        props.insert(NSHTTPCookieExpires, &*dt);
    }
    match c.same_site.as_deref().and_then(parse_same_site) {
        Some(SameSite::Lax) => {
            props.insert(NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteLax);
        }
        Some(SameSite::Strict) => {
            props.insert(NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteStrict);
        }
        // 视频号等平台的登录 Cookie 为 SameSite=None; Secure：原样注入，避免丢失属性。
        Some(SameSite::None) if c.secure => {
            props.insert(NSHTTPCookieSameSitePolicy, ns_string!("None"));
        }
        _ => {}
    }
    NSHTTPCookie::cookieWithProperties(&props)
}

/// 把 storage_state 中的 Cookie 注入子 WebView（macOS 走原生 WKHTTPCookieStore，保留域前导点）。
#[cfg(target_os = "macos")]
fn inject_cookies(webview: &Webview, cookies: &[StoredCookie]) -> AppResult<()> {
    let items: Vec<StoredCookie> = cookies
        .iter()
        .filter(|c| !c.name.trim().is_empty() && !c.domain.trim().is_empty())
        .cloned()
        .collect();
    if items.is_empty() {
        return Ok(());
    }
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    webview
        .with_webview(move |pw| unsafe {
            let wk = &*(pw.inner() as *const WKWebView);
            let store = wk.configuration().websiteDataStore().httpCookieStore();
            let mut built: Vec<Retained<NSHTTPCookie>> = Vec::new();
            for c in &items {
                if let Some(cookie) = build_ns_cookie(c) {
                    built.push(cookie);
                }
            }
            if built.is_empty() {
                let _ = tx.send(());
                return;
            }
            let array = NSArray::from_retained_slice(&built);
            let done = RcBlock::new(move || {
                let _ = tx.send(());
            });
            store.setCookies_completionHandler(&array, Some(&done));
        })
        .map_err(|e| AppError::Msg(format!("注入登录 Cookie 失败：{e}")))?;
    rx.recv_timeout(Duration::from_secs(4))
        .map_err(|_| AppError::Msg("注入登录 Cookie 超时，请重试".into()))?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn inject_cookies(webview: &Webview, cookies: &[StoredCookie]) -> AppResult<()> {
    for c in cookies {
        if let Some(cookie) = stored_cookie_to_tauri(c) {
            let _ = webview.set_cookie(cookie);
        }
    }
    Ok(())
}

fn origin_map(state: &Value) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    let Some(items) = state.get("origins").and_then(Value::as_array) else {
        return map;
    };
    for item in items {
        let Some(origin) = item.get("origin").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let raw_items = item
            .get("localStorage")
            .or_else(|| item.get("local_storage"))
            .and_then(Value::as_array);
        let mut ls: Vec<Value> = Vec::new();
        if let Some(raw_items) = raw_items {
            for kv in raw_items {
                let Some(name) = kv.get("name").and_then(Value::as_str) else { continue };
                let value = kv.get("value").and_then(Value::as_str).unwrap_or("");
                ls.push(json!({ "name": name, "value": value }));
            }
        }
        if !ls.is_empty() {
            map.insert(origin.to_string(), json!({ "origin": origin, "localStorage": ls }));
        }
    }
    map
}

/// 把账号 storage_state 中的 localStorage 注入到子 WebView 的文档开头，
/// 让视频号等依赖 localStorage 的平台在打开页面时即处于登录态。
fn local_storage_init_script(state: &Value) -> Option<String> {
    let origins = origin_map(state);
    if origins.is_empty() {
        return None;
    }
    let mut map = Map::new();
    for (origin, item) in origins {
        if !(origin.starts_with("http://") || origin.starts_with("https://")) {
            continue;
        }
        let mut kv = Map::new();
        if let Some(items) = item.get("localStorage").and_then(Value::as_array) {
            for kv_item in items {
                let name = kv_item.get("name").and_then(Value::as_str).unwrap_or("");
                let value = kv_item.get("value").and_then(Value::as_str).unwrap_or("");
                if !name.is_empty() {
                    kv.insert(name.to_string(), Value::String(value.to_string()));
                }
            }
        }
        if !kv.is_empty() {
            map.insert(origin, Value::Object(kv));
        }
    }
    if map.is_empty() {
        return None;
    }
    let map_json = serde_json::to_string(&Value::Object(map)).ok()?;
    Some(format!(
        "(function(){{try{{var m={map_json};var o=String(location.origin||'');if(m&&Object.prototype.hasOwnProperty.call(m,o)){{var d=m[o];for(var k in d){{try{{if(window.localStorage.getItem(k)===null)window.localStorage.setItem(k,d[k]);}}catch(e){{}}}}}}}}catch(e){{}}}})();"
    ))
}

fn eval_bool_script(webview: &Webview, script: &str, timeout: Duration) -> Option<bool> {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    webview
        .eval_with_callback(script.to_string(), move |result| {
            let _ = tx.send(result);
        })
        .ok()?;
    let raw = rx.recv_timeout(timeout).ok()?;
    serde_json::from_str::<Value>(&raw).ok()?.as_bool()
}

/// 平台登录页/登录弹层 DOM 标记（防止旧 Cookie 仍存在但服务端已失效时误判为已登录）。
fn probe_login_prompt(webview: &Webview, platform: &str) -> bool {
    // 视频号登录页有「登录视频号助手 / 微信快捷登录」面板；已登录的 /platform 页面里
    // 可能残留隐藏或离屏的二维码节点（.qrcode-wrap / img.qrcode），用通用二维码选择器
    // 容易误判成未登录导致登录成功却永不保存登录态。这里以登录页独有可见文案 + 登录容器为准。
    if platform == "tencent" {
        let script = r#"(() => { try {
            const visible = (el) => { const r = el.getBoundingClientRect(); if (r.width <= 0 || r.height <= 0) return false; const cs = getComputedStyle(el); return cs.display !== 'none' && cs.visibility !== 'hidden' && parseFloat(cs.opacity || '1') > 0.05; };
            const text = (document.body && document.body.innerText) || '';
            for (const hint of ['登录视频号助手', '微信快捷登录', '使用其他头像、昵称或账号', '请使用微信扫码登录']) { if (text.includes(hint)) return true; }
            for (const el of document.querySelectorAll('.login-view, .login-qrcode-wrap, iframe[src*="open.weixin.qq.com/connect/qrconnect"], iframe[src*="qrconnect"]')) { if (visible(el)) return true; }
            return false;
        } catch (e) { return false; } })()"#;
        return eval_bool_script(webview, script, Duration::from_millis(700)).unwrap_or(false);
    }
    let selector = match platform {
        "douyin" => "#douyin_login_comp_scan_title, #douyin_login_comp_mobile_title",
        "kuaishou" => "main#login-form, a.login, .platform-switch-tips",
        _ => return false,
    };
    let selector_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".into());
    // 仅把“可见”的登录提示元素视为未登录：已登录页面 DOM 里可能仍保留隐藏的登录弹层
    let script = format!(
        "(() => {{ try {{ const sels = {selector_json}.split(',').map(s => s.trim()).filter(Boolean); for (const s of sels) {{ for (const el of document.querySelectorAll(s)) {{ const r = el.getBoundingClientRect(); if (r.width > 0 && r.height > 0) {{ const cs = getComputedStyle(el); if (cs.display !== 'none' && cs.visibility !== 'hidden' && parseFloat(cs.opacity || '1') > 0.05) return true; }} }} }} return false; }} catch (e) {{ return false; }} }})()"
    );
    eval_bool_script(webview, &script, Duration::from_millis(700)).unwrap_or(false)
}

fn eval_page_meta(webview: &Webview) -> Option<Value> {
    const SCRIPT: &str = r#"(() => {
      try {
        const ls = {};
        try {
          for (let i = 0; i < localStorage.length; i++) {
            const k = localStorage.key(i);
            if (k !== null) ls[k] = String(localStorage.getItem(k) ?? '');
          }
        } catch (e) {}
        return {
          origin: String(location.origin || ''),
          url: String(location.href || ''),
          title: String(document.title || ''),
          localStorage: ls,
        };
      } catch (e) {
        return { origin: '', url: '', title: '', localStorage: {} };
      }
    })()"#;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    // 该函数只在 async command 的 worker 线程里调用，不会阻塞主线程；
    // JS 回调在主线程执行后通过 channel 返回。
    webview
        .eval_with_callback(SCRIPT, move |result| {
            let _ = tx.send(result);
        })
        .ok()?;
    let raw = rx.recv_timeout(Duration::from_millis(900)).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

/// 读取子 WebView 当前 Cookie 与当前站点 localStorage，合并进 Playwright storage_state。
fn capture_storage_state(webview: &Webview, _platform: &str, previous: &Value) -> Option<Value> {
    let cookies = read_stored_cookies(webview)?;
    let cookie_values: Vec<Value> = cookies.iter().map(stored_cookie_to_json).collect();
    if cookie_values.is_empty() {
        return None;
    }
    if std::env::var("VIDEO_PUBLISHER_DEBUG_EMBEDDED").ok().as_deref() == Some("1") {
        let dotted = cookies.iter().filter(|c| c.domain.starts_with('.')).count();
        eprintln!(
            "[embedded] captured cookies={} dottedDomains={} sample={:?}",
            cookies.len(),
            dotted,
            cookies.iter().take(4).map(|c| (c.name.as_str(), c.domain.as_str())).collect::<Vec<_>>()
        );
    }
    let mut origins = origin_map(previous);
    if let Some(meta) = eval_page_meta(webview) {
        let origin = meta.get("origin").and_then(Value::as_str).unwrap_or("");
        if origin.starts_with("http://") || origin.starts_with("https://") {
            if let Some(ls) = meta.get("localStorage").and_then(Value::as_object) {
                let items: Vec<Value> = ls
                    .iter()
                    .map(|(k, v)| json!({ "name": k, "value": v.as_str().unwrap_or("") }))
                    .collect();
                if !items.is_empty() {
                    origins.insert(origin.to_string(), json!({ "origin": origin, "localStorage": items }));
                }
            }
        }
    }
    Some(json!({
        "cookies": cookie_values,
        "origins": origins.into_values().collect::<Vec<_>>(),
    }))
}

fn persist_state(
    core: &Arc<Core>,
    account_id: &str,
    platform: &str,
    account_name: &str,
    is_new: bool,
    state_json: &Value,
) -> AppResult<()> {
    let bytes = serde_json::to_vec_pretty(state_json)
        .map_err(|e| AppError::Msg(format!("序列化登录态失败：{e}")))?;
    let blob = crypto::encrypt(&core.master_key, &bytes)?;
    let conn = core.db.lock().unwrap();
    if is_new {
        let cookie_file = relative_cookie_name(platform, account_name);
        db::upsert_account(
            &conn,
            account_id,
            platform,
            account_name,
            account_name,
            &cookie_file,
            &blob,
        )?;
    } else {
        let account = db::get_account(&conn, account_id)?
            .ok_or_else(|| AppError::Msg(format!("账号不存在：{account_id}")))?;
        let cookie_file = account
            .cookie_file
            .unwrap_or_else(|| relative_cookie_name(platform, &account.account_name));
        db::update_cookie_blob(&conn, account_id, &cookie_file, &blob)?;
        db::set_account_status(&conn, account_id, "valid", Some(&db::now_iso()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// WebView 生命周期
// ---------------------------------------------------------------------------

/// 读取主 WKWebView 内容区相对原生视图左上角的安全区偏移（macOS 标准标题栏下通常 top=32）。
///
/// 前端 `getBoundingClientRect()` 的 (0,0) 对应主 WebView 的**可见内容区**左上角；而
/// `Window::add_child` / `Webview::set_bounds` 的坐标是相对窗口 contentView 原生左上角。
/// 主 WKWebView 覆盖了标题栏区域（safeAreaInsets.top ≈ 32），不补偿该偏移会让子 WebView
/// 向上溢出并盖住浏览器工具栏。必须在 async command 线程调用，避免阻塞主线程导致回调死锁。
fn query_main_content_insets(app: &AppHandle) -> Option<(f64, f64)> {
    #[cfg(target_os = "macos")]
    {
        let main = app.get_webview("main")?;
        let (tx, rx) = std::sync::mpsc::channel::<(f64, f64)>();
        main.with_webview(move |pw| unsafe {
            let view = &*(pw.inner() as *const objc2_app_kit::NSView);
            let insets = view.safeAreaInsets();
            let _ = tx.send((insets.left.max(0.0), insets.top.max(0.0)));
        })
        .ok()?;
        rx.recv_timeout(Duration::from_millis(1200)).ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Some((0.0, 0.0))
    }
}

fn close_label(app: &AppHandle, label: &str) {
    if let Some(wv) = app.get_webview(label) {
        let _ = wv.close();
    }
}

fn close_current(app: &AppHandle, state: &EmbeddedState) {
    let label = {
        let mut inner = state.inner.lock().unwrap();
        inner.session.take().map(|s| s.label)
    };
    if let Some(label) = label {
        close_label(app, &label);
    }
}

/// 切换账号 / 关闭页面前，把当前已登录会话的最新 Cookie 静默同步回数据库。
async fn sync_session_silently(app: &AppHandle, core: &Arc<Core>, state: &EmbeddedState) {
    let info = {
        let inner = state.inner.lock().unwrap();
        inner.session.as_ref().and_then(|s| {
            if s.logged_in && s.cookies_synced && !s.pending_login {
                Some((
                    s.label.clone(),
                    s.platform.clone(),
                    s.account_id.clone(),
                    s.account_name.clone(),
                    s.previous_state.clone(),
                ))
            } else {
                None
            }
        })
    };
    let Some((label, platform, account_id, account_name, previous)) = info else {
        return;
    };
    let Some(webview) = app.get_webview(&label) else {
        return;
    };
    let Some(new_state) = capture_storage_state(&webview, &platform, &previous) else {
        return;
    };
    if new_state == previous {
        return;
    }
    if persist_state(core, &account_id, &platform, &account_name, false, &new_state).is_ok() {
        let mut inner = state.inner.lock().unwrap();
        if let Some(sess) = inner.session.as_mut() {
            if sess.label == label {
                sess.previous_state = new_state;
            }
        }
    }
}

/// 打开（或切换）账号矩阵右侧的内嵌浏览器页面。
pub async fn open(
    app: &AppHandle,
    core: &Arc<Core>,
    state: &EmbeddedState,
    platform: &str,
    account_id: Option<String>,
    fresh_login: bool,
    bounds: EmbeddedBounds,
) -> AppResult<EmbeddedStatus> {
    if !is_valid_platform(platform) {
        return Err(AppError::Msg(format!("不支持的平台：{platform}")));
    }
    let bounds = clean_bounds(bounds);
    if bounds.width < 40.0 || bounds.height < 40.0 {
        return Err(AppError::Msg("内嵌浏览器区域尚未就绪，请稍后重试".into()));
    }
    let debug = std::env::var("VIDEO_PUBLISHER_DEBUG_EMBEDDED").ok().as_deref() == Some("1");

    // 如果当前已打开某账号的内嵌页：先隐藏避免切换时遮挡前端，再同步最新登录态并关闭
    let old_view_label = {
        let inner = state.inner.lock().unwrap();
        inner.session.as_ref().map(|s| s.label.clone())
    };
    if let Some(label) = old_view_label {
        if let Some(wv) = app.get_webview(&label) {
            let _ = wv.hide();
        }
    }
    sync_session_silently(app, core, state).await;

    let account_id_clean = account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let requested_pending = fresh_login || account_id_clean.is_none();

    // 每个平台只保留一个账号：无账号的扫码请求会先查平台是否已有账号；
    // 已存在时复用该账号（重新登录只刷新其登录态），不再新建第二个账号。
    let target_account_id = if requested_pending {
        let existing = {
            let conn = core.db.lock().unwrap();
            db::list_accounts(&conn)?
                .into_iter()
                .find(|a| a.platform == platform)
                .map(|a| a.id)
        };
        existing
    } else {
        account_id_clean
    };
    let pending = requested_pending && target_account_id.is_none();

    let (account_id, account_name, previous_state, existing_status) = if pending {
        let simple = uuid::Uuid::new_v4().simple().to_string();
        let id = format!("acc_{}", &simple[..10]);
        let name = format!("{platform}_{}", &simple[..8]);
        (id, name, empty_state(), String::new())
    } else {
        let id = target_account_id
            .ok_or_else(|| AppError::Msg("账号不存在或已被删除，请刷新账号列表".into()))?;
        let (account, blob) = {
            let conn = core.db.lock().unwrap();
            db::get_account_with_blob(&conn, &id)?
                .ok_or_else(|| AppError::Msg("账号不存在或已被删除，请刷新账号列表".into()))?
        };
        if account.platform != platform {
            return Err(AppError::Msg("账号与平台不匹配".into()));
        }
        let state_value = match blob {
            Some(blob) => {
                let plain = crypto::decrypt(&core.master_key, &blob)?;
                serde_json::from_slice::<Value>(&plain)
                    .ok()
                    .filter(|v| v.get("cookies").and_then(Value::as_array).is_some())
                    .unwrap_or_else(empty_state)
            }
            None => empty_state(),
        };
        (account.id, account.account_name, state_value, account.status)
    };

    let target = if pending || fresh_login {
        login_url(platform).to_string()
    } else {
        target_url_for_existing(platform, &previous_state, &existing_status)
    };

    // 关闭旧子 WebView，使用新 label 创建（避免同 label 关闭/重建竞态）
    let (old_label, seq) = {
        let mut inner = state.inner.lock().unwrap();
        inner.seq += 1;
        (inner.session.take().map(|s| s.label), inner.seq)
    };
    if let Some(label) = old_label {
        close_label(app, &label);
    }

    let window = app
        .get_window("main")
        .ok_or_else(|| AppError::Msg("主窗口不存在".into()))?;
    let label = format!("embedded-{seq}");
    let init_script = local_storage_init_script(&previous_state);
    // 子 WebView 坐标相对窗口 contentView；CSS 坐标相对主 WebView 可见内容区，需要加安全区偏移
    let (inset_x, inset_y) = query_main_content_insets(app).unwrap_or((0.0, 0.0));
    {
        let mut inner = state.inner.lock().unwrap();
        inner.content_inset = (inset_x, inset_y);
    }
    let native_x = bounds.x + inset_x;
    let native_y = bounds.y + inset_y;

    let state_for_title = state.clone();
    let title_label = label.clone();
    let nav_app = app.clone();
    let nav_label = label.clone();
    let profile = profile_id(platform, &account_id);

    let mut builder = WebviewBuilder::new(
        label.clone(),
        WebviewUrl::External("about:blank".parse().map_err(|e| AppError::Msg(format!("初始地址无效：{e}")))?),
    )
    .profile_identifier(profile)
    .accept_first_mouse(true)
    .on_navigation(|url| {
        matches!(url.scheme(), "http" | "https" | "about" | "blob" | "data")
    })
    .on_new_window(move |url, _features| {
        // 平台登录/跳转可能使用 window.open / target=_blank：在同一内嵌 WebView 中打开
        if let Some(wv) = nav_app.get_webview(&nav_label) {
            let _ = wv.navigate(url);
        }
        NewWindowResponse::Deny
    })
    .on_download(|_, _| false)
    .on_document_title_changed(move |_wv, title| {
        if let Ok(mut inner) = state_for_title.inner.lock() {
            if let Some(sess) = inner.session.as_mut() {
                if sess.label == title_label {
                    sess.title = title;
                }
            }
        }
    });
    if let Some(script) = init_script {
        builder = builder.initialization_script(script);
    }

    let webview = window
        .add_child(
            builder,
            LogicalPosition::new(native_x, native_y),
            LogicalSize::new(bounds.width, bounds.height),
        )
        .map_err(|e| AppError::Msg(format!("创建内嵌浏览器失败：{e}")))?;

    // 注入数据库里保存的登录态：在 macOS 上直接写 WKHTTPCookieStore（保留 Domain 前导点），
    // 等待全部写入完成后再导航，确保首次请求就携带登录 Cookie。
    let stored_cookies = cookies_from_state(&previous_state);
    if debug {
        let dotted = stored_cookies.iter().filter(|c| c.domain.starts_with('.')).count();
        eprintln!(
            "[embedded] inject cookies={} dottedDomains={} sample={:?}",
            stored_cookies.len(),
            dotted,
            stored_cookies.iter().take(4).map(|c| (c.name.as_str(), c.domain.as_str())).collect::<Vec<_>>()
        );
    }
    if let Err(e) = inject_cookies(&webview, &stored_cookies) {
        let _ = webview.close();
        return Err(e);
    }
    let target_url = Url::parse(&target).map_err(|e| AppError::Msg(format!("平台地址无效：{e}")))?;
    if let Err(e) = webview.navigate(target_url) {
        let _ = webview.close();
        return Err(AppError::Msg(format!("打开平台页面失败：{e}")));
    }

    if debug {
        eprintln!(
            "[embedded] open platform={platform} pending={pending} account={account_id} target={target} css_bounds=({:.0},{:.0},{:.0},{:.0}) safe_inset=({:.0},{:.0}) native_bounds=({:.0},{:.0},{:.0},{:.0})",
            bounds.x, bounds.y, bounds.width, bounds.height, inset_x, inset_y, native_x, native_y, bounds.width, bounds.height
        );
    }
    let session = Session {
        label,
        platform: platform.to_string(),
        account_id: account_id.clone(),
        account_name,
        pending_login: pending,
        logged_in: false,
        saw_logged_out: false,
        cookies_synced: false,
        login_streak: 0,
        just_saved: false,
        title: String::new(),
        last_error: None,
        previous_state,
        post_login_nav_at: None,
    };
    {
        let mut inner = state.inner.lock().unwrap();
        inner.session = Some(session);
    }

    Ok(EmbeddedStatus {
        active: true,
        platform: platform.to_string(),
        account_id,
        pending_login: pending,
        logged_in: false,
        url: target,
        title: String::new(),
        saved_now: false,
        message: "正在加载平台页面…".into(),
    })
}

/// 更新内嵌 WebView 在窗口内的位置与尺寸（CSS 像素 / 逻辑坐标，自动补偿主内容区安全区偏移）。
pub async fn set_bounds(app: &AppHandle, state: &EmbeddedState, bounds: EmbeddedBounds) -> AppResult<()> {
    let bounds = clean_bounds(bounds);
    if bounds.width < 20.0 || bounds.height < 20.0 {
        return Ok(());
    }
    let (label, cached_inset) = {
        let inner = state.inner.lock().unwrap();
        (
            inner.session.as_ref().map(|s| s.label.clone()),
            inner.content_inset,
        )
    };
    let Some(label) = label else {
        return Ok(());
    };
    let Some(webview) = app.get_webview(&label) else {
        return Ok(());
    };
    let (inset_x, inset_y) = query_main_content_insets(app).unwrap_or(cached_inset);
    webview
        .set_bounds(Rect {
            position: LogicalPosition::new(bounds.x + inset_x, bounds.y + inset_y).into(),
            size: LogicalSize::new(bounds.width, bounds.height).into(),
        })
        .map_err(|e| AppError::Msg(format!("更新内嵌浏览器位置失败：{e}")))
}

/// 浏览器导航操作：back / forward / reload / home / login。
pub fn action(app: &AppHandle, state: &EmbeddedState, action: &str) -> AppResult<()> {
    let (label, platform) = {
        let inner = state.inner.lock().unwrap();
        let Some(sess) = inner.session.as_ref() else {
            return Err(AppError::Msg("当前没有打开的内嵌浏览器".into()));
        };
        (sess.label.clone(), sess.platform.clone())
    };
    let Some(webview) = app.get_webview(&label) else {
        return Err(AppError::Msg("内嵌浏览器已关闭".into()));
    };
    let result: AppResult<()> = match action {
        "back" => webview.eval("window.history.back()").map_err(to_app_err),
        "forward" => webview.eval("window.history.forward()").map_err(to_app_err),
        "reload" => webview.reload().map_err(to_app_err),
        "home" => {
            let url = Url::parse(entry_url(&platform))
                .map_err(|e| AppError::Msg(format!("平台地址无效：{e}")))?;
            webview.navigate(url).map_err(to_app_err)
        }
        "login" => {
            let url = Url::parse(login_url(&platform))
                .map_err(|e| AppError::Msg(format!("登录地址无效：{e}")))?;
            webview.navigate(url).map_err(to_app_err)
        }
        other => return Err(AppError::Msg(format!("未知浏览器操作：{other}"))),
    };
    result
}

fn to_app_err(e: impl std::fmt::Display) -> AppError {
    AppError::Msg(format!("浏览器操作失败：{e}"))
}

/// 读取状态并做登录态同步；前端在账号矩阵页面可见时定时轮询。
pub async fn status(app: &AppHandle, core: &Arc<Core>, state: &EmbeddedState) -> AppResult<EmbeddedStatus> {
    let (label, platform) = {
        let inner = state.inner.lock().unwrap();
        let Some(sess) = inner.session.as_ref() else {
            return Ok(EmbeddedStatus::default());
        };
        (sess.label.clone(), sess.platform.clone())
    };
    let Some(webview) = app.get_webview(&label) else {
        let mut inner = state.inner.lock().unwrap();
        if inner.session.as_ref().map(|s| s.label == label).unwrap_or(false) {
            inner.session = None;
        }
        return Ok(EmbeddedStatus::default());
    };

    let url = webview.url().map(|u| u.to_string()).unwrap_or_default();
    let cookies = webview.cookies().unwrap_or_default();
    let raw_logged_in = is_logged_in(&platform, &url, &cookies) && !probe_login_prompt(&webview, &platform);
    let url_loaded = url.starts_with("http://") || url.starts_with("https://");

    // 1) 根据登录态决定是否需要把 Cookies/localStorage 同步入库
    let (logged_in, need_save, is_pending, account_id, account_name, previous_state, toast_if_saved) = {
        let mut inner = state.inner.lock().unwrap();
        let Some(sess) = inner.session.as_mut() else {
            return Ok(EmbeddedStatus::default());
        };
        if sess.label != label {
            return Ok(EmbeddedStatus::default());
        }
        if raw_logged_in {
            sess.login_streak = sess.login_streak.saturating_add(1);
        } else {
            sess.login_streak = 0;
        }
        // 至少连续两轮命中才确认登录，避免页面重定向/首屏未渲染时误判；
        // 新扫码账号还必须先看到过平台登录页，避免重定向瞬间被误判为已登录而提前入库
        let logged_in = raw_logged_in
            && (sess.login_streak >= 2 || sess.logged_in)
            && (!sess.pending_login || sess.saw_logged_out);
        // 只有原始判定就是未登录（而不是等待确认的过渡轮）才标记“看到过登录页”
        if !raw_logged_in && url_loaded {
            sess.saw_logged_out = true;
        }
        let mut need_save = false;
        let mut toast = false;
        if logged_in {
            if sess.pending_login || !sess.cookies_synced {
                need_save = true;
                // 首次打开已登录账号是静默同步（不弹提示）；新扫码或失效后重新登录才提示
                toast = sess.pending_login || sess.saw_logged_out;
            }
            sess.logged_in = true;
        } else {
            sess.logged_in = false;
            sess.cookies_synced = false;
        }
        (
            logged_in,
            need_save,
            sess.pending_login,
            sess.account_id.clone(),
            sess.account_name.clone(),
            sess.previous_state.clone(),
            toast,
        )
    };

    let mut saved_with_relogin = false;
    if need_save {
        let captured = capture_storage_state(&webview, &platform, &previous_state);
        match captured {
            Some(new_state) => match persist_state(
                core,
                &account_id,
                &platform,
                &account_name,
                is_pending,
                &new_state,
            ) {
                Ok(()) => {
                    saved_with_relogin = toast_if_saved;
                    let mut inner = state.inner.lock().unwrap();
                    if let Some(sess) = inner.session.as_mut() {
                        if sess.label == label {
                            sess.pending_login = false;
                            sess.cookies_synced = true;
                            sess.just_saved = toast_if_saved;
                            sess.previous_state = new_state;
                            sess.saw_logged_out = false;
                            sess.last_error = None;
                            sess.post_login_nav_at = Some(Instant::now() + Duration::from_millis(1400));
                        }
                    }
                }
                Err(e) => {
                    let mut inner = state.inner.lock().unwrap();
                    if let Some(sess) = inner.session.as_mut() {
                        if sess.label == label {
                            sess.last_error = Some(format!("登录成功但保存登录态失败：{e}"));
                        }
                    }
                }
            },
            None => {
                let mut inner = state.inner.lock().unwrap();
                if let Some(sess) = inner.session.as_mut() {
                    if sess.label == label {
                        sess.last_error = Some("正在读取登录态，稍后自动重试…".into());
                    }
                }
            }
        }
    }

    // 2) 新扫码/重新登录成功后，清理旧的 Chromium 持久化档案，确保 worker 下次发布时
    //    从最新登录态种子重新建立上下文（避免旧 profile 中过期 Cookie 阻挡新登录态导入）。
    if saved_with_relogin {
        let profile_dir = core
            .data_dir
            .join("browser_profiles")
            .join(format!("{platform}_{account_id}"));
        let _ = std::fs::remove_dir_all(profile_dir);
    }

    // 3) 新扫码/重新登录成功后，短暂等待平台自身跳转结束，再把页面带到作品管理页
    let nav_target = {
        let mut inner = state.inner.lock().unwrap();
        if let Some(sess) = inner.session.as_mut() {
            if sess.label == label {
                match sess.post_login_nav_at {
                    Some(at) if Instant::now() >= at => {
                        sess.post_login_nav_at = None;
                        if logged_in && !sess.pending_login {
                            post_login_manage_target(&platform).and_then(|(target, marker)| {
                                if url.contains(marker) {
                                    None
                                } else {
                                    Some(target.to_string())
                                }
                            })
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(target) = nav_target {
        if let Ok(u) = Url::parse(&target) {
            let _ = webview.navigate(u);
        }
    }

    // 4) 生成对前端的状态快照；just_saved 只返回一次
    let inner = state.inner.lock().unwrap();
    let Some(sess) = inner.session.as_ref() else {
        return Ok(EmbeddedStatus::default());
    };
    if sess.label != label {
        return Ok(EmbeddedStatus::default());
    }
    let saved_now = sess.just_saved;
    let message = if let Some(err) = &sess.last_error {
        err.clone()
    } else if saved_now {
        "登录成功，登录态已保存".into()
    } else if sess.pending_login {
        "等待扫码登录…".into()
    } else if sess.logged_in {
        "已登录".into()
    } else {
        "请在页面扫码登录".into()
    };
    let status = EmbeddedStatus {
        active: true,
        platform: sess.platform.clone(),
        account_id: sess.account_id.clone(),
        pending_login: sess.pending_login,
        logged_in: sess.logged_in,
        url,
        title: sess.title.clone(),
        saved_now,
        message,
    };
    drop(inner);
    if saved_now {
        let mut inner = state.inner.lock().unwrap();
        if let Some(sess) = inner.session.as_mut() {
            if sess.label == label {
                sess.just_saved = false;
            }
        }
    }
    if std::env::var("VIDEO_PUBLISHER_DEBUG_EMBEDDED").ok().as_deref() == Some("1") {
        eprintln!(
            "[embedded] status pending={} loggedIn={} savedNow={} url={} title={}",
            status.pending_login, status.logged_in, status.saved_now, status.url, status.title
        );
    }
    Ok(status)
}

/// 关闭内嵌浏览器；关闭前静默同步一次最新登录态。
pub async fn close(app: &AppHandle, core: &Arc<Core>, state: &EmbeddedState) -> AppResult<()> {
    let label = {
        let inner = state.inner.lock().unwrap();
        inner.session.as_ref().map(|s| s.label.clone())
    };
    if let Some(label) = &label {
        if let Some(wv) = app.get_webview(label) {
            // 离开账号矩阵时先隐藏子 WebView，避免同步/关闭期间悬浮遮挡其他页面
            let _ = wv.hide();
        }
    }
    sync_session_silently(app, core, state).await;
    close_current(app, state);
    Ok(())
}

/// 删除账号时若内嵌浏览器正打开该账号，先关闭它。
pub fn close_if_account(app: &AppHandle, state: &EmbeddedState, account_id: &str) {
    let should_close = {
        let inner = state.inner.lock().unwrap();
        inner
            .session
            .as_ref()
            .map(|s| s.account_id == account_id)
            .unwrap_or(false)
    };
    if should_close {
        close_current(app, state);
    }
}

/// 删除账号时同时清理其 WKWebsiteDataStore（macOS 14+ / Windows 生效；其余平台忽略）。
pub async fn remove_profile(app: &AppHandle, platform: &str, account_id: &str) {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        let id = profile_id(platform, account_id);
        let _ = app.remove_profile(id).await;
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (app, platform, account_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, value: &str) -> Cookie<'static> {
        Cookie::build((name.to_string(), value.to_string()))
            .domain(".example.com")
            .path("/")
            .build()
    }

    #[test]
    fn profile_ids_are_stable_and_isolated() {
        let a = profile_id("douyin", "acc_1");
        let b = profile_id("douyin", "acc_1");
        let c = profile_id("douyin", "acc_2");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a[6] & 0xf0, 0x40);
        assert_eq!(a[8] & 0xc0, 0x80);
    }

    #[test]
    fn login_detection_by_platform() {
        let dy_guest = vec![cookie("passport_csrf_token", "x"), cookie("ttwid", "y")];
        assert!(!is_logged_in(
            "douyin",
            "https://creator.douyin.com/creator-micro/content/manage",
            &dy_guest
        ));
        let dy_authed = vec![cookie("sessionid", "abc")];
        assert!(is_logged_in(
            "douyin",
            "https://creator.douyin.com/creator-micro/content/manage",
            &dy_authed
        ));
        assert!(!is_logged_in("douyin", "about:blank", &dy_authed));

        let ks_guest = vec![cookie("kwssectoken", "x"), cookie("did", "y")];
        assert!(!is_logged_in(
            "kuaishou",
            "https://cp.kuaishou.com/article/manage/video?status=0",
            &ks_guest
        ));
        let ks_authed = vec![cookie("kuaishou.web.cp.api_st", "x")];
        assert!(is_logged_in(
            "kuaishou",
            "https://cp.kuaishou.com/article/manage/video?status=0",
            &ks_authed
        ));
        assert!(!is_logged_in(
            "kuaishou",
            "https://passport.kuaishou.com/pc/account/login/",
            &ks_authed
        ));

        let none: Vec<Cookie<'static>> = vec![];
        assert!(!is_logged_in("tencent", "https://channels.weixin.qq.com/login.html", &none));
        assert!(is_logged_in(
            "tencent",
            "https://channels.weixin.qq.com/platform/post/list",
            &none
        ));

        let wb_guest = vec![cookie("SUB", "visitor")];
        assert!(!is_logged_in(
            "weibo",
            "https://weibo.com/newlogin?tabtype=weibo",
            &wb_guest
        ));
        assert!(!is_logged_in(
            "weibo",
            "https://passport.weibo.com/sso/signin",
            &wb_guest
        ));
        assert!(is_logged_in("weibo", "https://weibo.com/", &wb_guest));
    }

    #[test]
    fn cookies_from_state_preserve_leading_dot_and_flags() {
        let state = json!({
            "cookies": [{
                "name": "sessionid", "value": "v", "domain": "channels.weixin.qq.com",
                "path": "/", "expires": 1900000000.0, "httpOnly": false,
                "secure": true, "sameSite": "None"
            }]
        });
        let stored = cookies_from_state(&state);
        assert_eq!(stored.len(), 1);
        assert!(!stored[0].http_only);
        assert!(stored[0].secure);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ns_cookie_http_only_only_when_true() {
        let base = StoredCookie {
            name: "sessionid".into(),
            value: "v".into(),
            domain: "channels.weixin.qq.com".into(),
            path: "/".into(),
            expires: 1900000000.0,
            http_only: false,
            secure: true,
            same_site: Some("None".into()),
        };
        let plain = unsafe { build_ns_cookie(&base) }.expect("cookie should build");
        assert!(!plain.isHTTPOnly(), "非 HttpOnly Cookie 不能被误标为 HttpOnly");
        assert!(plain.isSecure());
        assert_eq!(plain.name().to_string(), "sessionid");
        assert_eq!(plain.domain().to_string(), "channels.weixin.qq.com");
        let marked = StoredCookie { http_only: true, ..base };
        let hidden = unsafe { build_ns_cookie(&marked) }.expect("cookie should build");
        assert!(hidden.isHTTPOnly());
    }

    #[test]
    fn windows_cookie_domain_restores_leading_dot() {
        assert_eq!(restore_leading_dot_domain("douyin.com"), ".douyin.com");
        assert_eq!(restore_leading_dot_domain("creator.douyin.com"), ".creator.douyin.com");
        assert_eq!(restore_leading_dot_domain(".douyin.com"), ".douyin.com");
        assert_eq!(restore_leading_dot_domain("localhost"), "localhost");
        assert_eq!(restore_leading_dot_domain("127.0.0.1"), "127.0.0.1");
        assert_eq!(restore_leading_dot_domain("::1"), "::1");
    }

    #[test]
    fn storage_state_cookie_conversion_roundtrip() {
        let state = json!({
            "cookies": [
                {
                    "name": "sessionid",
                    "value": "secret",
                    "domain": ".douyin.com",
                    "path": "/",
                    "expires": 1900000000.0,
                    "httpOnly": true,
                    "secure": true,
                    "sameSite": "Lax"
                },
                {
                    "name": "legacy",
                    "value": "v",
                    "domain": "creator.douyin.com",
                    "path": "/x",
                    "expires": -1.0,
                    "httpOnly": false,
                    "secure": false,
                    "sameSite": "None"
                }
            ],
            "origins": [
                { "origin": "https://creator.douyin.com", "localStorage": [{ "name": "k", "value": "v" }] }
            ]
        });
        let stored = cookies_from_state(&state);
        assert_eq!(stored.len(), 2);
        // 原生 WKHTTPCookieStore 注入路径直接使用 StoredCookie，保留 Domain 前导点
        assert_eq!(stored[0].domain, ".douyin.com");
        assert_eq!(stored[0].name, "sessionid");
        assert_eq!(stored[0].value, "secret");
        assert!(stored[0].http_only && stored[0].secure);
        assert_eq!(stored[1].domain, "creator.douyin.com");
        assert!(stored[1].expires < 0.0);

        let back0 = stored_cookie_to_json(&stored[0]);
        assert_eq!(back0["name"], "sessionid");
        assert_eq!(back0["value"], "secret");
        assert_eq!(back0["domain"], ".douyin.com");
        assert_eq!(back0["httpOnly"], true);
        assert_eq!(back0["secure"], true);
        assert_eq!(back0["sameSite"], "Lax");
        // 非 Secure Cookie 的 SameSite=None 会被规范化为 Lax，避免 Chromium 拒绝导入
        let back1 = stored_cookie_to_json(&stored[1]);
        assert_eq!(back1["sameSite"], "Lax");

        let insecure_none = Cookie::build(("plain", "v"))
            .domain(".example.com")
            .path("/")
            .secure(false)
            .same_site(SameSite::None)
            .build();
        assert_eq!(tauri_cookie_to_json(&insecure_none).unwrap()["sameSite"], "Lax");
        let secure_none = Cookie::build(("sec", "v"))
            .domain(".example.com")
            .path("/")
            .secure(true)
            .same_site(SameSite::None)
            .build();
        assert_eq!(tauri_cookie_to_json(&secure_none).unwrap()["sameSite"], "None");

        let script = local_storage_init_script(&state).expect("init script");
        assert!(script.contains("https://creator.douyin.com"));
        assert!(script.contains("localStorage.setItem"));
    }

    #[test]
    fn existing_account_url_selection() {
        let empty = empty_state();
        assert_eq!(
            target_url_for_existing("douyin", &empty, "valid"),
            entry_url("douyin")
        );
        assert_eq!(
            target_url_for_existing("kuaishou", &empty, "valid"),
            login_url("kuaishou")
        );
        let ks_auth = json!({ "cookies": [{ "name": "passToken", "value": "tok" }], "origins": [] });
        assert_eq!(
            target_url_for_existing("kuaishou", &ks_auth, "valid"),
            entry_url("kuaishou")
        );
        assert_eq!(
            target_url_for_existing("weibo", &empty, "valid"),
            login_url("weibo")
        );
        let wb = json!({ "cookies": [{ "name": "SUB", "value": "_2A" }], "origins": [] });
        assert_eq!(
            target_url_for_existing("weibo", &wb, "valid"),
            entry_url("weibo")
        );
        assert_eq!(
            target_url_for_existing("weibo", &wb, "invalid"),
            login_url("weibo")
        );
    }
}
