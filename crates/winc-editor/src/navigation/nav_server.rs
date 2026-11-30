//! 跳转定义、查找引用的外部程序：按项目设置 `navigation.commands` 配置的命令，经 JSON-RPC
//! 2.0（LSP 风格的 `Content-Length` 分帧，标准输入输出）与它通讯，传输层见
//! `navigation::jsonrpc`。
//!
//! 一个工作区一个 [`Server`]：配置里写了该语言的命令时，第一次用到才启动外部程序（常驻，
//! 之后复用）；启动失败、应答不来或结果无法理解时返回 `None`，调用方回退到内置的启发式查找。
//!
//! 参数和应答贴近 LSP（`TextDocumentPositionParams`、`Location`），但只用到需要的字段：路径
//! 写成 `file://` URI，位置用 0 起的行号和字符（UTF-16 码元，按 LSP 的约定）偏移。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use winc_config::Json;
use winc_syntax::Language;

use super::jsonrpc::Connection;

/// 按工作区管理外部程序：各语言的连接用到才建立，之后复用。
///
/// 克隆得到的是同一个实例。
#[derive(Clone, Default)]
pub struct Server {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    /// 各语言的连接（按语言 id）；退出过的也留在这里，调用失败后由 [`Shared::call`] 清掉重建。
    connections: Mutex<BTreeMap<&'static str, Option<Connection>>>,
    /// 项目设置里各语言的外部程序命令（语言 id → 命令）。
    commands: BTreeMap<&'static str, String>,
}

impl Server {
    /// 用项目设置里的 `navigation.commands`（`Config::load_project` 的结果）创建。
    ///
    /// 键是语言的 id 或显示的名字（与 `format.commands` 相同，`read_commands` 已统一成 id）；
    /// 不是任何语言的 id 的键忽略。
    pub fn new(commands: &BTreeMap<String, String>) -> Server {
        let languages = winc_syntax::languages();
        let by_id = commands
            .iter()
            .filter_map(|(key, command)| {
                languages
                    .iter()
                    .find(|l| l.id == key)
                    .map(|l| (l.id, command.clone()))
            })
            .collect();
        Server {
            shared: Arc::new(Shared {
                connections: Mutex::new(BTreeMap::new()),
                commands: by_id,
            }),
        }
    }

    /// 返回 `language` 配置了外部程序时它的命令。
    pub fn command(&self, language: &Language) -> Option<&str> {
        self.shared.commands.get(language.id).map(String::as_str)
    }

    /// 在 `uri`（`file://` URI）的 `line` 行 `character` 列转到定义，返回找到的各处位置。
    ///
    /// `root` 是工作区打开的目录，外部程序在这里启动。
    pub fn definition(
        &self,
        language: &Language,
        uri: &str,
        line: usize,
        character: usize,
        root: &Path,
    ) -> Option<Vec<Location>> {
        let result = self.call(language, "winc/definition", uri, line, character, root)?;
        Some(locations(&result))
    }

    /// 在 `uri` 的 `line` 行 `character` 列查找引用，返回各处位置（包含定义本身，调用方过滤）。
    pub fn references(
        &self,
        language: &Language,
        uri: &str,
        line: usize,
        character: usize,
        root: &Path,
    ) -> Option<Vec<Location>> {
        let result = self.call(language, "winc/references", uri, line, character, root)?;
        Some(locations(&result))
    }

    /// 发出 `method` 请求：连接还没建立时先启动外部程序；应答不来时丢弃连接，下次重建。
    ///
    /// 外部程序的工作目录取工作区打开的目录 `root`（它从这里查找项目）。
    fn call(
        &self,
        language: &Language,
        method: &str,
        uri: &str,
        line: usize,
        character: usize,
        root: &Path,
    ) -> Option<Json> {
        let mut connections = self
            .shared
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = connections.entry(language.id).or_default();
        if entry.is_none() {
            let Some(command) = self.shared.commands.get(language.id) else {
                eprintln!("winc nav: {method}: no command for {}", language.id);
                return None;
            };
            match Connection::start(&mut command_line(command)?, root) {
                Some(connection) => {
                    eprintln!("winc nav: external program started for {}", language.id);
                    *entry = Some(connection);
                }
                None => {
                    eprintln!("winc nav: failed to start {}", command);
                    return None;
                }
            }
        }
        let result = entry.as_ref()?.call(method, &params(uri, line, character));
        if result.is_none() {
            eprintln!("winc nav: {method} returned no result, retrying next time");
            // 连接已废（进程退出、应答不来）：丢掉，下次调用重新启动。
            if let Some(connection) = entry.take() {
                connection.shutdown();
            }
        }
        result
    }
}

