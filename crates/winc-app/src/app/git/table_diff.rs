//! 表格文件的 Git 差异：读取两个版本的表格，比较单元格并按对齐后的网格显示。
//!
//! 支持 xlsx/xlsm 工作簿和 csv、tsv 等分隔符文本。读取与比较在后台线程进行，界面线程只收
//! 准备好的结果（[`PreparedDiff`]）。

use winc_editor::encoding::decode_unknown;
use winc_editor::format::Cancel;
use winc_editor::git::VersionContent;
use winc_preview::table::diff::{self, TableDiff};
use winc_preview::table::{self, Table};

use super::*;
use crate::app::diff::worktree_title;
use crate::app::git::log::short;

/// 表格差异的准备结果：比较结果与两侧的标题。
pub(crate) struct PreparedTable {
    /// 比较结果（含对齐后的显示网格）。
    pub(crate) diff: TableDiff,
    /// 左侧（旧版本）的标题。
    pub(crate) old_title: String,
    /// 右侧（新版本）的标题。
    pub(crate) new_title: String,
}

/// Git 差异后台准备好的结果：文本并排差异，或表格差异。
pub(crate) enum PreparedDiff {
    /// 文本文件的并排差异。
    Text(Box<DiffView>),
    /// 表格文件的单元格级差异。
    Table(Box<PreparedTable>),
}

/// 文件是否按表格比较：xlsx/xlsm 工作簿，或 csv、tsv 等分隔符文本。
pub(in crate::app) fn is_table_path(path: &Path) -> bool {
    table::is_workbook(path) || table::is_delimited(path)
}

/// 分隔符文本是否总是以制表符分列（tsv、tab）。
fn tabs(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    matches!(extension.as_deref(), Some("tsv" | "tab"))
}

/// 把文件内容 `bytes` 读成表格：工作簿取第一个版本的显示文字，分隔符文本按文件内容解析。
fn read_table(path: &Path, bytes: &[u8], name: &str) -> Result<Table, String> {
    if bytes.len() as u64 > table::MAX_FILE {
        return Err(t!("git-diff-too-large", name = name));
    }
    if table::is_workbook(path) {
        table::read_workbook(bytes)
            .map_err(|error| t!("git-read-file-failed", name = name, error = error))
    } else {
        let text = decode_unknown(bytes).0;
        Ok(Table {
            sheets: vec![table::read_delimited(&text, tabs(path))],
        })
    }
}

/// 把批量读到的版本内容读成表格：该版本中没有该文件时为 `None`。
fn version_table(
    content: VersionContent,
    path: &Path,
    name: &str,
) -> Result<Option<Table>, String> {
    match content {
        VersionContent::Absent => Ok(None),
        VersionContent::TooLarge(_) => Err(t!("git-diff-too-large", name = name)),
        VersionContent::Bytes(bytes) => read_table(path, &bytes, name).map(Some),
    }
}

/// 在后台准备 `old_rev` 中的 `old_path` 与 `new_rev` 中的 `new_path` 两个版本的表格差异。
///
/// `old_rev` 为 `None` 表示根提交之前（旧版本为空）。`old_path` 与 `new_path` 不同表示文件改名。
pub(in crate::app) fn prepare_revisions(
    git: &Git,
    root: &Path,
    old_rev: Option<&str>,
    old_path: &Path,
    new_rev: &str,
    new_path: &Path,
    name: &str,
) -> Result<PreparedTable, String> {
    let cancel = Cancel::default();
    let mut wanted: Vec<(&str, &Path)> = Vec::with_capacity(2);
    if let Some(rev) = old_rev {
        wanted.push((rev, old_path));
    }
    wanted.push((new_rev, new_path));
    let contents = git
        .contents_at(root, &wanted, table::MAX_FILE, &cancel)
        .map_err(|error| t!("git-read-file-failed", name = name, error = error))?;
    let mut contents = contents.into_iter();
    let old = match old_rev {
        Some(_) => version_table(contents.next().unwrap_or_default(), old_path, name)?,
        None => None,
    };
    let new = version_table(contents.next().unwrap_or_default(), new_path, name)?;
    let old_title = match (old_rev, old.is_some()) {
        (Some(rev), true) => short(rev).to_owned(),
        (Some(rev), false) => t!("git-diff-side-commit-missing", commit = short(rev)),
        (None, _) => t!("git-diff-side-before-root").to_owned(),
    };
    let new_title = if new.is_some() {
        short(new_rev).to_owned()
    } else {
        t!("git-diff-side-commit-missing", commit = short(new_rev))
    };
    let diff = diff::compare(old.as_ref(), new.as_ref());
    Ok(PreparedTable {
        diff,
        old_title,
        new_title,
    })
}

