//! 本地化提示（`.winc/ext.json` 的 `localize` 一节）：在 Lua 代码里找出本地化 ID，在 ID 后面写出
//! 译文（内联提示，顶开后面的文字，同语言服务器的提示）。
//!
//! 规则在读取项目扩展时接通（[`App::sync_localize_rules`]），本地化表（CSV）按修改时间和大小缓存；
//! 提示按可见行算好放进文档（[`Document::set_extra_inlays`]），编辑之后重算。打开目录在远端主机
//! 上时不找表。
//!
//! ID 的写法同 ECODEV 插件：配置的函数调用中指定参数位置的数字（`GetLocalizeResStr(123456)`、
//! `UIShowTips(123456, 2)` 配成 `UIShowTips:2`），或变量名含配置的关键词、值为三位以上的数字
//! （`local textId = 123456`）。`--` 注释里的不算；行尾的注释已经是这些译文时不再显示。

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use regex::Regex;
use winc_backend::fs::Stamp;
use winc_config::{Localize, SyncScope};
use winc_editor::{Document, EXTRA_SERVER, Inlay};
use winc_i18n::t;
use winc_lsp::{InlayHint, Position};

use super::*;

/// 不写 `localize.csv` 时在打开的目录及其上 [`SEARCH_UP`] 层中查找的本地化表。
const TABLE_PATH: &str = "Source/xls/Back_Csv/LocalizeRes.csv";
/// 向上查找的层数。
const SEARCH_UP: usize = 5;
/// 超过这么多字的文档不找 ID（通常是生成的大文件）。
const MAX_CHARS: usize = 2_000_000;
/// 一行里多处命中的译文之间的分隔，同行内注释的写法。
const JOIN: &str = "；";
/// 算提示的可见范围按这么多行取整：小幅滚动不重算。
const CHUNK: usize = 20;
/// 可见范围上下各多算的行数。
const MARGIN: usize = 20;

/// 编译好的规则。
struct Rules {
    /// 函数调用：第 1 组是函数名，第 2 组是括号里的内容。
    calls: Regex,
    /// 各函数名及其 ID 所在的参数位置（从 1 起）。
    functions: Vec<(String, usize)>,
    /// 变量赋值：第 1 组是数字。
    assigns: Option<Regex>,
    /// 提示最多显示的字符数。
    max_length: usize,
}

/// 读好的本地化表。
struct Table {
    path: PathBuf,
    stamp: Option<(Option<Stamp>, u64)>,
    /// ID → 译文的第一行。
    texts: HashMap<String, String>,
}

/// 本地化提示的状态。
#[derive(Default)]
pub(crate) struct Localization {
    /// 编译好的规则；没写 `localize` 一节时是 `None`。
    rules: Option<Rules>,
    /// 当前规则的写法，用来判断规则是否变了。
    config: Option<Localize>,
    /// 本地化表；读不到时是 `None`，空表（文件里没有可用的项）是 `Some`。
    table: Option<Table>,
    /// 上次放好提示的文档、版本号、行范围和当时的提示变化计数。
    applied: Option<(DocumentId, u64, Range<usize>, u64)>,
    /// 现在放着了提示的文档。
    shown: Option<DocumentId>,
}

