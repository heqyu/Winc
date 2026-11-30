//! 外部程序服务（[`Server`]）的测试：命令的拆分、结果的解析、与真实子进程的完整往返。

use super::*;

#[test]
fn command_lines_are_split_on_spaces() {
    let command = command_line("lua-nav-server --port 8080").unwrap();
    assert_eq!(command.get_program(), "lua-nav-server");
    assert_eq!(command.get_args().collect::<Vec<_>>(), ["--port", "8080"]);
    // 引号里的空格不分段。
    let command = command_line(r#""C:/Program Files/lua-nav.exe" -v"#).unwrap();
    assert_eq!(command.get_program(), "C:/Program Files/lua-nav.exe");
    assert!(command_line("").is_none());
}

#[test]
fn locations_are_parsed_from_lsp_results() {
    let single = Json::Object(BTreeMap::from([
        (
            "uri".into(),
            Json::String("file:///C:/proj/main.lua".into()),
        ),
        (
            "range".into(),
            Json::Object(BTreeMap::from([(
                "start".into(),
                Json::Object(BTreeMap::from([
                    ("line".into(), Json::Number(11.0)),
                    ("character".into(), Json::Number(2.0)),
                ])),
            )])),
        ),
    ]));
    // 单处位置也放进数组。
    assert_eq!(
        locations(&single),
        vec![Location {
            path: PathBuf::from("C:/proj/main.lua"),
            line: 11,
            character: 2,
        }]
    );
    // 数组、null 与无法理解的字段。
    assert_eq!(
        locations(&Json::Array(vec![single.clone(), single])),
        vec![
            Location {
                path: PathBuf::from("C:/proj/main.lua"),
                line: 11,
                character: 2
            },
            Location {
                path: PathBuf::from("C:/proj/main.lua"),
                line: 11,
                character: 2
            }
        ]
    );
    assert!(locations(&Json::Null).is_empty());
    assert!(locations(&Json::String("elsewhere".into())).is_empty());
}

#[test]
fn file_uris_are_restored_to_paths() {
    // Windows 的三段斜杠写法。
    #[cfg(windows)]
    assert_eq!(
        uri_to_path("file:///C:/proj/main.lua"),
        Some(PathBuf::from("C:/proj/main.lua"))
    );
    // Unix 与百分号编码。
    #[cfg(not(windows))]
    assert_eq!(
        uri_to_path("file:///home/user/my%20proj/main.lua"),
        Some(PathBuf::from("/home/user/my proj/main.lua"))
    );
    // 其他 scheme 不认。
    assert!(uri_to_path("untitled:Untitled-1").is_none());
}
