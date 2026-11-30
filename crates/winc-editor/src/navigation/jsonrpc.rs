//! JSON-RPC 2.0 的传输层：与跳转定义、查找引用的外部程序（经项目设置 `navigation.commands`
//! 配置）通讯。
//!
//! 外部程序常驻，按工作区复用，用 LSP 风格的 `Content-Length` 分帧经标准输入输出交换 JSON-RPC
//! 消息（与语言服务器相同，外部实现可以直接复用现成的 JSON-RPC 库）。请求在调用线程上写出，
//! 应答由后台读线程解析；程序没启动、已退出或应答不来时返回 `None`，调用方回退到内置的启发式
//! 查找。
//!
//! 协议只用三个方法（参数和应答贴近 LSP，但不实现完整的 LSP）：
//!
//! - `initialize`：握手，进程启动后发出一次；
//! - `winc/definition`：转到定义；
//! - `winc/references`：查找引用。
//!
//! 参数（LSP 的 `TextDocumentPositionParams`，路径是 URI 的 `file://` 写法）：
//!
//! ```json
//! { "textDocument": { "uri": "file:///…/main.lua" },
//!   "position": { "line": 12, "character": 3 } }
//! ```
//!
//! 应答的 `result` 是位置或位置的数组（LSP 的 `Location`）：`{"uri": "…", "range": {"start":
//! {"line": 0, "character": 0}, …}}`。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use winc_config::Json;

/// 等待应答的最长时间。
///
/// 转到定义、查找引用都是用户发起的即时操作，等得比这更久不如回退到内置的启发式查找；外部
/// 程序第一次要扫描项目建索引时可能超过这个时间，那就这一次没有结果，下次再问。
pub const TIMEOUT: Duration = Duration::from_secs(3);

/// 从外部程序读到的对某个请求的应答。
struct Response {
    /// 应答对应的请求编号。
    id: i64,
    /// 结果；出错应答与 `result: null` 都算没有结果。
    result: Option<Json>,
}

/// 与外部程序的一条连接：子进程加后台读线程。
///
/// 克隆得到的是同一条连接。进程退出后连接保留，后续请求直接返回没有结果；是否重启由调用方
/// 决定（见 [`Server`]）。
#[derive(Clone)]
pub struct Connection {
    shared: std::sync::Arc<Shared>,
}

struct Shared {
    /// 写请求的通道；关闭（丢弃句柄，外部程序读到文件尾）后为 `None`。
    stdin: Mutex<Option<Box<dyn Write + Send>>>,
    /// 下一条请求的编号。
    next_id: AtomicI64,
    /// 各请求的应答；调用方按编号取走自己的。
    responses: Mutex<Vec<Response>>,
    /// 读线程已结束（进程退出或输出损坏），后续请求不必再等。
    closed: AtomicBool,
    /// 子进程；读线程结束时取走并回收。
    child: Mutex<Option<Child>>,
}

impl Connection {
    /// 运行 `command` 建立连接：发出 `initialize` 握手并等待应答。
    ///
    /// 工作目录取 `root`，外部程序从这里查找项目。无法启动、握手失败时返回 `None`。
    pub fn start(command: &mut Command, root: &Path) -> Option<Connection> {
        command
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // 图形程序启动命令行工具时，Windows 默认会弹出控制台窗口；`CREATE_NO_WINDOW` 避免。
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(command, 0x0800_0000);
        let mut child = command.spawn().ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let shared = std::sync::Arc::new(Shared {
            stdin: Mutex::new(Some(Box::new(stdin))),
            next_id: AtomicI64::new(1),
            responses: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            child: Mutex::new(Some(child)),
        });
        let connection = Connection {
            shared: std::sync::Arc::clone(&shared),
        };
        thread::Builder::new()
            .name("winc-jsonrpc".into())
            .spawn(move || read_loop(stdout, shared))
            .ok()?;
        match call_with(
            &connection,
            "initialize",
            Json::Object(BTreeMap::new()),
            None,
        ) {
            Some(_) => Some(connection),
            None => {
                connection.shutdown();
                None
            }
        }
    }

    /// 发出请求 `method`（参数 `params`），等待应答，最多 [`TIMEOUT`]。
    ///
    /// 连接已断或应答不来时返回 `None`；等不回来的请求编号就此作废，迟到的应答被读线程丢弃。
    pub fn call(&self, method: &str, params: &Json) -> Option<Json> {
        call_with(self, method, params.clone(), Some(TIMEOUT))
    }