impl Rules {
    /// 按配置编译规则；没有可用的函数时返回 `None`。
    fn new(config: &Localize) -> Option<Self> {
        let functions: Vec<(String, usize)> = config
            .functions
            .iter()
            .filter_map(|raw| {
                let (name, index) = raw.split_once(':').unwrap_or((raw, "1"));
                let name = name.trim();
                let index = (index.trim().parse::<usize>().ok())
                    .filter(|index| *index >= 1)
                    .unwrap_or(1);
                (!name.is_empty()).then(|| (name.to_owned(), index))
            })
            .collect();
        if functions.is_empty() {
            return None;
        }
        let names = (functions.iter())
            .map(|(name, _)| regex::escape(name))
            .collect::<Vec<_>>()
            .join("|");
        let calls = Regex::new(&format!(r"(?:[A-Za-z_]\w*[.:])?\b({names})\s*\(([^)]*)\)")).ok()?;
        let assigns = match config.keywords.is_empty() {
            true => None,
            false => {
                let words = (config.keywords.iter())
                    .map(|word| regex::escape(word))
                    .collect::<Vec<_>>()
                    .join("|");
                Regex::new(&format!(
                    r"(?i)(?:local\s+)?(?:[A-Za-z_]\w*\s*\.\s*)*[A-Za-z0-9_]*(?:{words})\w*\s*=\s*(\d{{3,}})"
                ))
                .ok()
            }
        };
        Some(Self {
            calls,
            functions,
            assigns,
            max_length: config.max_length,
        })
    }

    /// 一行里的本地化提示：每处 ID 一个（译文按 `maxLength` 截短），位置是 ID 末尾的字符偏移
    /// （行内，从 0 起）；行尾的注释已经是这些译文时一处也没有。
    fn hints(&self, line: &str, texts: &HashMap<String, String>) -> Vec<(usize, String)> {
        let (comment, found) = self.matches(line, texts);
        if found.is_empty() {
            return Vec::new();
        }
        let joined = (found.iter())
            .map(|(_, text)| *text)
            .collect::<Vec<_>>()
            .join(JOIN);
        // 行尾的注释已经是这些译文（ECODEV 插件的「同步注释」写下的那种）时不再重复显示。
        if let Some(at) = comment
            && normalize(&line[at + 2..]) == normalize(&joined)
        {
            return Vec::new();
        }
        (found.into_iter())
            .map(|(at, text)| (at, capped(text.to_owned(), self.max_length)))
            .collect()
    }

    /// 一行里的本地化译文（完整，不截短）及各自在行内的位置（ID 末尾的字符偏移），以及 `--` 注释
    /// 的起始字节位置。
    fn matches<'a>(
        &self,
        line: &'a str,
        texts: &'a HashMap<String, String>,
    ) -> (Option<usize>, Vec<(usize, &'a str)>) {
        let comment = comment_start(line);
        let code = &line[..comment.unwrap_or(line.len())];
        let mut found: Vec<(usize, &str)> = Vec::new();
        for caps in self.calls.captures_iter(code) {
            let Some(name) = caps.get(1) else {
                continue;
            };
            let Some((_, index)) = self
                .functions
                .iter()
                .find(|(function, _)| function == name.as_str())
            else {
                continue;
            };
            let Some(args) = caps.get(2) else {
                continue;
            };
            // 第 `index` 个参数在括号内容里的起点（按逗号分开，与插件相同）。
            let mut start = 0;
            let mut target = None;
            for (nth, arg) in args.as_str().split(',').enumerate() {
                if nth + 1 == *index {
                    target = Some((start, arg));
                    break;
                }
                start += arg.len() + 1;
            }
            let Some((start, arg)) = target else {
                continue;
            };
            let Some((from, to)) = numeric_id(arg) else {
                continue;
            };
            let end = args.start() + start + to;
            let at = code[..end].chars().count();
            push_hint(&mut found, texts, &arg[from..to], at);
        }
        if let Some(assigns) = &self.assigns {
            for caps in assigns.captures_iter(code) {
                if let Some(id) = caps.get(1) {
                    let at = code[..id.end()].chars().count();
                    push_hint(&mut found, texts, id.as_str(), at);
                }
            }
        }
        (comment, found)
    }

    /// 一行的译文（完整，写进注释用）：多个 ID 的译文用 [`JOIN`] 连起来；没有时返回 `None`。
    fn expected(&self, line: &str, texts: &HashMap<String, String>) -> Option<String> {
        let (_, found) = self.matches(line, texts);
        (!found.is_empty()).then(|| {
            (found.iter())
                .map(|(_, text)| *text)
                .collect::<Vec<_>>()
                .join(JOIN)
        })
    }
}

