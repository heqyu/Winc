//! 项目扩展（`.winc/ext.json`）：项目自带的文字链接规则和右键菜单命令。
//!
//! 文件放在打开的目录里，只对这个目录生效，可以随仓库共享；没有文件时什么也不加。文件为
//! JSONC，无法理解的项跳过，不影响其余的项。打开的目录在远端主机上时不读取。
//!
//! 文件内容的写法：
//!
//! ```jsonc
//! {
//!     // 文字中的链接：pattern 是正则（在一行之内匹配），{n} 换成第 n 个捕获组（{0} 是整个匹配）。
//!     "links": [
//!         { "pattern": "(\\S+\\.lua):(\\d+):", "file": "{1}", "line": "{2}" },
//!         { "pattern": "--(story|bug)=(\\d+)", "url": "https://tapd.woa.com/r/t?id={2}&type={1}" }
//!     ],
//!     // 右键菜单里加的命令，作用于菜单所指的文件：拷贝到目录，或对每个文件执行一行命令。
//!     "commands": [
//!         {
//!             "name": "拷贝到目录（新建）",
//!             "when": { "languages": ["lua"] },
//!             "menus": ["tab", "tree"],
//!             "copy": { "to": "D:/Deploy", "keep": "Lua", "mode": "new" }
//!         },
//!         {
//!             "name": "推送到设备",
//!             "when": { "languages": ["lua"] },
//!             "run": "adb push \"{file}\" /sdcard/Android/data/pkg/files/Content/Lua/{relative}"
//!         }
//!     ]
//! }
//! ```
//!
//! 链接规则指向文件时，`file` 相对打开的目录（绝对路径原样使用），`line` 是行号；指向的文件不
//! 存在时不算链接。命令总是出现在命令面板（`Ctrl+Shift+P`）里：`run` 里用到了文件的信息（`{file}`、
//! `{relative}`、`{selected}` 等，`{root}` 不算）或做 `copy` 的命令作用在当前文件上，当前文件合适
//! （`when`）时才列出来；只用 `{root}` 或不用占位符的命令是全局的，开着目录就能用。写了 `menus` 的
//! 命令还出现在对应的右键菜单里，值为 `tab`（标签栏）、`tree`（文件树）、`editor`（编辑区）；不
//! 作用在文件上的命令不出现在任何右键菜单里。一条命令做 `copy`、`run` 两件事中的一件。
//!
//! `copy` 把文件拷贝到 `to/keep` 之下，文件放在路径中最后一个名为 `keep` 的目录之后的位置；
//! `mode` 为 `merge`（不写时的值）时只加入或覆盖，为 `new` 时先清空 `to/keep`。
//!
//! `run` 对每个文件在终端中执行一行命令：同运行配置，由设置的 `terminal.shell`（没设置时是默认
//! shell）在打开的目录中执行，输出在以命令的名字命名的终端标签里。命令来自项目，每个项目第一次
//! 使用时先请用户确认。命令里的占位符换成这个文件的信息：
//!
//! | 占位符 | 换成 |
//! | --- | --- |
//! | `{file}`、`{name}`、`{dir}` | 文件的绝对路径、文件名、所在的目录 |
//! | `{relative}`、`{relativeDir}` | 相对打开目录的路径、它所在的目录（都以 `/` 分隔） |
//! | `{root}` | 打开的目录 |
//! | `{selected}`、`{line}`、`{column}` | 文件在编辑区中开着时选中的文字、光标的行号和列号（从 1 起） |
//!
//! 路径原样代入，带空格时要自己加引号（写成 `"{file}"`）。命令按所用的 shell 的写法来写（例如
//! Git Bash 会把 `/sdcard/…` 这样的参数改写成 Windows 路径，要加 `MSYS_NO_PATHCONV=1`）。复杂的
//! 逻辑写成工程里的脚本，命令只负责调用它：`"run": "python3 tools/push.py \"{file}\""`。
//!
//! `localize` 一节开启本地化提示：在 Lua 代码里找出本地化 ID，在行尾写出译文。`csv` 是本地化表
//! （两列：ID、文本，第一行是表头）的路径，相对打开的目录；不写时在目录及其上 5 层中查找
//! `Source/xls/Back_Csv/LocalizeRes.csv`。`functions` 列出本地化 ID 所在的函数，`UIShowTips:2`
//! 表示 ID 在第 2 个参数（不写参数位置时是第 1 个）；`keywords` 里的词出现在变量名中时，变量赋的
//! 三位以上的数字也当作 ID；`maxLength` 是行尾提示最多显示的字符数（10～200，默认 40）。不写这一
//! 节时不提示，值为 `false` 同不写，为 `true` 时全按默认。
//!
//! `sync` 是另一种命令：不做外部的操作，把本地化 ID 的译文写进行尾的 `--` 注释，`line` 只写光标
//! 所在的行，`file` 写整个文档。它作用在当前文档上，按 `when.languages` 限定语言。

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::json::Json;

