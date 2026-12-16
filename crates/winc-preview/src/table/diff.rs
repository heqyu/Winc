//! 两个版本的表格之间的单元格级差异：按行、列对齐两份表格，生成用于显示的网格和每处改动。
//!
//! 对齐优先保证未改动的行、列对应到同一个显示位置：行按整行内容做 LCS，变化段内再按单元格
//! 相似度配对；列数不同时按未改动行上的列内容对齐。显示网格中修改过的格子显示新值、删除的
//! 格子保留旧值，并记下改动种类与旧、新值供界面着色和展示。

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use winc_core::diff::line_hunks;

use super::{Rows, Sheet, Table};

/// 一个单元格的改动种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellChange {
    /// 新版本中新增的格子（旧版本为空或没有这一格）。
    Added,
    /// 两侧都有内容但文字不同。
    Modified,
    /// 新版本中删掉的格子（旧版本有内容，新版本为空或没有这一格）。
    Removed,
}

/// 一张工作表整体相对旧版本的变化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetStatus {
    /// 新版本新增的工作表。
    Added,
    /// 新版本删除的工作表。
    Removed,
    /// 两侧都有，且有单元格改动。
    Modified,
    /// 两侧都有，显示的文字没有变化。
    Unchanged,
}

/// 一处单元格改动：同一显示位置在旧、新版本中的值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffCell {
    /// 改动种类。
    pub kind: CellChange,
    /// 旧版本中的值（新增时为空）。
    pub old: String,
    /// 新版本中的值（删除时为空）。
    pub new: String,
}

/// 一张工作表的差异。
#[derive(Debug, Clone)]
pub struct SheetDiff {
    /// 工作表的名称；无名的分隔符文本为空。
    pub name: String,
    /// 工作表整体的变化。
    pub status: SheetStatus,
    /// 各改动格：键为显示网格中的（行号，列号），按行列顺序排列。
    pub cells: BTreeMap<(usize, usize), DiffCell>,
    /// 新增、修改、删除的格子数。
    pub added: usize,
    /// 修改的格子数。
    pub modified: usize,
    /// 删除的格子数。
    pub removed: usize,
}

impl SheetDiff {
    /// 返回改动格子的总数。
    pub fn changes(&self) -> usize {
        self.added + self.modified + self.removed
    }

    /// 返回显示网格中第 `row` 行第 `column` 列的改动；没有改动时为 `None`。
    pub fn cell(&self, row: usize, column: usize) -> Option<&DiffCell> {
        self.cells.get(&(row, column))
    }

    /// 返回按行列顺序的第一处改动。
    pub fn first_change(&self) -> Option<(usize, usize)> {
        self.cells.keys().next().copied()
    }
}

/// 两个表格之间的差异。
#[derive(Debug, Clone)]
pub struct TableDiff {
    /// 对齐后的显示网格：修改的格子显示新值，删除的格子显示旧值。
    pub table: Table,
    /// 各工作表的差异，与 `table.sheets` 一一对应。
    pub sheets: Vec<SheetDiff>,
    /// 新增、修改、删除的格子总数。
    pub added: usize,
    /// 修改的格子总数。
    pub modified: usize,
    /// 删除的格子总数。
    pub removed: usize,
}

impl TableDiff {
    /// 返回改动格子的总数。
    pub fn changes(&self) -> usize {
        self.added + self.modified + self.removed
    }

    /// 返回按工作表、行、列顺序的第一处改动：（工作表下标，行号，列号）。
    pub fn first_change(&self) -> Option<(usize, usize, usize)> {
        self.sheets.iter().enumerate().find_map(|(index, sheet)| {
            sheet
                .first_change()
                .map(|(row, column)| (index, row, column))
        })
    }
}

/// 一对对应的行或列：两侧都有的为同一个位置，只在旧版本（删除）或只在新版本（新增）中的
/// 只有一侧有值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pair {
    old: Option<usize>,
    new: Option<usize>,
}