impl App {
    /// 按项目扩展里的 `localize` 一节接通规则；规则变了时丢掉缓存的表。
    pub(in crate::app) fn sync_localize_rules(&mut self) {
        let config = self.localize_config().cloned();
        if self.localize.config == config {
            return;
        }
        self.localize.rules = config.as_ref().and_then(Rules::new);
        self.localize.config = config;
        self.localize.table = None;
        self.localize.applied = None;
    }

    /// 读取本地化表和知识表的规则，给当前文档的可见行放好内联提示；每帧调用。规则来自项目扩展，
    /// 先看规则文件是否变了（没变时只查一次修改时间）。
    pub(in crate::app) fn localize_tick(&mut self) {
        self.load_project_ext();
        self.load_localize_table();
        self.refresh_localize_inlays();
    }

    /// 按可见行算好本地化提示，放进文档的内联提示（在 ID 后面，顶开后面的文字）。版本号、行范围
    /// 和提示都没变时不重算。
    fn refresh_localize_inlays(&mut self) {
        let active = self.editor.active().map(|doc| doc.id);
        // 换了一个文档：把上一个文档里的提示清掉。
        if self.localize.shown != active {
            self.clear_localize_inlays();
            self.localize.shown = active;
        }
        let Some(id) = active else {
            return;
        };
        let need = self.localize.rules.is_some()
            && self.localize.table.is_some()
            && self.editor.active().is_some_and(Self::localize_scans);
        if !need {
            self.clear_localize_inlays();
            return;
        }
        let rows = self.visible_lines();
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        let count = doc.text().line_count();
        let first = doc.line_of_row(doc.scroll_line.max(0.0).floor() as usize);
        let last = doc.line_of_row(doc.scroll_line.max(0.0) as usize + rows);
        let from = (first / CHUNK) * CHUNK;
        let to = ((last + 1 + MARGIN).div_ceil(CHUNK)) * CHUNK;
        let want = from..to.min(count);
        let (revision, epoch) = (doc.revision, doc.inlay_epoch());
        let cached = self.localize.applied.as_ref();
        if cached.is_some_and(|&(applied, applied_revision, ref range, applied_epoch)| {
            applied == id
                && applied_revision == revision
                && *range == want
                && applied_epoch == epoch
        }) {
            return;
        }
        let (Some(rules), Some(table)) =
            (self.localize.rules.as_ref(), self.localize.table.as_ref())
        else {
            return;
        };
        let mut inlays = Vec::new();
        for line in want.clone() {
            let start = doc.text().line_start(line);
            let Some(content) = doc.text_range(start, start + doc.text().line_len(line)) else {
                continue;
            };
            for (at, text) in rules.hints(&content, &table.texts) {
                let mut hint = InlayHint::new(Position { line, character: 0 }, text);
                hint.padding_left = true;
                hint.padding_right = true;
                inlays.push(Inlay::new(start + at, hint, EXTRA_SERVER));
            }
        }
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        let changed = doc.set_extra_inlays(want.clone(), inlays);
        let (revision, epoch) = (doc.revision, doc.inlay_epoch());
        self.localize.applied = Some((id, revision, want, epoch));
        if changed {
            self.request_redraw();
        }
    }

    /// 去掉项目扩展放的内联提示。
    fn clear_localize_inlays(&mut self) {
        self.localize.applied = None;
        let Some(id) = self.localize.shown else {
            return;
        };
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        doc.clear_extra_inlays();
        self.request_redraw();
    }

    /// 测试用：第 `line` 行现有的本地化提示（内联提示的文字，多处的用 [`JOIN`] 连起来）。
    #[cfg(test)]
    pub(crate) fn localize_hint(&self, doc: &Document, line: usize) -> Option<String> {
        let texts: Vec<String> = (doc.inlays(line..line + 1))
            .map(|(inlay, _)| inlay.hint.text())
            .collect();
        (!texts.is_empty()).then(|| texts.join(JOIN))
    }