/// 把配置里的命令拆成可执行的形式：按空格分段，第一段是程序，其余是参数。
///
/// 命令里要写带空格的路径时用引号包住（与格式化命令的写法一致）；引号内的空格不分段。
fn command_line(command: &str) -> Option<Command> {
    let mut parts = command.split_whitespace().peekable();
    let program = parts.next()?.to_owned();
    let program = match program.matches('"').count() {
        // 程序名带引号但路径被空格拆开（`"C:/Program Files/x.exe" -v`）时，参数里以引号结尾的
        // 段属于程序名。
        1 => {
            let mut full = program;
            for part in parts.by_ref() {
                full.push(' ');
                full.push_str(part);
                if part.ends_with('"') {
                    break;
                }
            }
            full
        }
        _ => program,
    };
    let program = program.trim_matches('"').to_owned();
    if program.is_empty() {
        return None;
    }
    let mut command = Command::new(program);
    command.args(
        parts
            .map(|part| part.trim_matches('"').to_owned())
            .collect::<Vec<_>>(),
    );
    Some(command)
}

/// 构造 LSP 风格的请求参数：`textDocument.uri` 加 `position`（0 起的行号和字符偏移）。
fn params(uri: &str, line: usize, character: usize) -> Json {
    Json::Object(BTreeMap::from([
        (
            "textDocument".into(),
            Json::Object(BTreeMap::from([("uri".into(), Json::String(uri.into()))])),
        ),
        (
            "position".into(),
            Json::Object(BTreeMap::from([
                ("line".into(), Json::Number(line as f64)),
                ("character".into(), Json::Number(character as f64)),
            ])),
        ),
    ]))
}

/// 外部程序的一处位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// 文件路径（从 `file://` URI 还原；其他 scheme 的忽略）。
    pub path: PathBuf,
    /// 行号（0 起）。
    pub line: usize,
    /// 该行上的字符偏移（0 起，UTF-16 码元，按 LSP 的约定）。
    pub character: usize,
}

/// 从应答的 `result` 取出各处位置：单个位置、位置的数组、`null`（没有）。
///
/// 无法理解的字段忽略。
fn locations(result: &Json) -> Vec<Location> {
    let items = match result {
        Json::Null => return Vec::new(),
        Json::Array(items) => items.as_slice(),
        single => std::slice::from_ref(single),
    };
    items.iter().filter_map(location).collect()
}

/// 从一个 `Location` 对象取出路径、行号和偏移；无法理解的返回 `None`。
fn location(value: &Json) -> Option<Location> {
    let object = value.as_object()?;
    let uri = object.get("uri")?.as_str()?;
    let path = uri_to_path(uri)?;
    let range = object.get("range")?.as_object()?;
    let start = range.get("start")?.as_object()?;
    let line = start.get("line")?.as_number()? as usize;
    let character = start.get("character")?.as_number()? as usize;
    Some(Location {
        path,
        line,
        character,
    })
}

/// 还原 `file://` URI 为本机路径；其他 scheme（未实现的）返回 `None`。
///
/// 百分号编码按最常见的形式还原（空格等）；其他转义原样保留。
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // Windows 的形如 file:///C:/…，去掉开头的斜杠，留下 `C:/…`。
    #[cfg(windows)]
    let rest = rest.strip_prefix('/')?;
    Some(PathBuf::from(percent_decode(rest)))
}

/// 还原 URI 中的百分号编码（`%20` → 空格）；无效的编码原样保留。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(at + 1).and_then(|b| (*b as char).to_digit(16)),
                bytes.get(at + 2).and_then(|b| (*b as char).to_digit(16)),
            )
        {
            out.push((high * 16 + low) as u8);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests;