    /// 结束外部程序：关闭标准输入（多数程序由此退出）；还在时终止。
    pub fn shutdown(&self) {
        *self.shared.stdin.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(mut child) = self
            .shared
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.shared.closed.store(true, Ordering::Relaxed);
    }
}

/// [`Connection::call`] 的实现：写出请求，轮询共用的应答表直到编号 `id` 的应答到来，等满
/// `timeout` 为止（握手的 `timeout` 为 `None`，没有时限）。
///
/// 读线程把全部应答放进 `responses`；调用方按编号取走自己的。读线程结束（进程退出、输出
/// 损坏）时 `closed` 变为真，各调用方从等待中醒来。
fn call_with(
    connection: &Connection,
    method: &str,
    params: Json,
    timeout: Option<Duration>,
) -> Option<Json> {
    if connection.shared.closed.load(Ordering::Relaxed) {
        return None;
    }
    let id = connection.shared.next_id.fetch_add(1, Ordering::Relaxed);
    let written = write_request(
        connection
            .shared
            .stdin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref_mut()?,
        id,
        method,
        &params,
    );
    written.ok()?;
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    loop {
        if let Some(result) = take_response(&connection.shared, id) {
            return result;
        }
        // 读线程已结束：不会再有应答。
        if connection.shared.closed.load(Ordering::Relaxed) {
            return None;
        }
        let timed_out = match deadline {
            Some(deadline) => Instant::now() >= deadline,
            None => false,
        };
        if timed_out {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// 从 `responses` 取走编号 `id` 的应答；还没有时为 `None`。
fn take_response(shared: &Shared, id: i64) -> Option<Option<Json>> {
    let mut responses = shared.responses.lock().unwrap_or_else(|e| e.into_inner());
    let at = responses.iter().position(|response| response.id == id)?;
    Some(responses.remove(at).result)
}

/// 读循环：解析外部程序输出的各条分帧消息，把应答放进共用的 `responses`；进程退出或输出
/// 损坏后结束，并回收子进程。
fn read_loop(stdout: ChildStdout, shared: std::sync::Arc<Shared>) {
    let mut input = BufReader::new(stdout);
    while let Some(body) = read_frame(&mut input) {
        let Some(response) = String::from_utf8(body)
            .ok()
            .as_deref()
            .and_then(parse_response)
        else {
            break;
        };
        shared
            .responses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(response);
    }
    shared.closed.store(true, Ordering::Relaxed);
    if let Some(mut child) = shared
        .child
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// 把编号 `id` 的请求 `method`（参数 `params`）写成一条 `Content-Length` 分帧的消息。
fn write_request(
    out: &mut (dyn Write + Send),
    id: i64,
    method: &str,
    params: &Json,
) -> std::io::Result<()> {
    let message = Json::Object(BTreeMap::from([
        ("jsonrpc".into(), Json::String("2.0".into())),
        ("id".into(), Json::Number(id as f64)),
        ("method".into(), Json::String(method.into())),
        ("params".into(), params.clone()),
    ]))
    .compact();
    write!(out, "Content-Length: {}\r\n\r\n{message}", message.len())
}

/// 从 `input` 读出一条分帧的消息，返回其内容；流结束或帧损坏时返回 `None`。
fn read_frame(input: &mut dyn BufRead) -> Option<Vec<u8>> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        input.read_line(&mut line).ok()?;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            // 头已读完，紧跟着读消息体；没有声明长度（或流已结束）时帧损坏。
            let mut body = vec![0; length?];
            input.read_exact(&mut body).ok()?;
            break Some(body);
        }
        if let Some(value) = line
            .strip_prefix("Content-Length:")
            .map(str::trim)
            .and_then(|value| value.parse::<usize>().ok())
        {
            length = Some(value);
        }
        // 其他的头（如 `Content-Type`）忽略。
    }
}

/// 从 `text` 解析出应答的编号和结果；通知（没有 `id`）和无法理解的返回 `None`。
fn parse_response(text: &str) -> Option<Response> {
    let object = Json::parse(text)?.as_object()?.clone();
    let id = object.get("id")?.as_number()? as i64;
    // JSON-RPC 规定出错应答没有 `result`，成功应答没有 `error`；两种写法都按没有结果处理。
    let result = if object.contains_key("error") {
        None
    } else {
        object.get("result").cloned()
    };
    Some(Response { id, result })
}

#[cfg(test)]
mod tests;
