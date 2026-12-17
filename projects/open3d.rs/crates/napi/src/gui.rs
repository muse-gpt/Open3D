//! 桌面工作台宿主：一个 WAE WebView 窗口、静态目录映射与 JSON IPC。
//!
//! 这一层只负责窗口、消息与错误传递：工程真相是主包交来的规范 JSON 文本，
//! 场景摘要、健康检查和视口渲染都转交 [`crate::doc`]，不在这里另写建模、
//! 蒙皮、拾取或渲染算法。工作台目前只读；写入相关消息显式回答不可用，而不是
//! 假装成功。

use std::cell::RefCell;
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};
use wae::webview::{IpcHandler, IpcOutcome, IpcSink, OpenOptions, WebViewHost};
use wae::Error;

/// 窗口会话：项目文本与身份在一次开窗期间保持不变。
struct GuiSession {
    session_id: String,
    project: String,
    build: Value,
}

static SESSION: OnceLock<Mutex<Option<GuiSession>>> = OnceLock::new();

thread_local! {
    static HOST: RefCell<Option<WebViewHost>> = const { RefCell::new(None) };
}

fn session() -> &'static Mutex<Option<GuiSession>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

/// 工作台 IPC 处理器：只把已验证的只读请求转给文档层。
pub struct GuiIpc;

