//! 项目扩展（`.winc/ext.json`，写法见 [`winc_config::parse_project_ext`]）：打开的目录自带的文字
//! 链接规则和右键菜单命令，只对写了这个文件的目录生效。
//!
//! 规则文件变化后重新读取（[`App::load_project_ext`]）：弹出右键菜单、打开链接时读取，按住打开
//! 链接的修饰键时随鼠标移动读取。打开的目录在远端主机上时不读取：界面线程上不访问远端文件。
//!
//! 链接规则排在源代码自带的几种链接之后（[`App::text_link_at`]）：命中后 ⌘ 单击、右键的「打开
//! 链接」都能打开，指向文件的跳到指定的行。命令出现在命令面板（`Ctrl+Shift+P`）里，作用于当前
//! 文件；写了 `menus` 的还出现在右键菜单的末尾，见 `commands`。

mod commands;

use std::ops::Range;
use std::path::{Path, PathBuf};

use regex::{Captures, Regex};
use winc_backend::fs::Stamp;
use winc_config::LinkTarget;
use winc_editor::links::{Link, Target};
use winc_i18n::t;

use super::*;
use crate::app::input::palette::{needle, rate};

pub(crate) use commands::Approved;

/// 编译好的一条链接规则：正则和它指向哪里。
struct Rule {
    regex: Regex,
    target: LinkTarget,
}

/// 打开目录的项目扩展：链接规则和命令。
#[derive(Default)]
pub(crate) struct ProjectExt {
    /// 规则文件的路径；没有打开的目录，或它在远端主机上时为 `None`。
    path: Option<PathBuf>,
    /// 读到规则时文件的修改时间和大小；文件不存在时为 `None`。
    stamp: Option<(Option<Stamp>, u64)>,
    /// 链接规则。
    links: Vec<Rule>,
    /// 命令面板和右键菜单中的命令。
    commands: Vec<commands::Command>,
    /// 本地化提示的规则（`localize` 一节）；没写时为 `None`。
    localize: Option<winc_config::Localize>,
}

/// 命令面板里项目命令的行号接在面板自带的命令之后（`palette()` 的长度起）。
pub(in crate::app) fn project_palette_hit(base: usize, index: usize) -> usize {
    base + index
}

/// 命令面板中第 `hit` 行对应的项目命令序号；这一行不是项目命令时返回 `None`。
pub(in crate::app) fn project_palette_command(base: usize, hit: usize) -> Option<usize> {
    hit.checked_sub(base)
}

impl ProjectExt {
    /// 记录用户是否同意过命令 `name` 清空目标目录时用的键：规则文件的路径加命令的名字。
    fn key(&self, name: &str) -> PathBuf {
        let mut key = self.path.clone().unwrap_or_default().into_os_string();
        key.push(std::path::MAIN_SEPARATOR_STR);
        key.push(name);
        PathBuf::from(key)
    }
}

impl App {
    /// 命令面板里列出的项目命令：不作用在文件上的总是列出；作用在文件上的只列当前文件适用
    /// （`when.languages`）的那些。查询不为空时还要在名字里匹配。返回的行号见 [`project_palette_hit`]。
    pub(in crate::app) fn project_palette_hits(&mut self, query: &str) -> Vec<usize> {
        self.load_project_ext();
        let file = self
            .editor
            .active()
            .and_then(|doc| self.document_file_target(doc.id));
        let needle = needle(query);
        let base = self.overlays.picker.project_base;
        (0..self.project_ext.commands.len())
            .filter(|&index| {
                self.project_ext.commands.get(index).is_some_and(|command| {
                    let matched = needle.is_empty() || rate(&needle, &command.name).is_some();
                    let applies = match command.needs_file() {
                        true => file.is_some_and(|file| command.applies_to(file)),
                        false => true,
                    };
                    matched && applies
                })
            })
            .map(|index| project_palette_hit(base, index))
            .collect()
    }

    /// 命令面板中第 `hit` 行的项目命令的名字；这一行是面板自带的命令时返回 `None`。
    pub(crate) fn project_palette_title(&self, hit: usize) -> Option<String> {
        let index = project_palette_command(self.overlays.picker.project_base, hit)?;
        Some(self.project_ext.commands.get(index)?.name.clone())
    }

