//! 表格预览中手动调整过的列宽：按文件记下，再次打开同一文件时按记下的宽度显示。

use std::path::{Path, PathBuf};

use super::State;
use crate::json::Json;

/// 记下列宽的文件数上限（个）；超出时丢掉最久没有用到的。
pub const MAX_TABLE_WIDTHS: usize = 100;

/// 一个文件中调整过的列宽：（工作表，列，宽度（逻辑像素）），按工作表、列排序。
pub type ColumnWidths = Vec<(usize, usize, f32)>;

impl State {
    /// 返回文件 `path` 调整过的列宽；没有记录时为空。
    pub fn table_widths_of(&self, path: &Path) -> &[(usize, usize, f32)] {
        let found = self.table_widths.iter().find(|(file, _)| file == path);
        found.map_or(&[], |(_, widths)| widths.as_slice())
    }

    /// 把文件 `path` 调整过的列宽记为 `widths`，并记为最近用到的一条；`widths` 为空时去掉
    /// 记录，超过 [`MAX_TABLE_WIDTHS`] 条时丢掉最久没有用到的。
    pub fn set_table_widths(&mut self, path: &Path, widths: ColumnWidths) {
        self.table_widths.retain(|(file, _)| file != path);
        if !widths.is_empty() {
            self.table_widths.insert(0, (path.to_path_buf(), widths));
            self.table_widths.truncate(MAX_TABLE_WIDTHS);
        }
    }

    /// 文件或目录 `from` 移到了 `to`：其下各文件的列宽改记在新路径上。
    pub fn move_table_widths(&mut self, from: &Path, to: &Path) {
        for (path, _) in &mut self.table_widths {
            if let Ok(rest) = path.strip_prefix(from) {
                *path = if rest.as_os_str().is_empty() {
                    to.to_path_buf()
                } else {
                    to.join(rest)
                };
            }
        }
    }
}

/// 读出各文件的列宽（`tableWidths`）：每项有 `path` 和 `columns`（`[工作表, 列, 宽度]` 的数组）；
/// 读不出的列跳过，没有列的、路径重复的和超出 [`MAX_TABLE_WIDTHS`] 的记录跳过。
pub(super) fn read_table_widths(value: Option<&Json>) -> Vec<(PathBuf, ColumnWidths)> {
    let whole = |n: &Json| {
        let n = n.as_number().filter(|n| *n >= 0.0 && n.fract() == 0.0)?;
        Some(n as usize)
    };
    let mut files: Vec<(PathBuf, ColumnWidths)> = Vec::new();
    for item in value.and_then(Json::as_array).unwrap_or_default() {
        let Some(item) = item.as_object() else {
            continue;
        };
        let path = item.get("path").and_then(Json::as_str).unwrap_or_default();
        let columns = item
            .get("columns")
            .and_then(Json::as_array)
            .unwrap_or_default();
        let widths: ColumnWidths = columns
            .iter()
            .filter_map(|column| match column.as_array()? {
                [sheet, column, width] => {
                    let width = width.as_number().filter(|w| w.is_finite() && *w > 0.0)?;
                    Some((whole(sheet)?, whole(column)?, width as f32))
                }
                _ => None,
            })
            .collect();
        let known = files.iter().any(|(file, _)| file.as_os_str() == path);
        if !path.is_empty() && !widths.is_empty() && !known && files.len() < MAX_TABLE_WIDTHS {
            files.push((PathBuf::from(path), widths));
        }
    }
    files
}

/// 写出各文件的列宽；宽度取整到 0.5 逻辑像素。
pub(super) fn write_table_widths(files: &[(PathBuf, ColumnWidths)]) -> Json {
    let number = |n: f64| Json::Number(n);
    let items = files.iter().map(|(file, widths)| {
        let columns = widths.iter().map(|&(sheet, column, width)| {
            let width = (f64::from(width) * 2.0).round() / 2.0;
            Json::Array(vec![
                number(sheet as f64),
                number(column as f64),
                number(width),
            ])
        });
        Json::object([
            ("path", Json::String(file.to_string_lossy().into_owned())),
            ("columns", Json::Array(columns.collect())),
        ])
    });
    Json::Array(items.collect())
}