impl IpcHandler for GuiIpc {
    fn on_ipc(&mut self, message: &str, _sink: &IpcSink) -> IpcOutcome {
        let request: Value = match serde_json::from_str(message) {
            Ok(value) => value,
            Err(error) => return IpcOutcome::ReplyToPage(error_reply(&Value::Null, "invalid_json", &error.to_string())),
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let kind = request.get("type").and_then(Value::as_str).unwrap_or_default();
        match kind {
            "close" => IpcOutcome::CloseWindow,
            "session.open" | "session.info" => IpcOutcome::ReplyToPage(reply_session(&request, &id)),
            "scene.list" => IpcOutcome::ReplyToPage(reply_scene(&request, &id)),
            "scene.check" => IpcOutcome::ReplyToPage(reply_check(&request, &id)),
            "view.render" => IpcOutcome::ReplyToPage(reply_render(&request, &id)),
            "project.save" => IpcOutcome::ReplyToPage(reply_save(&request, &id)),
            "edit.commit" | "edit.undo" | "edit.redo" | "view.pick" | "clip.sample" | "export.start" | "task.cancel" => {
                IpcOutcome::ReplyToPage(error_reply(&id, "read_only", &format!("`{kind}` is not available in the read-only workbench")))
            }
            other => IpcOutcome::ReplyToPage(error_reply(&id, "unknown_type", &format!("unknown message type `{other}`"))),
        }
    }
}

fn ok_reply(id: &Value, data: Value) -> String {
    json!({ "type": "reply", "id": id, "ok": true, "data": data }).to_string()
}

fn error_reply(id: &Value, code: &str, message: &str) -> String {
    json!({ "type": "reply", "id": id, "ok": false, "error": { "code": code, "message": message } }).to_string()
}

/// 核对会话与修订，返回当前项目文本与修订号。
fn require_session(request: &Value) -> Result<(String, u64, String), (String, String)> {
    let guard = session().lock().map_err(|_| ("state_poisoned".to_owned(), "workbench session is unavailable".to_owned()))?;
    let Some(state) = guard.as_ref()
    else {
        return Err(("gui_not_ready".to_owned(), "no project is loaded".to_owned()));
    };
    if let Some(id) = request.get("sessionId").and_then(Value::as_str)
        && id != state.session_id
    {
        return Err(("stale_session".to_owned(), format!("request names session `{id}`, current session is `{}`", state.session_id)));
    }
    let revision = document_revision(&state.project);
    let declared = request.get("baseRevision").or_else(|| request.get("revision")).and_then(Value::as_u64);
    if let Some(declared) = declared
        && declared != revision
    {
        return Err(("stale_revision".to_owned(), format!("project is at revision {revision}, request was for {declared}")));
    }
    Ok((state.project.clone(), revision, state.session_id.clone()))
}

fn document_revision(text: &str) -> u64 {
    serde_json::from_str::<Value>(text).ok().and_then(|document| document.get("revision").and_then(Value::as_u64)).unwrap_or(0)
}

fn summary_value(text: &str) -> Result<Value, String> {
    let raw = crate::doc::summary(text).map_err(|error| error.to_string())?;
    serde_json::from_str(&raw).map_err(|error| error.to_string())
}

fn reply_session(request: &Value, id: &Value) -> String {
    let (text, revision, session_id) = match require_session(request) {
        Ok(found) => found,
        Err((code, message)) => return error_reply(id, &code, &message),
    };
    let summary = match summary_value(&text) {
        Ok(summary) => summary,
        Err(message) => return error_reply(id, "invalid_document", &message),
    };
    let build = session().lock().ok().and_then(|state| state.as_ref().map(|state| state.build.clone())).unwrap_or(Value::Null);
    ok_reply(
        id,
        json!({
            "protocol": "open-3d.gui/v0",
            "sessionId": session_id,
            "revision": revision,
            "build": build,
            "capabilities": {
                "readOnly": true,
                "passes": ["clay", "wire", "normals", "depth", "objectId", "material", "bones", "weights"],
                "formats": ["obj", "glb"],
            },
            "summary": summary,
        }),
    )
}

fn reply_scene(request: &Value, id: &Value) -> String {
    let (text, revision, session_id) = match require_session(request) {
        Ok(found) => found,
        Err((code, message)) => return error_reply(id, &code, &message),
    };
    match summary_value(&text) {
        Ok(summary) => ok_reply(id, json!({ "sessionId": session_id, "revision": revision, "summary": summary })),
        Err(message) => error_reply(id, "invalid_document", &message),
    }
}

fn reply_check(request: &Value, id: &Value) -> String {
    let (text, revision, session_id) = match require_session(request) {
        Ok(found) => found,
        Err((code, message)) => return error_reply(id, &code, &message),
    };
    let payload = json!({
        "pose": request.get("pose").cloned(),
        "clip": request.get("clip").cloned(),
    });
    let raw = match crate::doc::check(&text, &payload.to_string()) {
        Ok(raw) => raw,
        Err(error) => return error_reply(id, "check_failed", &error.to_string()),
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(report) => ok_reply(id, json!({ "sessionId": session_id, "revision": revision, "report": report })),
        Err(error) => error_reply(id, "check_failed", &error.to_string()),
    }
}

fn reply_save(request: &Value, id: &Value) -> String {
    let (text, revision, session_id) = match require_session(request) {
        Ok(found) => found,
        Err((code, message)) => return error_reply(id, &code, &message),
    };
    ok_reply(id, json!({ "sessionId": session_id, "revision": revision, "text": text }))
}

fn reply_render(request: &Value, id: &Value) -> String {
    let (text, revision, session_id) = match require_session(request) {
        Ok(found) => found,
        Err((code, message)) => return error_reply(id, &code, &message),
    };
    // 只透传渲染器认识的字段，避免把 IPC 外壳交给文档层。
    let mut payload = serde_json::Map::new();
    for key in [
        "camera",
        "width",
        "height",
        "passes",
        "shade",
        "line",
        "lineWidth",
        "bones",
        "bone",
        "boneWidth",
        "weightJoint",
        "depthRange",
        "pose",
        "clip",
    ] {
        if let Some(value) = request.get(key)
            && !value.is_null()
        {
            payload.insert(key.to_owned(), value.clone());
        }
    }
    let raw = match crate::doc::render(&text, &Value::Object(payload).to_string()) {
        Ok(raw) => raw,
        Err(error) => return error_reply(id, "render_failed", &error.to_string()),
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(answer) => ok_reply(
            id,
            json!({
                "sessionId": session_id,
                "revision": revision,
                "viewId": request.get("viewId").cloned().unwrap_or(Value::Null),
                "requestId": request.get("requestId").cloned().unwrap_or(Value::Null),
                "frame": answer,
            }),
        ),
        Err(error) => error_reply(id, "render_failed", &error.to_string()),
    }
}

/// 打开工作台窗口；参数是一段 JSON 文本 `{ contentDir, title?, project, sessionId? }`。
///
/// 已经开着一扇窗口时回答 `{ opened: false, reason: "gui_already_open" }`，不会
/// 覆盖当前会话。项目文本先经文档层核对，坏文档在校验阶段就被拒绝。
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
    let project = options
        .get("project")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("invalid_input: gui options need a `project` document"))?;
    let title = options.get("title").and_then(Value::as_str).unwrap_or("Open3D Workbench").to_owned();
    let session_id = options.get("sessionId").and_then(Value::as_str).unwrap_or("session-1").to_owned();
    // 先核对文档：坏工程不会开出空窗口。
    let raw = crate::doc::summary(project).map_err(|error| Error::new(format!("invalid_input: project: {error}")))?;
    let summary: Value = serde_json::from_str(&raw).map_err(|error| Error::new(format!("invalid_input: project summary: {error}")))?;
    let build = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "sourceRev": env!("OPEN3D_SOURCE_REV"),
        "dirty": env!("OPEN3D_SOURCE_DIRTY") == "true",
        "geometryRev": env!("OPEN3D_GEOMETRY_REV"),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "revision": summary.get("revision").cloned().unwrap_or(Value::from(0)),
    });
    {
        let mut guard = session().lock().map_err(|_| Error::new("gui_state_poisoned: workbench session is unavailable"))?;
        *guard = Some(GuiSession { session_id: session_id.clone(), project: project.to_owned(), build });
    }
    let mut open_options = OpenOptions::from_content_dir(content_dir, &title);
    open_options.width = 1440;
    open_options.height = 900;
    match wae::webview::open(open_options, Box::new(GuiIpc)) {
        Ok(host) => {
            HOST.with(|slot| *slot.borrow_mut() = Some(host));
            Ok(json!({ "opened": true, "title": title, "sessionId": session_id }).to_string())
        }
        Err(error) => {
            if let Ok(mut guard) = session().lock() {
                *guard = None;
            }
            Err(Error::new(format!("gui_open_failed: {error}")))
        }
    }
}

/// 当前是否有一扇活着的窗口。
pub fn is_alive() -> bool {
    HOST.with(|slot| slot.borrow_mut().as_mut().is_some_and(|host| host.is_alive()))
}

/// 推进一批窗口消息；窗口已经消失时回答 `false`。
pub fn pump() -> bool {
    HOST.with(|slot| match slot.borrow_mut().as_mut() {
        Some(host) => host.pump(),
        None => false,
    })
}

/// 关闭窗口并释放会话。
pub fn close() {
    HOST.with(|slot| {
        if let Some(mut host) = slot.borrow_mut().take() {
            let _ = host.close();
        }
    });
    if let Ok(mut guard) = session().lock() {
        *guard = None;
    }
}