    /// 从命令面板执行第 `index` 条项目命令：作用在文件上的作用于当前文件，其余的不带文件运行。
    pub(in crate::app) fn run_palette_project_command(&mut self, index: usize) {
        self.load_project_ext();
        let Some(command) = self.project_ext.commands.get(index) else {
            return;
        };
        let files = match command.needs_file() {
            true => match self
                .editor
                .active()
                .and_then(|doc| self.document_file_target(doc.id))
            {
                Some(path) => vec![path.to_path_buf()],
                None => return,
            },
            false => Vec::new(),
        };
        self.start_project_command(index, files);
    }
}

impl App {
    /// 读取打开目录的项目扩展（`.winc/ext.json`）：换了打开的目录，或文件在上次读取之后变了时
    /// 重新读取。
    ///
    /// 无法使用的项（正则写错、拷贝的目标目录不是绝对路径或与打开的目录重叠……）跳过，原因写在
    /// 标准错误输出中，并在角落提示跳过了几项。
    pub(in crate::app) fn load_project_ext(&mut self) {
        let root = self.editor.root().map(Path::to_path_buf);
        let path = root
            .as_deref()
            .filter(|root| !winc_backend::is_remote(root))
            .map(winc_config::project_ext_path);
        if self.project_ext.path != path {
            // 换了打开的目录：之前读到的规则不再适用。
            self.project_ext = ProjectExt {
                path,
                ..Default::default()
            };
            self.sync_localize_rules();
        }
        let Some(path) = self.project_ext.path.clone() else {
            return;
        };
        let stamp = winc_backend::fs::metadata(&path)
            .ok()
            .map(|meta| (meta.modified, meta.len));
        if stamp == self.project_ext.stamp {
            return;
        }
        self.project_ext.stamp = stamp;
        // 有规则文件的路径就有打开的目录。
        let Some(root) = root.as_deref() else {
            return;
        };
        let (links, commands, localize, problems) = read(&path, root);
        if !problems.is_empty() {
            for problem in &problems {
                eprintln!("winc: .winc/ext.json：{problem}");
            }
            self.notify(
                NoticeKind::Warning,
                t!("workspace-project-ext-invalid", count = problems.len()),
            );
        }
        self.project_ext.links = links;
        self.project_ext.commands = commands;
        self.project_ext.localize = localize;
        self.sync_localize_rules();
    }

    /// 项目扩展里的本地化提示规则（`localize` 一节）；没写时返回 `None`。
    pub(in crate::app) fn localize_config(&self) -> Option<&winc_config::Localize> {
        self.project_ext.localize.as_ref()
    }

    /// 返回一行文字 `line` 中第 `col` 列（字符，从 0 起）所在的、项目扩展链接规则的一处匹配：
    /// 它的范围、地址，以及指向文件时的行号（从 1 起）。指向文件的规则只在文件存在时才算链接。
    pub(in crate::app) fn project_link_at(
        &self,
        line: &str,
        col: usize,
    ) -> Option<(Link, Option<usize>)> {
        self.project_ext.links.iter().find_map(|rule| {
            let caps = rule
                .regex
                .captures_iter(line)
                .find(|caps| columns(caps, line).is_some_and(|cols| cols.contains(&col)))?;
            let (address, at) = match &rule.target {
                LinkTarget::File { path, line } => {
                    let file = self.project_file(&expand(path, |name| group(name, &caps))?)?;
                    let at = line
                        .as_deref()
                        .and_then(|line| expand(line, |name| group(name, &caps)))
                        .and_then(|line| line.trim().parse::<usize>().ok())
                        .filter(|at| *at > 0);
                    (file.to_string_lossy().into_owned(), at)
                }
                LinkTarget::Url(url) => (expand(url, |name| group(name, &caps))?, None),
            };
            Some((
                Link {
                    cols: columns(&caps, line)?,
                    target: Target::Address(address),
                },
                at,
            ))
        })
    }

    /// 返回链接规则指向的文件：相对路径按打开的目录解析，绝对路径原样使用；文件不存在时返回
    /// `None`。
    fn project_file(&self, path: &str) -> Option<PathBuf> {
        // 与其他来自文字的路径一样不访问 `\\主机\共享`：查看它是否存在就会连上那台主机。
        if winc_backend::names_host(path) {
            return None;
        }
        let path = Path::new(path);
        let file = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.editor.root()?.join(path)
        };
        self.may_be_file(&file).then_some(file)
    }

    /// 打开项目扩展的链接规则指向的文件 `path` 的第 `at` 行（从 1 起）；文件已不存在时返回
    /// `false`。
    pub(in crate::app) fn open_project_link_file(&mut self, path: &str, at: usize) -> bool {
        let path = Path::new(path);
        if !self.may_be_file(path) {
            return false;
        }
        self.open_path(path);
        self.jump_to(at - 1, 0, 0);
        true
    }
}