    /// 文档是否找本地化 ID：有文字的 Lua 文档，且不太大。
    fn localize_scans(doc: &Document) -> bool {
        doc.shows_text()
            && doc.highlighter.language().id == "lua"
            && doc.text().end_pos() <= MAX_CHARS
    }

    /// 把本地化 ID 的译文写进行尾的 `--` 注释：`scope` 为光标所在的行或整个文档。返回（更新、
    /// 已是最新、没有本地化 ID）的行数。
    ///
    /// 一行里的多处 ID 与插件一样用 [`JOIN`] 连起来；带换行的译文取第一行。行尾已有注释时整段换成
    /// `-- 译文`，没有时在行尾补上。整次同步作为一次可撤销的修改。
    ///
    /// # Errors
    ///
    /// 没有打开的文档、文档只读、规则或本地化表还没有读好时返回原因。
    pub(in crate::app) fn sync_localize_comments(
        &mut self,
        scope: SyncScope,
    ) -> Result<(usize, usize, usize), String> {
        // 命令可能在这一帧的 tick 之前执行：先按当前的状态读一次规则和表。
        self.localize_tick();
        let (updated, unchanged, skipped, applied) = {
            let App {
                editor, localize, ..
            } = self;
            let Some(doc) = editor.active_mut() else {
                return Err(t!("editor-no-open-file").to_owned());
            };
            if let Some(reason) = doc.readonly_reason() {
                return Err(reason.to_owned());
            }
            let (Some(rules), Some(table)) = (localize.rules.as_ref(), localize.table.as_ref())
            else {
                return Err(t!("editor-localize-no-table").to_owned());
            };
            let lines: Vec<usize> = match scope {
                SyncScope::Line => vec![doc.text().line_of(doc.selection.head)],
                SyncScope::File => (0..doc.text().line_count()).collect(),
            };
            let mut changes = Vec::new();
            let (mut updated, mut unchanged, mut skipped) = (0, 0, 0);
            for line in lines {
                let start = doc.text().line_start(line);
                let end = start + doc.text().line_len(line);
                let Some(content) = doc.text_range(start, end) else {
                    skipped += 1;
                    continue;
                };
                let Some(expected) = rules.expected(&content, &table.texts) else {
                    skipped += 1;
                    continue;
                };
                match comment_start(&content) {
                    Some(at) => {
                        if normalize(&content[at + 2..]) == normalize(&expected) {
                            unchanged += 1;
                            continue;
                        }
                        changes.push(winc_core::Change {
                            start: start + content[..at].chars().count(),
                            removed: content[at..].to_owned(),
                            inserted: format!("-- {expected}"),
                        });
                    }
                    None => changes.push(winc_core::Change {
                        start: end,
                        removed: String::new(),
                        inserted: format!(" -- {expected}"),
                    }),
                }
                updated += 1;
            }
            let applied = !changes.is_empty();
            if applied {
                // 选区按原来的顺序跟着移动，修改按倒序应用（位置都按修改前的文档算）。
                let after = winc_core::edit::shift_selection(doc.selection, &changes);
                changes.reverse();
                doc.apply(winc_core::Transaction::new(
                    changes,
                    doc.selection,
                    after,
                    winc_core::EditKind::Other,
                ));
            }
            (updated, unchanged, skipped, applied)
        };
        if applied {
            self.request_redraw();
        }
        Ok((updated, unchanged, skipped))
    }

    /// 找到本地化表，按修改时间和大小缓存；换了文件或文件变了时重新解析。
    fn load_localize_table(&mut self) {
        let Some(config) = self.localize.config.clone() else {
            return;
        };
        let Some(path) = self.localize_table_path(&config) else {
            self.localize.table = None;
            return;
        };
        let stamp = winc_backend::fs::metadata(&path)
            .ok()
            .map(|meta| (meta.modified, meta.len));
        let cached = self.localize.table.as_ref();
        if cached.is_some_and(|table| table.path == path && table.stamp == stamp) {
            return;
        }
        let texts = winc_backend::fs::read_to_string(&path)
            .map(|text| parse_table(&text))
            .unwrap_or_default();
        self.localize.table = Some(Table { path, stamp, texts });
        // 表变了：下次按新的译文重算提示。
        self.localize.applied = None;
    }