/// 在后台准备版本 `rev` 中的 `path` 与工作区中的版本的表格差异。
pub(in crate::app) fn prepare_local(
    git: &Git,
    root: &Path,
    rev: &str,
    path: &Path,
    name: &str,
) -> Result<PreparedTable, String> {
    let cancel = Cancel::default();
    let old_bytes = git
        .content_at(root, rev, path, &cancel)
        .map_err(|error| t!("git-read-file-failed", name = name, error = error))?;
    let new_bytes = match winc_backend::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(t!(
                "git-read-file-failed",
                name = name,
                error = error.to_string()
            ));
        }
    };
    let old = match old_bytes {
        Some(bytes) => Some(read_table(path, &bytes, name)?),
        None => None,
    };
    let new = match new_bytes {
        Some(bytes) => Some(read_table(path, &bytes, name)?),
        None => None,
    };
    let old_title = if old.is_some() {
        short(rev).to_owned()
    } else {
        t!("git-diff-side-commit-missing", commit = short(rev))
    };
    let new_title = if new.is_some() {
        t!("git-diff-side-worktree").to_owned()
    } else {
        t!("git-diff-side-worktree-deleted").to_owned()
    };
    let diff = diff::compare(old.as_ref(), new.as_ref());
    Ok(PreparedTable {
        diff,
        old_title,
        new_title,
    })
}

/// 在后台准备工作区文件 `path` 的表格差异。
///
/// `snapshot` 为编辑器中该文件的文字快照（已打开的分隔符文本，含未保存的修改）以及是否有
/// 未保存的修改；工作簿不从编辑器内容比较。比较的内容与文本差异相同：`kind` 决定两侧分别是
/// `HEAD`、暂存区还是工作区。
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn prepare_changes(
    git: &Git,
    root: &Path,
    path: &Path,
    snapshot: Option<&(String, bool)>,
    oid: Option<&str>,
    kind: DiffKind,
    name: &str,
) -> Result<PreparedTable, String> {
    let cancel = Cancel::default();
    let old_bytes = match kind {
        DiffKind::Unstaged => git.index_content(root, path, &cancel),
        DiffKind::Whole | DiffKind::Staged => git.head_content(root, path, &cancel),
    }
    .map_err(|error| t!("git-read-file-failed", name = name, error = error))?;
    let old = match old_bytes {
        Some(bytes) => Some(read_table(path, &bytes, name)?),
        None => None,
    };
    let new = match kind {
        DiffKind::Staged => {
            let bytes = git
                .index_content(root, path, &cancel)
                .map_err(|error| t!("git-read-file-failed", name = name, error = error))?;
            match bytes {
                Some(bytes) => Some(read_table(path, &bytes, name)?),
                None => None,
            }
        }
        _ if table::is_delimited(path) && snapshot.is_some() => {
            let text = &snapshot.expect("checked snapshot").0;
            Some(Table {
                sheets: vec![table::read_delimited(text, tabs(path))],
            })
        }
        _ => match winc_backend::fs::read(path) {
            Ok(bytes) => Some(read_table(path, &bytes, name)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(t!(
                    "git-read-file-failed",
                    name = name,
                    error = error.to_string()
                ));
            }
        },
    };
    let old_title = match (kind, old.is_some()) {
        (DiffKind::Unstaged, false) => t!("git-diff-side-index-missing").to_owned(),
        (DiffKind::Unstaged, true) => t!("git-diff-side-index").to_owned(),
        (_, false) => t!("git-diff-side-head-missing").to_owned(),
        (_, true) => match oid {
            Some(oid) => format!("HEAD · {}", short(oid)),
            None => "HEAD".to_owned(),
        },
    };
    let dirty = snapshot.is_some_and(|(_, dirty)| *dirty);
    let new_title = match (kind, new.is_some()) {
        (DiffKind::Staged, false) => t!("git-diff-side-index-missing").to_owned(),
        (DiffKind::Staged, true) => t!("git-diff-side-index").to_owned(),
        (_, false) => t!("git-diff-side-worktree-deleted").to_owned(),
        (_, true) => worktree_title(dirty).to_owned(),
    };
    let diff = diff::compare(old.as_ref(), new.as_ref());
    Ok(PreparedTable {
        diff,
        old_title,
        new_title,
    })
}

/// 在后台比较两个本机表格文件 `paths`，用于文件比较（文件树、标签或命令行 `--diff`）。
///
/// `texts` 是已打开文档的文字（仅用于分隔符文本，含未保存的修改）；`titles` 是两侧的标题，
/// `names` 是读取失败时提示中的文件名。
pub(in crate::app) fn compare_paths(
    paths: [&Path; 2],
    texts: [Option<&str>; 2],
    titles: [&str; 2],
    names: [&str; 2],
) -> Result<PreparedTable, String> {
    let read_side = |path: &Path, text: Option<&str>, name: &str| -> Result<Table, String> {
        if table::is_delimited(path)
            && let Some(text) = text
        {
            return Ok(Table {
                sheets: vec![table::read_delimited(text, tabs(path))],
            });
        }
        let bytes = winc_backend::fs::read(path).map_err(|error| {
            t!(
                "workspace-compare-read-failed",
                name = name,
                error = error.to_string()
            )
        })?;
        if bytes.len() as u64 > table::MAX_FILE {
            return Err(t!("workspace-compare-too-large", name = name));
        }
        if table::is_workbook(path) {
            table::read_workbook(&bytes)
                .map_err(|error| t!("workspace-compare-read-failed", name = name, error = error))
        } else {
            let text = decode_unknown(&bytes).0;
            Ok(Table {
                sheets: vec![table::read_delimited(&text, tabs(path))],
            })
        }
    };
    let old = read_side(paths[0], texts[0], names[0])?;
    let new = read_side(paths[1], texts[1], names[1])?;
    let diff = diff::compare(Some(&old), Some(&new));
    Ok(PreparedTable {
        diff,
        old_title: titles[0].to_owned(),
        new_title: titles[1].to_owned(),
    })
}
