//! 表格差异的导航：上一处、下一处改动，以及「仅显示改动」开关。

use super::*;

impl App {
    /// 当前标签是否显示表格差异。
    pub(crate) fn table_diff_active(&self) -> bool {
        self.editor.active().is_some_and(|doc| doc.is_table_diff())
    }

    /// 当前选区所在改动在所有改动中的序号（从 0 起）；选区不在改动格上时为 `None`。
    fn table_diff_current_spot(&self) -> Option<usize> {
        let doc = self.editor.active()?;
        let diff = doc.table_diff.as_deref()?;
        let view = doc.table.as_deref()?;
        let (row, column) = view.selection.1;
        let raw_row = view.sheet_row(row);
        let sheet = view.sheet;
        diff.spots
            .iter()
            .position(|&spot| spot == (sheet, raw_row, column))
    }

    /// 返回表格差异的当前位置（从 1 起；选区不在改动格上时为 0）和改动总数。
    pub(crate) fn table_diff_navigation(&self) -> (usize, usize) {
        let total = self
            .editor
            .active()
            .and_then(|doc| doc.table_diff.as_deref())
            .map_or(0, |diff| diff.spots.len());
        if total == 0 {
            return (0, 0);
        }
        let current = self.table_diff_current_spot().map_or(0, |index| index + 1);
        (current, total)
    }

    /// 表格差异是否只显示有改动的行。
    pub(crate) fn table_diff_only(&self) -> bool {
        self.editor
            .active()
            .and_then(|doc| doc.table.as_deref())
            .is_some_and(|view| view.diff_only)
    }

    /// 跳到表格差异的上一处（`forward` 为假）或下一处改动；到首尾时绕回。
    pub(crate) fn step_table_diff(&mut self, forward: bool) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(diff) = doc.table_diff.clone() else {
            return;
        };
        let total = diff.spots.len();
        if total == 0 {
            return;
        }
        let target = {
            let Some(view) = doc.table.as_deref() else {
                return;
            };
            let (row, column) = view.selection.1;
            let current = (view.sheet, view.sheet_row(row), column);
            let index = if let Some(index) = diff.spots.iter().position(|&spot| spot == current) {
                if forward {
                    (index + 1) % total
                } else {
                    (index + total - 1) % total
                }
            } else if forward {
                diff.spots
                    .iter()
                    .position(|&spot| spot > current)
                    .unwrap_or(0)
            } else {
                diff.spots
                    .iter()
                    .rposition(|&spot| spot < current)
                    .unwrap_or(total - 1)
            };
            diff.spots[index]
        };
        self.goto_table_diff_spot(target);
    }

    /// 切换到改动格 `(工作表, 显示行, 列)`：必要时换工作表，选中该格并滚动到完整可见。
    fn goto_table_diff_spot(&mut self, (sheet, raw_row, column): (usize, usize, usize)) {
        if !self
            .editor
            .active()
            .is_some_and(|doc| doc.table_diff.is_some())
        {
            return;
        }
        let cell = {
            let Some(view) = self.active_table_mut() else {
                return;
            };
            if view.sheet != sheet {
                view.sheet = sheet;
                view.scroll = (0.0, 0.0);
                view.card_scroll = 0.0;
                view.card_closed = false;
                view.bar_revealed = false;
                view.rebuild_visible_rows_for_sheet();
            }
            let Some(table) = view.table().cloned() else {
                return;
            };
            let Some(active_sheet) = table.sheets.get(sheet) else {
                return;
            };
            let column = column.min(active_sheet.columns.saturating_sub(1));
            // 只显示改动时，改动行在显示行中的序号可能不同。
            let row = match &view.visible_rows {
                Some(rows) => rows
                    .iter()
                    .position(|&raw| raw == raw_row)
                    .unwrap_or_else(|| {
                        rows.iter()
                            .enumerate()
                            .min_by_key(|&(_, &raw)| raw.abs_diff(raw_row))
                            .map_or(0, |(index, _)| index)
                    }),
                None => raw_row.min(active_sheet.row_count().saturating_sub(1)),
            };
            let row = view.final_display_row(row);
            (row, column)
        };
        self.set_table_selection(cell, cell, true);
        self.refresh_table_search_rows();
        self.request_redraw();
    }

    /// 切换表格差异是否只显示有改动的行，尽量选中改动格。
    pub(crate) fn toggle_table_diff_only(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(diff) = doc.table_diff.clone() else {
            return;
        };
        if diff.spots.is_empty() {
            return;
        }
        let current = doc.table.as_deref().map(|view| {
            let (row, column) = view.selection.1;
            (view.sheet, view.sheet_row(row), column)
        });
        let cell = {
            let Some(view) = self.active_table_mut() else {
                return;
            };
            view.diff_only = !view.diff_only;
            view.card_closed = false;
            view.rebuild_visible_rows_for_sheet();
            let Some(table) = view.table().cloned() else {
                return;
            };
            let sheet = view.sheet;
            let Some(active_sheet) = table.sheets.get(sheet) else {
                return;
            };
            let mapped = current.and_then(|(current_sheet, raw_row, column)| {
                if current_sheet != sheet {
                    return None;
                }
                let row = match &view.visible_rows {
                    Some(rows) => rows.iter().position(|&raw| raw == raw_row)?,
                    None => (raw_row < active_sheet.row_count()).then_some(raw_row)?,
                };
                Some((row, column))
            });
            let cell = mapped.unwrap_or_else(|| {
                // 选中的格在只显示改动时被隐藏：改选当前工作表的第一处改动。
                (diff.spots.iter())
                    .find(|&&(spot_sheet, _, _)| spot_sheet == sheet)
                    .map_or((0, 0), |&(_, spot_row, spot_column)| {
                        let row = match &view.visible_rows {
                            Some(rows) => rows.iter().position(|&raw| raw == spot_row).unwrap_or(0),
                            None => spot_row,
                        };
                        (row, spot_column)
                    })
            });
            let row = cell
                .0
                .min(view.display_row_count(active_sheet).saturating_sub(1));
            let column = cell.1.min(active_sheet.columns.saturating_sub(1));
            (row, column)
        };
        self.set_table_selection(cell, cell, true);
        self.refresh_table_search_rows();
        self.request_redraw();
    }
}