    /// 本地化表的路径：写了 `csv` 时相对打开的目录，否则在目录及其上 [`SEARCH_UP`] 层中查找。
    /// 打开的目录在远端主机上时没有。
    fn localize_table_path(&self, config: &Localize) -> Option<PathBuf> {
        let root = self.editor.root()?;
        if winc_backend::is_remote(root) {
            return None;
        }
        if let Some(csv) = &config.csv {
            return Some(root.join(csv));
        }
        let mut dir = root;
        for _ in 0..=SEARCH_UP {
            let path = dir.join(TABLE_PATH);
            if winc_backend::fs::is_file(&path) {
                return Some(path);
            }
            dir = dir.parent()?;
        }
        None
    }
}

/// 把 ID `id` 的译文加入 `found`（按文字去重），`at` 是它在行内的位置（字符）。
fn push_hint<'a>(
    found: &mut Vec<(usize, &'a str)>,
    table: &'a HashMap<String, String>,
    id: &str,
    at: usize,
) {
    let Some(text) = table.get(id).map(String::as_str) else {
        return;
    };
    if !text.is_empty() && !found.iter().any(|(_, shown)| *shown == text) {
        found.push((at, text));
    }
}

/// 返回文字 `text` 中的第一个三位以上的数字的字节范围（前后可以有引号）。
fn numeric_id(text: &str) -> Option<(usize, usize)> {
    let mut start = None;
    for (at, c) in text.char_indices() {
        match (start, c.is_ascii_digit()) {
            (None, true) => start = Some(at),
            (Some(from), false) => {
                if at - from >= 3 {
                    return Some((from, at));
                }
                start = None;
            }
            _ => {}
        }
    }
    let from = start?;
    (text.len() - from >= 3).then_some((from, text.len()))
}

/// 返回一行 Lua 代码中 `--` 注释的起始字节位置；不在注释中时返回 `None`。引号里的 `--` 不算。
fn comment_start(line: &str) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if let Some(mark) = quote {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, _) if c == mark => quote = None,
                _ => {}
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '-' if chars.peek().is_some_and(|(_, next)| *next == '-') => return Some(at),
            _ => {}
        }
    }
    None
}

/// 把 `text` 截到 `max` 个字符，多出的以「…」结尾。
fn capped(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        return text;
    }
    let mut short = text.chars().take(max.saturating_sub(1)).collect::<String>();
    short.push('…');
    short
}

/// 比较注释用的写法：空白折叠成一个空格。
fn normalize(text: &str) -> String {
    (text.split_whitespace()).collect::<Vec<_>>().join(" ")
}

/// 解析本地化表：每项从一行开头的 `ID,` 开始，文本到下一项之前（可以跨行），取第一行。
fn parse_table(text: &str) -> HashMap<String, String> {
    // 每项的 ID、ID 所在位置和文本的起点。
    let mut entries = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some((id, _)) = trimmed.split_once(',')
            && !id.is_empty()
            && id.chars().all(|c| c.is_ascii_digit())
        {
            entries.push((id.to_owned(), offset, offset + id.len() + 1));
        }
        offset += line.len();
    }
    let mut texts = HashMap::with_capacity(entries.len());
    for (nth, (id, _, start)) in entries.iter().enumerate() {
        let end = entries.get(nth + 1).map_or(text.len(), |(_, at, _)| *at);
        let Some(first) = first_line(&text[*start..end]) else {
            continue;
        };
        texts.insert(id.clone(), first);
    }
    texts
}

/// 文字的第一行非空内容。
fn first_line(text: &str) -> Option<String> {
    (text.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests;