/// 比较旧、新两个表格，任一版本不存在表示文件在该版本中不存在。
pub fn compare(old: Option<&Table>, new: Option<&Table>) -> TableDiff {
    let old_sheets: &[Sheet] = old.map_or(&[], |t| t.sheets.as_slice());
    let new_sheets: &[Sheet] = new.map_or(&[], |t| t.sheets.as_slice());
    let mut used = vec![false; old_sheets.len()];
    let mut plan: Vec<(Option<usize>, Option<usize>)> = Vec::new();
    for (index, sheet) in new_sheets.iter().enumerate() {
        let found = old_sheets
            .iter()
            .enumerate()
            .position(|(at, other)| !used[at] && other.name == sheet.name);
        let old_index = found.inspect(|&at| {
            used[at] = true;
        });
        plan.push((old_index, Some(index)));
    }
    for (index, _) in old_sheets.iter().enumerate() {
        if !used[index] {
            plan.push((Some(index), None));
        }
    }
    let mut table = Table { sheets: Vec::new() };
    let mut sheets = Vec::new();
    let (mut added, mut modified, mut removed) = (0, 0, 0);
    for (old_index, new_index) in plan {
        let old_sheet = old_index.and_then(|index| old_sheets.get(index));
        let new_sheet = new_index.and_then(|index| new_sheets.get(index));
        let (display, meta) = diff_sheet(old_sheet, new_sheet);
        added += meta.added;
        modified += meta.modified;
        removed += meta.removed;
        table.sheets.push(display);
        sheets.push(meta);
    }
    TableDiff {
        table,
        sheets,
        added,
        modified,
        removed,
    }
}

/// 对齐并比较一张工作表。
fn diff_sheet(old: Option<&Sheet>, new: Option<&Sheet>) -> (Sheet, SheetDiff) {
    let name = new
        .map(|sheet| sheet.name.clone())
        .or_else(|| old.map(|sheet| sheet.name.clone()))
        .unwrap_or_default();
    let col_pairs = column_pairs(old, new);
    let shared: Vec<(usize, usize)> = col_pairs
        .iter()
        .filter_map(|pair| pair.old.zip(pair.new))
        .collect();
    let old_cols: Vec<usize> = shared.iter().map(|&(old, _)| old).collect();
    let new_cols: Vec<usize> = shared.iter().map(|&(_, new)| new).collect();
    let old_rows = old.map_or(0, Sheet::row_count);
    let new_rows = new.map_or(0, Sheet::row_count);
    let old_keys: Vec<String> = (0..old_rows)
        .map(|row| row_key(old.expect("row count without sheet"), row, &old_cols))
        .collect();
    let new_keys: Vec<String> = (0..new_rows)
        .map(|row| row_key(new.expect("row count without sheet"), row, &new_cols))
        .collect();
    let row_pairs = match (old, new) {
        (Some(old_sheet), Some(new_sheet)) => align_rows(
            old_sheet, new_sheet, &old_cols, &new_cols, &old_keys, &new_keys,
        ),
        (None, Some(_)) => (0..new_rows)
            .map(|row| Pair {
                old: None,
                new: Some(row),
            })
            .collect(),
        (Some(_), None) => (0..old_rows)
            .map(|row| Pair {
                old: Some(row),
                new: None,
            })
            .collect(),
        (None, None) => Vec::new(),
    };
    let mut rows = Rows::default();
    let mut cells = BTreeMap::new();
    let (mut added, mut modified, mut removed) = (0, 0, 0);
    for (display_row, pair) in row_pairs.iter().enumerate() {
        let mut display: Vec<&str> = Vec::with_capacity(col_pairs.len());
        let mut last = 0usize;
        for (display_col, cols) in col_pairs.iter().enumerate() {
            let old_value = match (pair.old, old, cols.old) {
                (Some(row), Some(sheet), Some(column)) => sheet.cell(row, column),
                _ => "",
            };
            let new_value = match (pair.new, new, cols.new) {
                (Some(row), Some(sheet), Some(column)) => sheet.cell(row, column),
                _ => "",
            };
            let (shown, change) = match (pair.old.is_some(), pair.new.is_some()) {
                (true, true) if old_value == new_value => (new_value, None),
                (true, true) if old_value.is_empty() => (new_value, Some(CellChange::Added)),
                (true, true) if new_value.is_empty() => (old_value, Some(CellChange::Removed)),
                (true, true) => (new_value, Some(CellChange::Modified)),
                (false, true) if new_value.is_empty() => ("", None),
                (false, true) => (new_value, Some(CellChange::Added)),
                (true, false) if old_value.is_empty() => ("", None),
                (true, false) => (old_value, Some(CellChange::Removed)),
                (false, false) => ("", None),
            };
            if let Some(kind) = change {
                cells.insert(
                    (display_row, display_col),
                    DiffCell {
                        kind,
                        old: old_value.to_owned(),
                        new: new_value.to_owned(),
                    },
                );
                match kind {
                    CellChange::Added => added += 1,
                    CellChange::Modified => modified += 1,
                    CellChange::Removed => removed += 1,
                }
            }
            if !shown.is_empty() {
                last = display_col + 1;
            }
            display.push(shown);
        }
        for cell in &display[..last] {
            rows.push(cell);
        }
        rows.end_row();
    }
    let truncated =
        old.is_some_and(|sheet| sheet.truncated) || new.is_some_and(|sheet| sheet.truncated);
    let display = rows.finish(name.clone(), truncated);
    let changes = added + modified + removed;
    let status = match (old.is_some(), new.is_some(), changes > 0) {
        (false, true, _) => SheetStatus::Added,
        (true, false, _) => SheetStatus::Removed,
        (_, _, true) => SheetStatus::Modified,
        _ => SheetStatus::Unchanged,
    };
    let meta = SheetDiff {
        name,
        status,
        cells,
        added,
        modified,
        removed,
    };
    (display, meta)
}