/// 读取并解析项目 `root` 的规则文件 `path`：返回编译好的链接规则、解析出的命令，以及无法使用的
/// 各项的说明。
/// 读取并解析项目 `root` 的规则文件 `path`：返回编译好的链接规则、解析出的命令、本地化提示的
/// 规则，以及无法使用的各项的说明。
fn read(
    path: &Path,
    root: &Path,
) -> (
    Vec<Rule>,
    Vec<commands::Command>,
    Option<winc_config::Localize>,
    Vec<String>,
) {
    let Ok(text) = winc_backend::fs::read_to_string(path) else {
        return Default::default();
    };
    let ext = winc_config::parse_project_ext(&text);
    let mut problems = Vec::new();
    let links = ext
        .links
        .into_iter()
        .filter_map(|rule| match Regex::new(&rule.pattern) {
            Ok(regex) => Some(Rule {
                regex,
                target: rule.target,
            }),
            Err(e) => {
                problems.push(format!("links: /{}/：{e}", rule.pattern));
                None
            }
        })
        .collect();
    let commands = ext
        .commands
        .into_iter()
        .filter_map(|command| match commands::plan(&command, root) {
            Ok(command) => Some(command),
            Err(reason) => {
                problems.push(format!("commands: {}：{reason}", command.name));
                None
            }
        })
        .collect();
    (links, commands, ext.localize, problems)
}

/// 返回正则的一处匹配 `caps` 在 `line` 中的范围（字符，从 0 起）；空的匹配和不在字符边界上的
/// 匹配返回 `None`。
fn columns(caps: &Captures<'_>, line: &str) -> Option<Range<usize>> {
    let matched = caps.get(0)?;
    if matched.as_str().is_empty() {
        return None;
    }
    let start = line.get(matched.start()..matched.end())?;
    let from = line[..matched.start()].chars().count();
    Some(from..from + start.chars().count())
}

/// `run` 命令里可以写的占位符（`{名字}`）；各自换成什么见 `commands.rs` 的 `Command::line`。
const PLACEHOLDERS: &[&str] = &[
    "file",
    "name",
    "dir",
    "relative",
    "relativeDir",
    "root",
    "selected",
    "line",
    "column",
];

/// `run` 的写法 `template` 里有没有用到文件的信息：除了 `{root}`，其余占位符都只在有文件时才有值。
fn needs_file(template: &str) -> bool {
    let mut found = false;
    expand(template, |name| {
        found |= name != "root";
        Some(String::new())
    });
    found
}

/// 把 `template` 中的 `{名字}` 换成 `fill` 给出的文字，其余文字原样保留；`fill` 对某个名字返回
/// `None` 时整个替换失败。
fn expand(template: &str, mut fill: impl FnMut(&str) -> Option<String>) -> Option<String> {
    if !template.contains('{') {
        return Some(template.to_owned());
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at + 1..].find('}') else {
            break;
        };
        let name = &rest[at + 1..at + 1 + end];
        rest = &rest[at + end + 2..];
        out.push_str(&fill(name)?);
    }
    out.push_str(rest);
    Some(out)
}

/// 正则的一处匹配 `caps` 里名为 `name` 的占位符换成的文字：`{n}` 是第 `n` 个捕获组（`{0}` 是整个
/// 匹配），没有这个捕获组或它在这一处匹配里没有内容时返回 `None`；不是序号的名字原样保留。
fn group(name: &str, caps: &Captures<'_>) -> Option<String> {
    match name.parse::<usize>() {
        Ok(n) => caps.get(n).map(|matched| matched.as_str().to_owned()),
        Err(_) => Some(format!("{{{name}}}")),
    }
}

/// 返回 `template` 的占位符中不在 `known` 里的最后一个名字；都认识时返回 `None`。
fn unknown_placeholder(template: &str, known: &[&str]) -> Option<String> {
    let mut unknown = None;
    expand(template, |name| {
        unknown = (!known.contains(&name)).then(|| name.to_owned());
        Some(String::new())
    });
    unknown
}

#[cfg(test)]
mod tests;
