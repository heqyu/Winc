//! 提交说明到网页链接的规则：Git 日志的提交右键菜单据此列出「打开对应的网页」。
//!
//! 内置 TAPD 的缺陷（`--bug=`）和需求（`--story=`）两条默认规则；项目可以在根目录的
//! `.winc/commit-links.json`（JSONC）里声明自己的规则，与内置规则合并：前缀相同的项目规则
//! 覆盖内置的，其余的排在后面。文件不存在或无法解析时只用内置规则。
//!
//! 文件内容的写法（`links` 中的每一项是一条规则）：
//!
//! ```jsonc
//! {
//!     // 提交说明中的前缀和打开的网页地址；{id} 是前缀后面的数字，{short} 是它的最后 9 位。
//!     "links": [
//!         { "prefix": "--bug=", "url": "https://tapd.woa.com/r/t?id={id}&type=bug" },
//!         { "prefix": "--task=", "url": "https://task.example.com/{id}" }
//!     ]
//! }
//! ```

use std::path::{Path, PathBuf};

use crate::json::Json;

/// 一条提交链接规则：说明中的前缀和对应的网页地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitLink {
    /// 说明里要找的前缀，如 `--bug=`；区分大小写。
    pub prefix: String,
    /// 打开的网页地址：`{id}` 换成前缀之后紧跟着的数字，`{short}` 换成它的最后 9 位（TAPD
    /// 的短编号）。
    pub url: String,
}

/// 内置的默认规则：TAPD 的缺陷与需求。
fn default_links() -> Vec<CommitLink> {
    vec![
        CommitLink {
            prefix: "--bug=".to_owned(),
            url: "https://tapd.woa.com/r/t?id={id}&type=bug".to_owned(),
        },
        CommitLink {
            prefix: "--story=".to_owned(),
            url: "https://tapd.woa.com/r/t?id={id}&type=story".to_owned(),
        },
    ]
}

/// 返回项目 `root` 的提交链接规则文件（`.winc/commit-links.json`）的路径。
pub fn commit_links_path(root: &Path) -> PathBuf {
    root.join(".winc").join("commit-links.json")
}

/// 读取项目 `root` 的提交链接规则，与内置的默认规则合并（前缀相同的项目规则覆盖内置的）。
///
/// 文件不存在或无法解析时只用内置规则；与配置文件相同，无法理解就视为没写，不报告原因。
pub fn load_commit_links(root: &Path) -> Vec<CommitLink> {
    let links = default_links();
    match std::fs::read_to_string(commit_links_path(root)) {
        Ok(text) => merge_links(links, parse_commit_links(&text)),
        Err(_) => links,
    }
}

/// 项目规则 `custom` 与内置规则 `links` 合并：前缀相同的项目规则覆盖内置的，其余的排在后面。
fn merge_links(mut links: Vec<CommitLink>, custom: Vec<CommitLink>) -> Vec<CommitLink> {
    for rule in custom {
        match links.iter_mut().find(|l| l.prefix == rule.prefix) {
            Some(at) => *at = rule,
            None => links.push(rule),
        }
    }
    links
}

/// 解析规则文件的内容 `text`：`{"links": [{"prefix": "--bug=", "url": "…"}, …]}`，JSONC。
///
/// 没有写出前缀和网址、前缀或网址是空白的项跳过。
pub fn parse_commit_links(text: &str) -> Vec<CommitLink> {
    let Some((json, _)) = Json::parse_jsonc(text) else {
        return Vec::new();
    };
    let Some(items) = json.get("links").and_then(Json::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let prefix = item.get("prefix")?.as_str()?.trim().to_owned();
            let url = item.get("url")?.as_str()?.trim().to_owned();
            (!prefix.is_empty() && !url.is_empty()).then_some(CommitLink { prefix, url })
        })
        .collect()
}