/// 对齐两张工作表的所有行。
fn align_rows(
    old: &Sheet,
    new: &Sheet,
    old_cols: &[usize],
    new_cols: &[usize],
    old_keys: &[String],
    new_keys: &[String],
) -> Vec<Pair> {
    let (old_ids, new_ids) = ids_of(old_keys, new_keys);
    let hunks = line_hunks(&id_text(&old_ids), &id_text(&new_ids));
    let mut out = Vec::new();
    let (mut old_at, mut new_at) = (0usize, 0usize);
    for hunk in hunks {
        while old_at < hunk.old.start {
            out.push(Pair {
                old: Some(old_at),
                new: Some(new_at),
            });
            old_at += 1;
            new_at += 1;
        }
        pair_rows(
            old,
            new,
            old_cols,
            new_cols,
            hunk.old.clone(),
            hunk.new.clone(),
            &mut out,
        );
        old_at = hunk.old.end;
        new_at = hunk.new.end;
    }
    while old_at < old_keys.len() {
        out.push(Pair {
            old: Some(old_at),
            new: Some(new_at),
        });
        old_at += 1;
        new_at += 1;
    }
    out
}

/// 为一处内容不同的行区间配对：行数相同时按位置配对，行数不同时按单元格相似度配对，
/// 配对不上的作为新增或删除的行。
#[allow(clippy::too_many_arguments)]
fn pair_rows(
    old: &Sheet,
    new: &Sheet,
    old_cols: &[usize],
    new_cols: &[usize],
    old_rows: Range<usize>,
    new_rows: Range<usize>,
    out: &mut Vec<Pair>,
) {
    let (old_len, new_len) = (old_rows.len(), new_rows.len());
    if old_len == 0 {
        for row in new_rows {
            out.push(Pair {
                old: None,
                new: Some(row),
            });
        }
        return;
    }
    if new_len == 0 {
        for row in old_rows {
            out.push(Pair {
                old: Some(row),
                new: None,
            });
        }
        return;
    }
    let pair_at = |offset: usize| Pair {
        old: Some(old_rows.start + offset),
        new: Some(new_rows.start + offset),
    };
    if old_len == new_len {
        out.extend((0..old_len).map(pair_at));
        return;
    }
    if old_len.saturating_mul(new_len) > 4096 {
        let shared = old_len.min(new_len);
        out.extend((0..shared).map(pair_at));
        out.extend((shared..old_len).map(|offset| Pair {
            old: Some(old_rows.start + offset),
            new: None,
        }));
        out.extend((shared..new_len).map(|offset| Pair {
            old: None,
            new: Some(new_rows.start + offset),
        }));
        return;
    }
    let old_values: Vec<Vec<&str>> = old_rows
        .clone()
        .map(|row| row_values(old, row, old_cols))
        .collect();
    let new_values: Vec<Vec<&str>> = new_rows
        .clone()
        .map(|row| row_values(new, row, new_cols))
        .collect();
    let score_at = |i: usize, j: usize| pair_score(&old_values[i], &new_values[j]);
    let mut scores = vec![vec![0i32; new_len + 1]; old_len + 1];
    for i in 1..=old_len {
        for j in 1..=new_len {
            let paired = score_at(i - 1, j - 1);
            let best = scores[i - 1][j]
                .max(scores[i][j - 1])
                .max(scores[i - 1][j - 1] + paired);
            scores[i][j] = best;
        }
    }
    let mut ops = Vec::with_capacity(old_len + new_len);
    let (mut i, mut j) = (old_len, new_len);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 {
            let paired = score_at(i - 1, j - 1);
            if paired >= 0 && scores[i][j] == scores[i - 1][j - 1] + paired {
                ops.push(Pair {
                    old: Some(old_rows.start + i - 1),
                    new: Some(new_rows.start + j - 1),
                });
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && scores[i][j] == scores[i - 1][j] {
            ops.push(Pair {
                old: Some(old_rows.start + i - 1),
                new: None,
            });
            i -= 1;
        } else {
            ops.push(Pair {
                old: None,
                new: Some(new_rows.start + j - 1),
            });
            j -= 1;
        }
    }
    ops.reverse();
    out.extend(ops);
}

/// 两行作为同一行被修改的得分：相同的格子越多分越高，完全不同的行不相配（返回 -1）。
fn pair_score(old: &[&str], new: &[&str]) -> i32 {
    if old == new {
        return 1000;
    }
    let width = old.len().max(new.len());
    if width == 0 {
        return -1;
    }
    let same = (0..width)
        .filter(|&column| {
            old.get(column).copied().unwrap_or("") == new.get(column).copied().unwrap_or("")
        })
        .count();
    if same == 0 {
        -1
    } else {
        100 + (same * 100 / width) as i32
    }
}

/// 对齐两张工作表的列：列数相同时按位置对应，不同时按各列取值（多重集合）的相似度对齐。
fn column_pairs(old: Option<&Sheet>, new: Option<&Sheet>) -> Vec<Pair> {
    let (old_sheet, new_sheet) = match (old, new) {
        (Some(old_sheet), Some(new_sheet)) => (old_sheet, new_sheet),
        (None, Some(new_sheet)) => {
            return (0..new_sheet.columns)
                .map(|column| Pair {
                    old: None,
                    new: Some(column),
                })
                .collect();
        }
        (Some(old_sheet), None) => {
            return (0..old_sheet.columns)
                .map(|column| Pair {
                    old: Some(column),
                    new: None,
                })
                .collect();
        }
        (None, None) => return Vec::new(),
    };
    if old_sheet.columns == new_sheet.columns {
        return (0..old_sheet.columns)
            .map(|column| Pair {
                old: Some(column),
                new: Some(column),
            })
            .collect();
    }
    let old_profiles = column_profiles(old_sheet, old_sheet.columns);
    let new_profiles = column_profiles(new_sheet, new_sheet.columns);
    align_columns(&old_profiles, &new_profiles)
}

/// 按列取值的相似度对齐两组列；相似度高的列两两对应，其余为删除或新增的列。
fn align_columns(old_profiles: &[Vec<&str>], new_profiles: &[Vec<&str>]) -> Vec<Pair> {
    let (m, n) = (old_profiles.len(), new_profiles.len());
    if m == 0 || n == 0 {
        return (0..m)
            .map(|column| Pair {
                old: Some(column),
                new: None,
            })
            .chain((0..n).map(|column| Pair {
                old: None,
                new: Some(column),
            }))
            .collect();
    }
    if m.saturating_mul(n) > 4_000_000 {
        let shared = m.min(n);
        return (0..shared)
            .map(|column| Pair {
                old: Some(column),
                new: Some(column),
            })
            .chain((shared..m).map(|column| Pair {
                old: Some(column),
                new: None,
            }))
            .chain((shared..n).map(|column| Pair {
                old: None,
                new: Some(column),
            }))
            .collect();
    }
    let mut scores = vec![vec![0i32; n + 1]; m + 1];
    for i in 1..=m {
        for j in 1..=n {
            let paired = column_score(&old_profiles[i - 1], &new_profiles[j - 1]);
            scores[i][j] = scores[i - 1][j]
                .max(scores[i][j - 1])
                .max(scores[i - 1][j - 1] + paired);
        }
    }
    let mut ops = Vec::with_capacity(m + n);
    let (mut i, mut j) = (m, n);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 {
            let paired = column_score(&old_profiles[i - 1], &new_profiles[j - 1]);
            if paired > 0 && scores[i][j] == scores[i - 1][j - 1] + paired {
                ops.push(Pair {
                    old: Some(i - 1),
                    new: Some(j - 1),
                });
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && scores[i][j] == scores[i - 1][j] {
            ops.push(Pair {
                old: Some(i - 1),
                new: None,
            });
            i -= 1;
        } else {
            ops.push(Pair {
                old: None,
                new: Some(j - 1),
            });
            j -= 1;
        }
    }
    ops.reverse();
    ops
}

/// 两列的相似度得分：按非空取值的多重集合重合比例计分，没有共同值时得 0 分。
fn column_score(old: &[&str], new: &[&str]) -> i32 {
    let denominator = old.len().max(new.len());
    if denominator == 0 {
        return 0;
    }
    let (mut i, mut j, mut common) = (0usize, 0usize, 0usize);
    while i < old.len() && j < new.len() {
        match old[i].cmp(new[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                common += 1;
                i += 1;
                j += 1;
            }
        }
    }
    if common == 0 {
        0
    } else {
        ((common * 1000) / denominator) as i32
    }
}

/// 各列的非空取值，按值排序，用于比较两列是否相同或相近。
fn column_profiles(sheet: &Sheet, columns: usize) -> Vec<Vec<&str>> {
    let mut profiles: Vec<Vec<&str>> = vec![Vec::new(); columns];
    for row in 0..sheet.row_count() {
        for (column, value) in sheet.row(row).enumerate() {
            if !value.is_empty()
                && let Some(profile) = profiles.get_mut(column)
            {
                profile.push(value);
            }
        }
    }
    for profile in &mut profiles {
        profile.sort_unstable();
    }
    profiles
}

/// 一行在指定各列上的取值。
fn row_values<'a>(sheet: &'a Sheet, row: usize, columns: &[usize]) -> Vec<&'a str> {
    columns
        .iter()
        .map(|&column| sheet.cell(row, column))
        .collect()
}

