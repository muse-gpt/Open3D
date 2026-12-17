//! 桌面工作台宿主：一个 WAE WebView 窗口、静态目录映射与 JSON IPC 中转。
//!
//! 这一层只负责窗口、消息队列与错误传递。页面的每条消息先入队，由主包在
//! `pumpEvents` 里取走并交给它持有的唯一 `Project` 会话处理，再把回复交回这里
//! 投递；所以工程状态、撤销栈与求值都留在主包，不在这里复制第二套。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};
use wae::Error;
use wae::webview::{IpcHandler, IpcOutcome, IpcSink, OpenOptions, WebViewHost};

/// 页面到主包的待处理请求队列；`pumpEvents` 由主包取走并逐条回复。
static INBOX: OnceLock<Mutex<VecDeque<Value>>> = OnceLock::new();

thread_local! {
    static HOST: RefCell<Option<WebViewHost>> = const { RefCell::new(None) };
}

fn inbox() -> &'static Mutex<VecDeque<Value>> {
    INBOX.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// 工作台 IPC 处理器：只把页面消息排进队列，真正处理在主包会话里。
pub struct GuiIpc;

impl IpcHandler for GuiIpc {
    fn on_ipc(&mut self, message: &str, _sink: &IpcSink) -> IpcOutcome {
        let request: Value = match serde_json::from_str(message) {
            Ok(value) => value,
            Err(error) => {
                // 连 JSON 都不是的消息没有 id，只能直接拒掉。
                let _ = reply(&json!({
                    "type": "reply",
                    "id": Value::Null,
                    "ok": false,
                    "error": { "code": "invalid_json", "message": error.to_string() },
                })
                .to_string());
                return IpcOutcome::Ignored;
            }
        };
        if request.get("type").and_then(Value::as_str) == Some("close") {
            return IpcOutcome::CloseWindow;
        }
        if let Ok(mut queue) = inbox().lock() {
            queue.push_back(request);
        }
        IpcOutcome::Ignored
    }
}

fn reply(json: &str) -> Result<(), Error> {
    HOST.with(|slot| match slot.borrow().as_ref() {
        Some(host) => host.post_message(json).map_err(|error| Error::new(format!("gui_post_failed: {error}"))),
        None => Ok(()),
    })
}

/// 打开工作台窗口；参数是 JSON 文本 `{ contentDir, title?, sessionId? }`。
///
/// 已经开着一扇窗口时回答 `{ opened: false, reason: "gui_already_open" }`，不会
/// 覆盖当前会话。项目先由主包的 `Project` 打开与校验，这里不持有工程状态。
pub fn open(options_json: &str) -> Result<String, Error> {
    if is_alive() {
        return Ok(json!({ "opened": false, "reason": "gui_already_open" }).to_string());
    }
    let options: Value =
        serde_json::from_str(options_json).map_err(|error| Error::new(format!("invalid_input: gui options: {error}")))?;
    let content_dir = options
        .get("contentDir")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("invalid_input: gui options need a `contentDir`"))?;
    let title = options.get("title").and_then(Value::as_str).unwrap_or("Open3D Workbench").to_owned();
    let session_id = options.get("sessionId").and_then(Value::as_str).unwrap_or("session-1").to_owned();
    if let Ok(mut queue) = inbox().lock() {
        queue.clear();
    }
    let mut open_options = OpenOptions::from_content_dir(content_dir, &title);
    open_options.width = 1440;
    open_options.height = 900;
    let host = wae::webview::open(open_options, Box::new(GuiIpc))
        .map_err(|error| Error::new(format!("gui_open_failed: {error}")))?;
    HOST.with(|slot| *slot.borrow_mut() = Some(host));
    Ok(json!({ "opened": true, "title": title, "sessionId": session_id }).to_string())
}

/// 当前是否有一扇活着的窗口。
pub fn is_alive() -> bool {
    HOST.with(|slot| slot.borrow_mut().as_mut().is_some_and(|host| host.is_alive()))
}

/// 推进一批窗口消息并返回待主包处理的请求 JSON 数组。
///
/// 窗口已经消失且没有剩余请求时返回 `None`，主包据此结束事件泵。
pub fn pump() -> Result<Option<String>, Error> {
    let alive = HOST.with(|slot| match slot.borrow_mut().as_mut() {
        Some(host) => host.pump(),
        None => false,
    });
    let requests: Vec<Value> = match inbox().lock() {
        Ok(mut queue) => queue.drain(..).collect(),
        Err(_) => Vec::new(),
    };
    if !alive && requests.is_empty() {
        return Ok(None);
    }
    Ok(Some(Value::Array(requests).to_string()))
}

/// 把主包处理完的回复投递给页面。
///
/// 参数必须是 JSON 对象文本；窗口已关闭时静默丢弃。
pub fn reply_message(message: &str) -> Result<(), Error> {
    reply(message)
}

/// 关闭窗口并清空队列。
pub fn close() {
    HOST.with(|slot| {
        if let Some(mut host) = slot.borrow_mut().take() {
            let _ = host.close();
        }
    });
    if let Ok(mut queue) = inbox().lock() {
        queue.clear();
    }
}
