//! 本地化提示的单元测试：表的解析、注释的识别、ID 的匹配和截短。

use std::collections::HashMap;

use winc_config::Localize as Config;

use super::{Rules, TABLE_PATH, capped, comment_start, first_line, numeric_id, parse_table};

/// 用默认的规则（ECODEV 插件的函数和关键词）编译。
fn rules() -> Rules {
    Rules::new(&Config {
        csv: None,
        functions: vec![
            "GetLocalizeResStr".to_owned(),
            "UIShowTips:2".to_owned(),
            "LocalizeResFormat".to_owned(),
        ],
        keywords: vec!["text".to_owned(), "txt".to_owned()],
        max_length: 40,
    })
    .unwrap()
}

/// 一行里的提示文字（多处的用「；」连起来），方便比较。
fn hint(rules: &Rules, table: &HashMap<String, String>, line: &str) -> Option<String> {
    let hints = rules.hints(line, table);
    (!hints.is_empty()).then(|| {
        (hints.iter())
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("；")
    })
}

/// 测试用的表。
fn table() -> HashMap<String, String> {
    [("123456", "体力不足"), ("654321", "确认"), ("111", "确定")]
        .into_iter()
        .map(|(id, text)| (id.to_owned(), text.to_owned()))
        .collect()
}

#[test]
fn finds_ids_in_configured_functions() {
    let rules = rules();
    let table = table();
    let hint = |line: &str| hint(&rules, &table, line);
    assert_eq!(
        hint(r#"local a = GetLocalizeResStr(123456)"#).as_deref(),
        Some("体力不足")
    );
    // UIShowTips 配成第 2 个参数：第 1 个参数里的数字不算。
    assert_eq!(hint(r#"UIShowTips(654321, "x")"#), None);
    assert_eq!(hint(r#"UIShowTips("x", 654321)"#).as_deref(), Some("确认"));
    // 三位的 ID 也算；不是配置的函数不看。
    assert_eq!(hint("LocalizeResFormat(111)").as_deref(), Some("确定"));
    assert_eq!(hint("Other(123456)"), None);
    // 表里没有的 ID 不提示。
    assert_eq!(hint("GetLocalizeResStr(222)"), None);
    // 一行的多处理：按出现顺序去重。
    assert_eq!(
        hint("GetLocalizeResStr(123456) .. GetLocalizeResStr(654321) .. GetLocalizeResStr(123456)")
            .as_deref(),
        Some("体力不足；确认")
    );
}

#[test]
fn finds_ids_by_variable_names() {
    let rules = rules();
    let table = table();
    let hint = |line: &str| hint(&rules, &table, line);
    assert_eq!(hint("local textId = 123456").as_deref(), Some("体力不足"));
    assert_eq!(hint("self.txtTitle = 654321").as_deref(), Some("确认"));
    assert_eq!(hint("obj.sub.textId = 111").as_deref(), Some("确定"));
    // 值不到三位、变量名不含关键词时不看。
    assert_eq!(hint("local textId = 12"), None);
    assert_eq!(hint("local id = 123456"), None);
}

#[test]
fn comments_are_ignored() {
    let rules = rules();
    let table = table();
    let hint = |line: &str| hint(&rules, &table, line);
    // `--` 之后的不算。
    assert_eq!(hint("-- GetLocalizeResStr(123456)"), None);
    assert_eq!(hint("local a = 1 -- GetLocalizeResStr(123456)"), None);
    // 引号里的 `--` 不是注释。
    assert_eq!(
        hint(r#"GetLocalizeResStr(123456, "-- 不是注释")"#).as_deref(),
        Some("体力不足")
    );
    // 行尾的注释已经是这些译文：不再显示。
    assert_eq!(hint("GetLocalizeResStr(123456) -- 体力不足"), None);
    assert_eq!(hint("GetLocalizeResStr(123456) --  体力不足  "), None);
}

#[test]
fn long_hints_are_capped() {
    assert_eq!(capped("短文本".to_owned(), 40), "短文本");
    let long = "一".repeat(50);
    let short = capped(long, 10);
    assert_eq!(short.chars().count(), 10);
    assert!(short.ends_with('…'));
}

#[test]
fn finds_the_first_number() {
    assert_eq!(numeric_id("123456"), Some((0, 6)));
    assert_eq!(numeric_id(r#""123456""#), Some((1, 7)), "前后可以有引号");
    assert_eq!(numeric_id("abc 123456 def"), Some((4, 10)));
    assert_eq!(numeric_id("12"), None);
    assert_eq!(numeric_id("12 123456"), Some((3, 9)));
    assert_eq!(numeric_id("abc"), None);
}

#[test]
fn hints_follow_the_id() {
    let rules = rules();
    let table = table();
    // 提示的位置是数字末尾：`GetLocalizeResStr(123456)` 的数字后面、右括号前面。
    let line = "local a = GetLocalizeResStr(123456) -- 说明";
    let hints = rules.hints(line, &table);
    assert_eq!(hints.len(), 1);
    let end = line.find("123456").unwrap() + "123456".len();
    assert_eq!(hints[0].0, line[..end].chars().count());
    assert_eq!(hints[0].1, "体力不足");
    // 变量赋值同理。
    let line = "self.txtTitle = 654321";
    let hints = rules.hints(line, &table);
    assert_eq!(hints[0].0, line.chars().count());
    assert_eq!(hints[0].1, "确认");
}

#[test]
fn comment_starts_after_code() {
    assert_eq!(comment_start("local a = 1"), None);
    assert_eq!(comment_start("local a = 1 -- 说明"), Some(12));
    assert_eq!(comment_start(r#"local a = "--""#), None);
    assert_eq!(comment_start(r#"local a = '--' -- x"#), Some(15));
    assert_eq!(comment_start(r#"local a = "\--" -- x"#), Some(16));
}

#[test]
fn parses_the_table() {
    let text = ",TextValue\r\n0,\r\n600,星级\r\n601,{0}  >\r\n602,换行\r\n多于一行\r\n603,末尾\n";
    let table = parse_table(text);
    assert_eq!(table.get("0"), None, "空文本不算");
    assert_eq!(table.get("600").map(String::as_str), Some("星级"));
    assert_eq!(table.get("601").map(String::as_str), Some("{0}  >"));
    // 跨行的文本取第一行。
    assert_eq!(table.get("602").map(String::as_str), Some("换行"));
    assert_eq!(table.get("603").map(String::as_str), Some("末尾"));
    assert_eq!(first_line("\r\n  x  \r\ny"), Some("x".to_owned()));
    // 默认的表的位置。
    assert!(TABLE_PATH.ends_with("LocalizeRes.csv"));
}