/// 一行的比较键：指定各列上的格子文字经过转义后用记录分隔符连接，只与内容有关。
fn row_key(sheet: &Sheet, row: usize, columns: &[usize]) -> String {
    let mut key = String::new();
    for (index, &column) in columns.iter().enumerate() {
        if index > 0 {
            key.push('\u{1e}');
        }
        push_escaped(&mut key, sheet.cell(row, column));
    }
    key
}

/// 把一个单元格的文字转义后追加到比较键中，保证不同的行列内容得到不同的键。
fn push_escaped(key: &mut String, text: &str) {
    key.extend(text.chars().flat_map(char::escape_debug));
}

/// 把两组键换成编号：内容相同的键得到相同的编号。
fn ids_of(old_keys: &[String], new_keys: &[String]) -> (Vec<u32>, Vec<u32>) {
    let mut map: HashMap<&str, u32> = HashMap::new();
    let mut old_ids = Vec::with_capacity(old_keys.len());
    for key in old_keys {
        let next = map.len() as u32;
        old_ids.push(*map.entry(key.as_str()).or_insert(next));
    }
    let mut new_ids = Vec::with_capacity(new_keys.len());
    for key in new_keys {
        let next = map.len() as u32;
        new_ids.push(*map.entry(key.as_str()).or_insert(next));
    }
    (old_ids, new_ids)
}