/// 返回说明 `subject` 按 `link` 算出的网页地址。
///
/// 在说明里找前缀（第一次出现处），取其后紧跟着的一串数字作为编号；没有编号时返回 `None`。
/// 编号最长取 32 位：常见的编号远短于此，多取只会把误写进说明的长数字串带进网址。
pub fn commit_link_url(link: &CommitLink, subject: &str) -> Option<String> {
    let rest = subject.split_once(link.prefix.as_str())?.1;
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let digits = digits.min(32);
    let id = &rest[..digits];
    // TAPD 的短编号是长编号的最后 9 位；编号本身不超过 9 位时两者相同。
    let short = if id.len() > 9 {
        &id[id.len() - 9..]
    } else {
        id
    };
    Some(link.url.replace("{id}", id).replace("{short}", short))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_tapd_urls_from_commit_subjects() {
        let links = default_links();
        assert_eq!(
            commit_link_url(&links[0], "--bug=1020360302166064680 修复了登录按钮"),
            Some("https://tapd.woa.com/r/t?id=1020360302166064680&type=bug".to_owned())
        );
        assert_eq!(
            commit_link_url(&links[1], "--story=13941086-[4.6.0][编译] 新增运营埋点"),
            Some("https://tapd.woa.com/r/t?id=13941086&type=story".to_owned())
        );
        // 前缀不在说明开头、编号后面紧跟其他文字时同样取到。
        assert_eq!(
            commit_link_url(&links[0], "修复登录 --bug=166064680 待测"),
            Some("https://tapd.woa.com/r/t?id=166064680&type=bug".to_owned())
        );
    }

    #[test]
    fn subjects_without_a_number_have_no_link() {
        let links = default_links();
        assert_eq!(commit_link_url(&links[0], "--bug= 修复了登录按钮"), None);
        assert_eq!(commit_link_url(&links[0], "修复了登录按钮"), None);
        // `--bug=` 不是 `--bugfix=` 的一部分：取不到编号。
        assert_eq!(commit_link_url(&links[0], "--bugfix=166064680 修复"), None);
    }

    #[test]
    fn the_short_id_is_the_last_nine_digits() {
        let link = CommitLink {
            prefix: "--bug=".to_owned(),
            url: "https://tapd.woa.com/r/t?id={short}&type=bug".to_owned(),
        };
        assert_eq!(
            commit_link_url(&link, "--bug=1020360302166064680 修复"),
            Some("https://tapd.woa.com/r/t?id=166064680&type=bug".to_owned())
        );
        // 编号本身不超过 9 位时 `{short}` 与 `{id}` 相同。
        assert_eq!(
            commit_link_url(&link, "--bug=166064680 修复"),
            Some("https://tapd.woa.com/r/t?id=166064680&type=bug".to_owned())
        );
    }

    #[test]
    fn parses_the_project_rules() {
        let text = r#"{
            // 项目的提交规则；没写网址、前缀或网址为空白的项跳过。
            "links": [
                { "prefix": "--bug=", "url": " https://jira.example.com/browse/{id} " },
                { "prefix": "--task=", "url": "https://task.example.com/{id}" },
                { "prefix": "--story=" },
                { "prefix": "", "url": "https://task.example.com/{id}" },
            ]
        }"#;
        let parsed = parse_commit_links(text);
        assert_eq!(
            parsed,
            vec![
                CommitLink {
                    prefix: "--bug=".to_owned(),
                    url: "https://jira.example.com/browse/{id}".to_owned(),
                },
                CommitLink {
                    prefix: "--task=".to_owned(),
                    url: "https://task.example.com/{id}".to_owned(),
                },
            ]
        );
        // 不是 JSON 时没有规则。
        assert!(parse_commit_links("不是 JSON").is_empty());
    }

    #[test]
    fn project_rules_override_the_builtins_of_the_same_prefix() {
        let builtin = default_links();
        let custom = vec![CommitLink {
            prefix: "--bug=".to_owned(),
            url: "https://jira.example.com/browse/{id}".to_owned(),
        }];
        let merged = merge_links(builtin, custom);
        assert_eq!(merged.len(), 2);
        // 同一前缀的项目规则覆盖内置的，位置仍在最前；其余的内置规则保留。
        assert_eq!(merged[0].url, "https://jira.example.com/browse/{id}");
        assert_eq!(merged[1].prefix, "--story=");
    }
}