/// 一条链接规则：一行文字中的正则，以及匹配指向哪里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRule {
    /// 正则（`regex` 的写法），在一行文字之内匹配。
    pub pattern: String,
    /// 匹配指向哪里。
    pub target: LinkTarget,
}

/// 链接规则的目标；`{n}` 换成正则第 `n` 个捕获组，`{0}` 是整个匹配。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// 文件及其中的行：`path` 相对打开的目录（绝对路径原样使用），`line` 是行号，从 1 起。
    File {
        /// 文件的路径。
        path: String,
        /// 行号；不写时只打开文件。
        line: Option<String>,
    },
    /// 网址。
    Url(String),
}

/// 右键菜单中的一条项目命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCommand {
    /// 菜单项上的文字，也是命令面板里列出的名字。
    pub name: String,
    /// 作用的文件的语言（语言的标识，如 `lua`）；不写时不限语言，不作用在文件上的命令不看它。
    pub languages: Option<Vec<String>>,
    /// 出现在哪些右键菜单；不写时只在命令面板里列出，不作用在文件上的命令写了也不列。
    pub menus: Vec<Menu>,
    /// 选中的菜单项做什么。
    pub op: Op,
}

/// 项目命令出现在哪个右键菜单。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Menu {
    /// 标签栏中的标签。
    Tab,
    /// 文件树中的文件。
    Tree,
    /// 编辑区中的文字。
    Editor,
}

/// 项目命令做的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// 把文件拷贝到指定的目录。
    Copy(Copy),
    /// 对每个文件在终端中执行的一行命令（`run`）。
    Run(String),
    /// 把本地化 ID 的译文写进行尾的 `--` 注释（`sync`）。
    Sync(SyncScope),
}

/// 同步本地化注释的范围（`sync`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncScope {
    /// 光标所在的行。
    Line,
    /// 整个文档。
    File,
}

/// 拷贝文件到指定的目录（`copy`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    /// 目标目录，必须是绝对路径。
    pub to: String,
    /// 文件放在路径中最后一个同名的目录之后的位置；不写时按文件相对打开目录的路径。
    pub keep: Option<String>,
    /// 目标目录中已有的文件怎么办。
    pub mode: CopyMode,
    /// 拷贝完成后在文件管理器中显示目标目录。
    pub reveal: bool,
}

/// 拷贝时目标目录中已有的文件怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CopyMode {
    /// 只加入或覆盖这次拷入的文件。
    #[default]
    Merge,
    /// 先清空目标目录，只留下这次拷入的文件。
    New,
}

/// 本地化提示（`localize` 一节）：Lua 代码里的本地化 ID 在行尾写出译文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Localize {
    /// 本地化表（CSV，两列：ID、文本，第一行是表头）的路径，相对打开的目录；不写时在目录及其上
    /// 5 层中查找 `Source/xls/Back_Csv/LocalizeRes.csv`。
    pub csv: Option<String>,
    /// 本地化 ID 所在的函数：函数名，或函数名加参数位置（`UIShowTips:2`，不写时是第 1 个参数）。
    pub functions: Vec<String>,
    /// 变量名含其中任意一个词（不区分大小写）且值是三位以上的数字时，把它当作本地化 ID。
    pub keywords: Vec<String>,
    /// 行尾提示最多显示的字符数。
    pub max_length: usize,
}

/// 不写 `localize.functions` 时当作本地化 ID 所在的函数（同 ECODEV 插件）。
const DEFAULT_FUNCTIONS: &[&str] = &[
    "GetLocalizeResStr",
    "ShowNotice",
    "UIShowTips:2",
    "BattleNormalTipsByTextID",
    "LocalizeResFormat",
];

/// 不写 `localize.keywords` 时把这些词出现在变量名中当作本地化 ID（同 ECODEV 插件）。
const DEFAULT_KEYWORDS: &[&str] = &[
    "text", "txt", "str", "msg", "notice", "tip", "title", "desc", "loc", "localize", "i18n",
];

/// 行尾提示最多显示的字符数的默认值。
const DEFAULT_MAX_LENGTH: usize = 40;