/// 把编号序列写成每行一个编号的文本，交给逐行差分。
fn id_text(ids: &[u32]) -> String {
    let mut text = String::new();
    for (index, id) in ids.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&id.to_string());
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::read_delimited;

    fn table(rows: &[&str]) -> Table {
        let text = rows.join("\n");
        Table {
            sheets: vec![read_delimited(&text, false)],
        }
    }

    fn named(rows: &[&str], name: &str) -> Sheet {
        let mut sheet = read_delimited(&rows.join("\n"), false);
        sheet.name = name.to_owned();
        sheet
    }

    #[test]
    fn compares_cells_by_change_kind() {
        let old = table(&["name,value,note", "a,1,keep", "b,2,old", "c,3,gone"]);
        let new = table(&["name,value,note", "a,1,keep", "b,20,old", "c,3,new"]);
        let diff = compare(Some(&old), Some(&new));
        assert_eq!((diff.added, diff.modified, diff.removed), (0, 2, 0));
        assert_eq!(diff.changes(), 2);
        let sheet = &diff.sheets[0];
        assert_eq!(sheet.status, SheetStatus::Modified);
        let changed = sheet.cell(2, 1).unwrap();
        assert_eq!(changed.kind, CellChange::Modified);
        assert_eq!((changed.old.as_str(), changed.new.as_str()), ("2", "20"));
        let changed = sheet.cell(3, 2).unwrap();
        assert_eq!(changed.kind, CellChange::Modified);
        // 显示网格里修改的格子显示新值。
        let display = &diff.table.sheets[0];
        assert_eq!(display.cell(2, 1), "20");
        assert_eq!(display.cell(3, 2), "new");
        assert_eq!(sheet.cell(1, 1), None);
        assert_eq!(diff.first_change(), Some((0, 2, 1)));
    }

    #[test]
    fn treats_empty_and_filled_cells_as_added_or_removed() {
        let old = table(&["a,b,c", "1,,", ",2,old"]);
        let new = table(&["a,b,c", "1,x,y", "z,2,"]);
        let diff = compare(Some(&old), Some(&new));
        assert_eq!((diff.added, diff.modified, diff.removed), (3, 0, 1));
        let sheet = &diff.sheets[0];
        assert_eq!(sheet.cell(1, 1).unwrap().kind, CellChange::Added);
        assert_eq!(sheet.cell(1, 2).unwrap().kind, CellChange::Added);
        assert_eq!(sheet.cell(2, 0).unwrap().kind, CellChange::Added);
        let removed = sheet.cell(2, 2).unwrap();
        assert_eq!(removed.kind, CellChange::Removed);
        assert_eq!(removed.old, "old");
        assert_eq!(removed.new, "");
        // 删除的格子显示旧值。
        assert_eq!(diff.table.sheets[0].cell(2, 2), "old");
    }

    #[test]
    fn aligns_inserted_and_removed_rows() {
        let old = table(&["h1,h2", "a,1", "b,2", "c,3"]);
        let new = table(&["h1,h2", "a,1", "b,20", "c,3", "d,4"]);
        let diff = compare(Some(&old), Some(&new));
        let sheet = &diff.sheets[0];
        assert_eq!((diff.added, diff.modified, diff.removed), (2, 1, 0));
        assert_eq!(diff.table.sheets[0].row_count(), 5);
        assert_eq!(sheet.cell(2, 1).unwrap().kind, CellChange::Modified);
        assert_eq!(sheet.cell(4, 0).unwrap().kind, CellChange::Added);
        assert_eq!(sheet.cell(4, 1).unwrap().kind, CellChange::Added);
        assert_eq!(sheet.cell(0, 0), None);
        assert_eq!(sheet.cell(1, 1), None);

        let removed = compare(Some(&new), Some(&old));
        assert_eq!(
            (removed.added, removed.modified, removed.removed),
            (0, 1, 2)
        );
        assert_eq!(
            removed.sheets[0].cell(4, 0).unwrap().kind,
            CellChange::Removed
        );
    }

    #[test]
    fn aligns_inserted_columns() {
        let old = table(&["a,b", "1,2", "3,4"]);
        let new = table(&["a,x,b", "1,9,2", "3,8,4"]);
        let diff = compare(Some(&old), Some(&new));
        let sheet = &diff.sheets[0];
        assert_eq!((diff.added, diff.modified, diff.removed), (3, 0, 0));
        // 原来的两列仍然在对应的位置：a 在第 0 列、b 在第 2 列。
        assert_eq!(sheet.cell(1, 0), None);
        assert_eq!(sheet.cell(1, 2), None);
        assert_eq!(sheet.cell(1, 1).unwrap().kind, CellChange::Added);
        assert_eq!(sheet.cell(1, 1).unwrap().new, "9");
        assert_eq!(sheet.cell(2, 1).unwrap().kind, CellChange::Added);
        assert_eq!(diff.table.sheets[0].cell(1, 2), "2");

        let removed = compare(Some(&new), Some(&old));
        let sheet = &removed.sheets[0];
        assert_eq!(
            (removed.added, removed.modified, removed.removed),
            (0, 0, 3)
        );
        assert_eq!(sheet.cell(1, 1).unwrap().kind, CellChange::Removed);
        assert_eq!(sheet.cell(1, 1).unwrap().old, "9");
    }

    #[test]
    fn added_and_removed_sheets_and_files() {
        let mut old = Table::default();
        old.sheets.push(named(&["a,b", "1,2"], "keep"));
        old.sheets.push(named(&["x", "y"], "gone"));
        let mut new = Table::default();
        new.sheets.push(named(&["a,b", "1,2"], "fresh"));
        new.sheets.push(named(&["a,b", "1,2"], "keep"));
        let diff = compare(Some(&old), Some(&new));
        assert_eq!(diff.sheets.len(), 3);
        assert_eq!(diff.sheets[0].name, "fresh");
        assert_eq!(diff.sheets[0].status, SheetStatus::Added);
        assert_eq!(diff.sheets[1].name, "keep");
        assert_eq!(diff.sheets[1].status, SheetStatus::Unchanged);
        assert_eq!(diff.sheets[2].name, "gone");
        assert_eq!(diff.sheets[2].status, SheetStatus::Removed);
        assert_eq!(diff.sheets[0].added, 4);
        assert_eq!(diff.sheets[2].removed, 2);
        assert_eq!(diff.added, 4);
        assert_eq!(diff.removed, 2);

        let added = compare(None, Some(&new));
        assert_eq!(added.added, 8);
        let removed = compare(Some(&old), None);
        assert_eq!(removed.removed, 6);
    }

    #[test]
    fn equal_column_counts_stay_positional() {
        let old = table(&["a,b,c", "1,2,3", "4,5,6"]);
        let new = table(&["a,c,b", "1,3,2", "4,6,5"]);
        let diff = compare(Some(&old), Some(&new));
        // 列数相同按位置对应：交换两列时两列里的格子都算改动。
        assert_eq!((diff.added, diff.modified, diff.removed), (0, 6, 0));
    }
}
