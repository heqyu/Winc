//! JSON-RPC 传输层的测试：分帧的写出和解析、应答的解析、与真实子进程的握手和请求应答。

use super::*;

/// 返回 Python 的命令（写测试用的外部程序）。
fn python() -> Command {
    #[cfg(windows)]
    {
        let _ = 0;
        Command::new("python")
    }
    #[cfg(not(windows))]
    {
        Command::new("python3")
    }
}

#[test]
fn requests_are_framed_with_content_length() {
    let mut out = Vec::new();
    write_request(
        &mut out,
        3,
        "winc/definition",
        &Json::Object(BTreeMap::from([("line".into(), Json::Number(12.0))])),
    )
    .unwrap();
    let text = String::from_utf8(out).unwrap();
    let body = text.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(
        text,
        format!("Content-Length: {len}\r\n\r\n{body}", len = body.len())
    );
    // 对象的键按字典序写出（winc_config::Json 的写法）。
    assert!(body.starts_with(r#"{"id":3,"jsonrpc":"2.0","method":"winc/definition""#));
}

#[test]
fn frames_are_read_back_to_back() {
    let message = br#"Content-Length: 45

{"jsonrpc":"2.0","id":1,"result":{"line":12}}"#;
    let mut input = message.as_slice();
    let body = read_frame(&mut input).unwrap();
    assert_eq!(
        String::from_utf8(body).unwrap(),
        r#"{"jsonrpc":"2.0","id":1,"result":{"line":12}}"#
    );
    // 带多余的头和 \r\n 换行的写法同样能读。
    let mut input =
        b"Content-Type: application/vscode-jsonrpc\r\nContent-Length: 2\r\n\r\nok".as_slice();
    assert_eq!(read_frame(&mut input).unwrap(), b"ok");
    // 头没有结束就到了流尾：帧不完整，返回 None。
    let mut input = b"Content-Length: 10\r\n".as_slice();
    assert!(read_frame(&mut input).is_none());
}

#[test]
fn responses_are_parsed_from_json() {
    let response = parse_response(r#"{"jsonrpc":"2.0","id":7,"result":null}"#).unwrap();
    assert_eq!(response.id, 7);
    // `result: null` 是成功的应答、没有结果；出错应答才是错误。
    assert_eq!(response.result, Some(Json::Null));
    let response =
        parse_response(r#"{"jsonrpc":"2.0","id":8,"result":[{"uri":"file:///a.lua","range":{}}]}"#)
            .unwrap();
    assert_eq!(response.id, 8);
    assert!(response.result.is_some());
    // 出错应答按没有结果处理。
    let response =
        parse_response(r#"{"jsonrpc":"2.0","id":9,"error":{"code":-32601,"message":"no"}}"#)
            .unwrap();
    assert_eq!(response.id, 9);
    assert_eq!(response.result, None);
    // 通知（没有 id）和无法理解的忽略。
    assert!(parse_response(r#"{"jsonrpc":"2.0","method":"exit"}"#).is_none());
    assert!(parse_response("not json").is_none());
}

/// 用 Python 写一个最小的 JSON-RPC 服务器：收到 `initialize` 应答 `result: {}`；收到
/// `winc/definition` 应答 `result: null`；其余退出。用它与 [`Connection`] 完整走一遍。
#[test]
fn talks_with_a_real_process() {
    // 最小的 JSON-RPC 服务器：`initialize` 应答空对象，`winc/definition` 应答一处位置，
    // 其余的方法退出。
    let script = [
        "import json,sys",
        "def read():",
        "  headers = {}",
        "  while True:",
        "   line = sys.stdin.buffer.readline().strip()",
        "   if not line: break",
        "   k, _, v = line.partition(b':')",
        "   headers[k.strip().lower()] = v.strip()",
        "  return json.loads(sys.stdin.buffer.read(int(headers[b'content-length'])))",
        "def write(obj):",
        "  body = json.dumps(obj).encode()",
        "  sys.stdout.buffer.write(b'Content-Length: %d\\r\\n\\r\\n' % len(body) + body)",
        "  sys.stdout.buffer.flush()",
        "while True:",
        "  message = read()",
        "  method = message.get('method')",
        "  if method == 'initialize':",
        "   write({'jsonrpc': '2.0', 'id': message['id'], 'result': {}})",
        "  elif method == 'winc/definition':",
        "   write({'jsonrpc': '2.0', 'id': message['id'], 'result':",
        "    {'uri': 'file:///x.lua', 'range': {'start': {'line': 1}}}})",
        "  else:",
        "   break",
    ]
    .join("\n");
    let mut command = python();
    command.arg("-c").arg(&script);
    let root = std::env::temp_dir();
    let Some(connection) = Connection::start(&mut command, &root) else {
        panic!("与 Python 的握手失败");
    };
    let params = Json::Object(BTreeMap::from([(
        "textDocument".into(),
        Json::Object(BTreeMap::from([(
            "uri".into(),
            Json::String("file:///x.lua".into()),
        )])),
    )]));
    let result = connection.call("winc/definition", &params).unwrap();
    let uri = result
        .as_object()
        .and_then(|object| object.get("uri"))
        .and_then(Json::as_str)
        .unwrap();
    assert_eq!(uri, "file:///x.lua");
    // 没有这个方法：外部程序退出，之后的调用返回 None 而不是卡住。
    assert!(connection.call("winc/references", &params).is_none());
    connection.shutdown();
}
/// 无法启动的程序（不存在的命令）返回 None。
#[test]
fn missing_program_fails_to_start() {
    let mut command = Command::new("winc-jsonrpc-test-missing-program");
    assert!(Connection::start(&mut command, Path::new("/")).is_none());
}