/// 行尾提示最多显示的字符数的范围，超出时取最近的端点。
const MAX_LENGTH: RangeInclusive<usize> = 10..=200;

impl Localize {
    /// 全部按默认值：ECODEV 插件的默认规则。
    fn defaults() -> Self {
        Self {
            csv: None,
            functions: DEFAULT_FUNCTIONS
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            keywords: DEFAULT_KEYWORDS
                .iter()
                .map(|word| (*word).to_owned())
                .collect(),
            max_length: DEFAULT_MAX_LENGTH,
        }
    }
}

/// 项目扩展文件的全部内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectExt {
    /// 文字中的链接规则。
    pub links: Vec<LinkRule>,
    /// 右键菜单中的项目命令。
    pub commands: Vec<ProjectCommand>,
    /// 本地化提示（`localize` 一节）；不写或写成 `false` 时为 `None`。
    pub localize: Option<Localize>,
}

/// 返回项目 `root` 的项目扩展文件（`.winc/ext.json`）的路径。
pub fn project_ext_path(root: &Path) -> PathBuf {
    root.join(".winc").join("ext.json")
}

/// 读取项目 `root` 的项目扩展；没有这个文件或无法读取时各项为空。
pub fn load_project_ext(root: &Path) -> ProjectExt {
    winc_backend::fs::read_to_string(project_ext_path(root))
        .map(|text| parse_project_ext(&text))
        .unwrap_or_default()
}

/// 解析项目扩展文件的内容 `text`（JSONC）；无法解析时各项为空，无法理解的项跳过。
pub fn parse_project_ext(text: &str) -> ProjectExt {
    let Some((json, _)) = Json::parse_jsonc(text) else {
        return ProjectExt::default();
    };
    let Some(object) = json.as_object() else {
        return ProjectExt::default();
    };
    let items = |key: &str| {
        object
            .get(key)
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
    };
    ProjectExt {
        links: items("links").filter_map(link_rule).collect(),
        commands: items("commands").filter_map(command).collect(),
        localize: object.get("localize").and_then(localize),
    }
}

/// 解析 `localize`：`false` 表示不提示；`true` 或对象按默认值加写法解析；其他写法视为没写。
fn localize(value: &Json) -> Option<Localize> {
    match value {
        Json::Bool(false) => None,
        Json::Bool(true) => Some(Localize::defaults()),
        Json::Object(_) => {
            let mut config = Localize::defaults();
            if let Some(csv) = value.get("csv").and_then(text) {
                config.csv = Some(csv);
            }
            let listed = |key: &str| {
                value
                    .get(key)
                    .and_then(Json::as_array)
                    .map(|listed| listed.iter().filter_map(text).collect::<Vec<_>>())
                    .filter(|listed| !listed.is_empty())
            };
            if let Some(functions) = listed("functions") {
                config.functions = functions;
            }
            if let Some(keywords) = listed("keywords") {
                config.keywords = keywords;
            }
            if let Some(length) = value.get("maxLength").and_then(Json::as_number) {
                // 小数按四舍五入取整，超出范围时取最近的端点。
                let length =
                    (length.round() as usize).clamp(*MAX_LENGTH.start(), *MAX_LENGTH.end());
                config.max_length = length;
            }
            Some(config)
        }
        _ => None,
    }
}

/// 返回 `value` 中不是空白的文字；不是字符串时返回 `None`。
fn text(value: &Json) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// 解析一条链接规则：`pattern`，以及 `file`（可带 `line`）或 `url`。
fn link_rule(item: &Json) -> Option<LinkRule> {
    let pattern = text(item.get("pattern")?)?;
    let target = match (item.get("file"), item.get("url")) {
        (Some(file), _) => LinkTarget::File {
            path: text(file)?,
            line: item.get("line").and_then(text),
        },
        (None, Some(url)) => LinkTarget::Url(text(url)?),
        (None, None) => return None,
    };
    Some(LinkRule { pattern, target })
}

/// 解析一条项目命令。
fn command(item: &Json) -> Option<ProjectCommand> {
    let name = text(item.get("name")?)?;
    let mut languages = None;
    let mut menus = Vec::new();
    let mut op = None;
    for (key, value) in item.as_object()? {
        match key.as_str() {
            "name" => {}
            "when" => languages = listed_languages(value),
            "menus" => menus = listed_menus(value),
            // 一条命令只做一件事：同时写了几个的不算。
            "copy" | "run" | "sync" => {
                if op.is_some() {
                    return None;
                }
                op = Some(match key.as_str() {
                    "copy" => Op::Copy(copy(value)?),
                    "run" => Op::Run(text(value)?),
                    _ => Op::Sync(match text(value)?.as_str() {
                        "line" => SyncScope::Line,
                        "file" => SyncScope::File,
                        _ => return None,
                    }),
                });
            }
            _ => {}
        }
    }
    Some(ProjectCommand {
        name,
        languages,
        menus,
        op: op?,
    })
}

