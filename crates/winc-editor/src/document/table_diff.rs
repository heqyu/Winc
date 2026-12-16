//! 表格差异标签：表格文件的 Git 差异按单元格比较，显示为对齐后的只读表格。
//!
//! 显示的网格本身放在 `Document::table` 中（与表格预览共用绘制与交互），这里保存每张工作表的
//! 改动信息、两侧的标题和统计，供界面着色、展示改动详情和切换显示。

use std::sync::Arc;

use winc_preview::table::diff::{SheetDiff, TableDiff};

use super::*;
use crate::{Editor, replace_document};

/// 表格差异的附加信息。
#[derive(Debug, Clone)]
pub struct TableDiffView {
    /// 各工作表的差异，与 `Document::table` 中显示网格的工作表一一对应。
    pub sheets: Vec<SheetDiff>,
    /// 左侧（旧版本）的标题，如提交号、暂存区或工作区。
    pub old_title: String,
    /// 右侧（新版本）的标题。
    pub new_title: String,
    /// 新增的格子数。
    pub added: usize,
    /// 修改的格子数。
    pub modified: usize,
    /// 删除的格子数。
    pub removed: usize,
    /// 全部改动格的位置：（工作表，显示行，列），按工作表、行、列排序，供上一处、下一处跳转。
    pub spots: Vec<(usize, usize, usize)>,
}

impl TableDiffView {
    /// 返回改动格子的总数。
    pub fn changes(&self) -> usize {
        self.added + self.modified + self.removed
    }
}

impl Document {
    /// 创建表格差异的只读标签，标签上显示 `title`；`old_title`、`new_title` 是两侧的标题。
    ///
    /// 没有对应的文件；默认显示第一张有改动的工作表并选中第一处改动。
    pub fn table_diff(
        id: DocumentId,
        title: &str,
        old_title: &str,
        new_title: &str,
        diff: TableDiff,
    ) -> Self {
        let TableDiff {
            table,
            sheets,
            added,
            modified,
            removed,
        } = diff;
        let spots: Vec<(usize, usize, usize)> = (sheets.iter().enumerate())
            .flat_map(|(index, sheet)| {
                sheet
                    .cells
                    .keys()
                    .map(move |&(row, column)| (index, row, column))
            })
            .collect();
        let diff_rows: Vec<Vec<usize>> = (sheets.iter())
            .map(|sheet| {
                let mut rows: Vec<usize> = sheet.cells.keys().map(|&(row, _)| row).collect();
                rows.dedup();
                rows
            })
            .collect();
        let mut view = TableView::loading(0);
        view.state = TableState::Ready(Arc::new(table));
        view.revision = 0;
        view.diff_rows = diff_rows;
        // 有改动时默认只显示有改动的行；没有改动时显示完整表格并提示无差异。
        view.diff_only = !spots.is_empty();
        if let Some((sheet, row, column)) = spots.first().copied() {
            view.sheet = sheet;
            view.rebuild_visible_rows_for_sheet();
            let display_row = match &view.visible_rows {
                Some(rows) => rows.iter().position(|&raw| raw == row).unwrap_or(0),
                None => row,
            };
            view.selection = ((display_row, column), (display_row, column));
        }
        let meta = TableDiffView {
            sheets,
            old_title: old_title.to_owned(),
            new_title: new_title.to_owned(),
            added,
            modified,
            removed,
            spots,
        };
        let mut document = Document::from_text(id, "");
        document.title = Some(title.to_owned());
        document.readonly = true;
        document.table = Some(view);
        document.table_diff = Some(Arc::new(meta));
        document
    }

    /// 这个文档是否为表格差异标签。
    pub fn is_table_diff(&self) -> bool {
        self.table_diff.is_some()
    }
}

/// 刷新表格差异时保留的表格显示状态。
struct KeptTableState {
    sheet: usize,
    scroll: (f32, f64),
    selection: ((usize, usize), (usize, usize)),
    card_scroll: f32,
    card_closed: bool,
    bar_scroll: f32,
    bar_revealed: bool,
    frozen: bool,
    widths: std::collections::BTreeMap<(usize, usize), f32>,
    diff_only: bool,
}

impl Editor {
    /// 在标签 `slot` 中显示表格差异并切换到该标签，返回标签序号（从 0 起）。
    ///
    /// `slot` 指向已有的差异标签（文本差异或表格差异）时替换其内容；否则按标题复用或新建。
    /// 查找标签时跳过 `except`。
    pub fn show_table_diff_in(
        &mut self,
        slot: Option<DocumentId>,
        title: &str,
        old_title: &str,
        new_title: &str,
        diff: TableDiff,
        except: Option<DocumentId>,
    ) -> usize {
        let index = slot.filter(|&id| Some(id) != except).and_then(|id| {
            self.documents
                .iter()
                .position(|d| d.id == id && (d.diff.is_some() || d.table_diff.is_some()))
        });
        let Some(index) = index else {
            return self.show_readonly(title, except, |id| {
                Document::table_diff(id, title, old_title, new_title, diff)
            });
        };
        let doc = &mut self.documents[index];
        let fresh = Document::table_diff(doc.id, title, old_title, new_title, diff);
        replace_document(doc, fresh, self.file_associations.as_deref());
        self.active = Some(index);
        index
    }

    /// 把表格差异标签 `id` 的内容替换为新的差异（标题改为 `title`），返回其序号，不切换标签。
    ///
    /// 滚动位置、选中的工作表和单元格等尽量沿用；标签已关闭或不是表格差异标签时返回 `None`。
    pub fn replace_table_diff(
        &mut self,
        id: DocumentId,
        title: &str,
        old_title: &str,
        new_title: &str,
        diff: TableDiff,
    ) -> Option<usize> {
        let index = self
            .documents
            .iter()
            .position(|d| d.id == id && d.table_diff.is_some())?;
        let doc = &mut self.documents[index];
        let keep = doc.table.as_deref().map(|view| KeptTableState {
            sheet: view.sheet,
            scroll: view.scroll,
            selection: view.selection,
            card_scroll: view.card_scroll,
            card_closed: view.card_closed,
            bar_scroll: view.bar_scroll,
            bar_revealed: view.bar_revealed,
            frozen: view.frozen,
            widths: view.widths.clone(),
            diff_only: view.diff_only,
        });
        let fresh = Document::table_diff(id, title, old_title, new_title, diff);
        replace_document(doc, fresh, self.file_associations.as_deref());
        if let (Some(state), Some(view)) = (keep, doc.table.as_deref_mut()) {
            view.sheet = state.sheet;
            view.scroll = state.scroll;
            view.selection = state.selection;
            view.card_scroll = state.card_scroll;
            view.card_closed = state.card_closed;
            view.bar_scroll = state.bar_scroll;
            view.bar_revealed = state.bar_revealed;
            view.frozen = state.frozen;
            view.widths = state.widths;
            view.diff_only = state.diff_only && !view.diff_rows.iter().all(Vec::is_empty);
            let last_sheet = view.table().map_or(0, |t| t.sheets.len().saturating_sub(1));
            view.sheet = view.sheet.min(last_sheet);
            view.rebuild_visible_rows_for_sheet();
        }
        Some(index)
    }
}