/// 返回 `value`（`when`）的 `languages` 中列出的语言；不是对象、没有 `languages` 或其中没有可用的
/// 语言时返回 `None`，即不限语言。
fn listed_languages(value: &Json) -> Option<Vec<String>> {
    let listed = value.get("languages")?.as_array()?;
    let listed = listed.iter().filter_map(text).collect::<Vec<_>>();
    (!listed.is_empty()).then_some(listed)
}

/// 返回 `value` 中写的菜单，认不出的名字跳过。
fn listed_menus(value: &Json) -> Vec<Menu> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .filter_map(|menu| match menu.trim() {
            "tab" => Some(Menu::Tab),
            "tree" => Some(Menu::Tree),
            "editor" => Some(Menu::Editor),
            _ => None,
        })
        .collect()
}

/// 解析 `copy`：`to`、`keep`、`mode` 和 `reveal`。
fn copy(value: &Json) -> Option<Copy> {
    let to = text(value.get("to")?)?;
    Some(Copy {
        to,
        keep: value.get("keep").and_then(text),
        mode: match value.get("mode").and_then(Json::as_str).map(str::trim) {
            Some("new") => CopyMode::New,
            _ => CopyMode::Merge,
        },
        reveal: value.get("reveal").and_then(Json::as_bool).unwrap_or(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_links_and_commands() {
        let text = r#"{
            // 链接规则和命令。
            "links": [
                { "pattern": "(\\S+\\.lua):(\\d+):", "file": "{1}", "line": "{2}" },
                { "pattern": "--(story|bug)=(\\d+)", "url": "https://tapd.woa.com/r/t?id={2}&type={1}" },
            ],
            "commands": [
                {
                    "name": "拷贝到目录（新建）",
                    "when": { "languages": ["lua"] },
                    "menus": ["tree", "tab"],
                    "copy": { "to": "D:/Deploy", "keep": "Lua", "mode": "new", "reveal": false }
                },
                { "name": "合并", "copy": { "to": "D:/Deploy", "mode": "merge" } },
                { "name": "推送", "menus": ["editor"], "run": " adb push \"{file}\" /sdcard/Lua/{relative} " },
            ]
        }"#;
        assert_eq!(
            parse_project_ext(text),
            ProjectExt {
                links: vec![
                    LinkRule {
                        pattern: r"(\S+\.lua):(\d+):".to_owned(),
                        target: LinkTarget::File {
                            path: "{1}".to_owned(),
                            line: Some("{2}".to_owned()),
                        },
                    },
                    LinkRule {
                        pattern: "--(story|bug)=(\\d+)".to_owned(),
                        target: LinkTarget::Url(
                            "https://tapd.woa.com/r/t?id={2}&type={1}".to_owned(),
                        ),
                    },
                ],
                commands: vec![
                    ProjectCommand {
                        name: "拷贝到目录（新建）".to_owned(),
                        languages: Some(vec!["lua".to_owned()]),
                        menus: vec![Menu::Tree, Menu::Tab],
                        op: Op::Copy(Copy {
                            to: "D:/Deploy".to_owned(),
                            keep: Some("Lua".to_owned()),
                            mode: CopyMode::New,
                            reveal: false,
                        }),
                    },
                    ProjectCommand {
                        name: "合并".to_owned(),
                        languages: None,
                        menus: vec![],
                        op: Op::Copy(Copy {
                            to: "D:/Deploy".to_owned(),
                            keep: None,
                            mode: CopyMode::Merge,
                            reveal: true,
                        }),
                    },
                    ProjectCommand {
                        name: "推送".to_owned(),
                        languages: None,
                        menus: vec![Menu::Editor],
                        op: Op::Run("adb push \"{file}\" /sdcard/Lua/{relative}".to_owned()),
                    },
                ],
                localize: None,
            }
        );
    }

    #[test]
    fn parses_sync_commands() {
        let parsed = parse_project_ext(
            r#"{"commands": [
                {"name": "同步行", "when": {"languages": ["lua"]}, "sync": "line"},
                {"name": "同步文件", "sync": "file"},
                {"name": "写错", "sync": "page"},
                {"name": "又同步又拷贝", "sync": "line", "copy": {"to": "D:/Deploy"}}
            ]}"#,
        );
        assert_eq!(parsed.commands.len(), 2);
        assert_eq!(parsed.commands[0].op, Op::Sync(SyncScope::Line));
        assert_eq!(parsed.commands[1].op, Op::Sync(SyncScope::File));
    }

    #[test]
    fn parses_localize_hints() {
        // 不写、写成 false、写成别的：都不提示。
        assert_eq!(parse_project_ext("{}").localize, None);
        assert_eq!(parse_project_ext(r#"{"localize": false}"#).localize, None);
        assert_eq!(parse_project_ext(r#"{"localize": "x"}"#).localize, None);

        // true：全按默认值（同 ECODEV 插件）。
        let defaults = parse_project_ext(r#"{"localize": true}"#).localize.unwrap();
        assert_eq!(defaults.csv, None);
        assert!(defaults.functions.iter().any(|name| name == "UIShowTips:2"));
        assert!(defaults.keywords.iter().any(|word| word == "txt"));
        assert_eq!(defaults.max_length, 40);

        // 对象：写法覆盖默认值。
        let custom = parse_project_ext(
            r#"{"localize": {"csv": "a.csv", "functions": ["A", "B:2"], "keywords": ["k"], "maxLength": 20}}"#,
        )
        .localize
        .unwrap();
        assert_eq!(custom.csv.as_deref(), Some("a.csv"));
        assert_eq!(custom.functions, ["A", "B:2"]);
        assert_eq!(custom.keywords, ["k"]);
        assert_eq!(custom.max_length, 20);

        // 空列表、空文字、超出范围的数：按默认值或最近的端点。
        let plain = parse_project_ext(
            r#"{"localize": {"csv": " ", "functions": [], "keywords": [], "maxLength": 500}}"#,
        )
        .localize
        .unwrap();
        assert_eq!(plain.csv, None);
        assert_eq!(plain.functions.len(), 5);
        assert_eq!(plain.keywords.len(), 11);
        assert_eq!(plain.max_length, 200);
        let short = parse_project_ext(r#"{"localize": {"maxLength": 1}}"#)
            .localize
            .unwrap();
        assert_eq!(short.max_length, 10);
    }

    #[test]
    fn entries_that_cannot_be_understood_are_skipped() {
        let text = r#"{
            "links": [
                { "file": "{1}" },
                { "pattern": "x", "file": " " },
                { "pattern": "x" },
                "不是规则",
            ],
            "commands": [
                { "copy": { "to": "D:/Deploy" } },
                { "name": "没有动作" },
                { "name": " ", "copy": { "to": "D:/Deploy" } },
                { "name": "动作无法理解", "copy": "D:/Deploy" },
                { "name": "语言无法理解", "when": ["lua"], "copy": { "to": "D:/Deploy" } },
                { "name": "又拷又运行", "copy": { "to": "D:/Deploy" }, "run": "echo 1" },
                { "name": "空命令", "run": " " },
            ],
            "unknown": 1,
        }"#;
        let parsed = parse_project_ext(text);
        assert!(parsed.links.is_empty());
        assert_eq!(parsed.commands.len(), 1);
        // `when` 里没有可用的语言时不限语言。
        assert_eq!(parsed.commands[0].name, "语言无法理解");
        assert_eq!(parsed.commands[0].languages, None);
    }

    #[test]
    fn text_that_is_not_json_has_nothing() {
        assert_eq!(parse_project_ext("不是 JSON"), ProjectExt::default());
        assert_eq!(parse_project_ext("[1, 2]"), ProjectExt::default());
        assert_eq!(parse_project_ext("{}"), ProjectExt::default());
    }

    #[test]
    fn commands_without_usable_menus_are_palette_only() {
        let text = r#"{
            "commands": [
                { "name": "a", "menus": ["别处"], "copy": { "to": "D:/Deploy" } },
                { "name": "b", "menus": "tab", "copy": { "to": "D:/Deploy" } },
                { "name": "c", "copy": { "to": "D:/Deploy" } },
            ]
        }"#;
        let parsed = parse_project_ext(text);
        assert_eq!(parsed.commands[0].menus, []);
        assert_eq!(parsed.commands[1].menus, []);
        assert_eq!(parsed.commands[2].menus, []);
    }

    #[test]
    fn a_missing_file_loads_nothing() {
        let dir = std::env::temp_dir().join(format!("winc-ext-{}", std::process::id()));
        assert_eq!(load_project_ext(&dir), ProjectExt::default());
        assert!(project_ext_path(&dir).ends_with(".winc/ext.json"));
    }
}
