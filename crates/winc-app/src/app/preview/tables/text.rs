//! 表格预览中的文字选区：在单元格文字上拖选部分文字，只读、可复制，不编辑。
//!
//! 选区两端是（显示行，列，单元格文字中的字符偏移）。拖动经过多格时按行、列顺序选取：起止格取
//! 选中的片段，中间的格取全部文字；复制时同一行内格之间用制表符、行之间用换行分开。

use cpui_render::Font;
use winc_editor::DocumentId;
use winc_preview::table::parse_numeric;

use super::TableHit;
use crate::app::App;

/// 单元格文字左右的留白（逻辑像素，与绘制表格时相同）。
const CELL_PAD: f32 = 8.0;

/// 文字选区的一端：（显示行，列，单元格文字中的字符偏移）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TableTextPos {
    /// 显示行号（筛选、排序之后）。
    pub row: usize,
    /// 列号。
    pub column: usize,
    /// 单元格文字中的字符偏移（从 0 起，在行尾时为字符数）。
    pub offset: usize,
}

/// 当前格卡片里的文字：各行文字、每行的原点（窗口坐标）、行高与滚动位置。绘制时写入，供卡片里
/// 的文字选区换算位置。
#[derive(Debug, Clone, Default)]
pub(crate) struct CardText {
    /// 换好的各行文字。
    pub lines: Vec<String>,
    /// 第一行文字左上角的窗口坐标（逻辑像素）。
    pub origin: (f32, f32),
    /// 行高（逻辑像素）。
    pub line_h: f32,
    /// 卡片里的滚动位置（逻辑像素）。
    pub scroll: f32,
}

/// 卡片中拖选的文字选区：位置是（行号，行内字符偏移）。
#[derive(Debug, Clone)]
pub(crate) struct TableCardSelection {
    /// 选区所属的文档。
    pub doc: DocumentId,
    /// 选区所在的工作表。
    pub sheet: usize,
    /// 卡片所属的单元格（显示行，列）。
    pub cell: (usize, usize),
    /// 按下处与当前处：（行号，字符偏移）。
    pub anchor: (usize, usize),
    /// 见 [`Self::anchor`]。
    pub head: (usize, usize),
}

/// 表格中拖选的文字选区：`anchor` 是按下的一端，`head` 是当前拖动的一端。
#[derive(Debug, Clone)]
pub(crate) struct TableTextSelection {
    /// 选区所属的文档。
    pub doc: DocumentId,
    /// 选区所在的工作表。
    pub sheet: usize,
    /// 按下处。
    pub anchor: TableTextPos,
    /// 当前拖动处。
    pub head: TableTextPos,
}

impl TableTextSelection {
    /// 按阅读顺序排好的起点与终点（含两者）。
    fn ordered(&self) -> (TableTextPos, TableTextPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// 选区覆盖的单元格矩形：（最小行，最大行，最小列，最大列）。
    fn rows_cols(&self) -> (usize, usize, usize, usize) {
        let (start, end) = self.ordered();
        (
            start.row.min(end.row),
            start.row.max(end.row),
            start.column.min(end.column),
            start.column.max(end.column),
        )
    }

    /// 第 `row` 行第 `column` 列中被选中的字符范围（从 0 起，左闭右开）。
    ///
    /// 起点、终点所在的格只取对应的片段，矩形内其余的格取全部文字。
    fn range_in(&self, row: usize, column: usize, count: usize) -> Option<(usize, usize)> {
        let (start, end) = self.ordered();
        if start == end {
            return None;
        }
        let (min_row, max_row, min_col, max_col) = self.rows_cols();
        if !(min_row..=max_row).contains(&row) || !(min_col..=max_col).contains(&column) {
            return None;
        }
        let start_cell = (start.row, start.column) == (row, column);
        let end_cell = (end.row, end.column) == (row, column);
        let (from, to) = match (start_cell, end_cell) {
            (true, true) => (start.offset.min(count), end.offset.min(count)),
            (true, false) => (start.offset.min(count), count),
            (false, true) => (0, end.offset.min(count)),
            (false, false) => (0, count),
        };
        (from < to).then_some((from, to))
    }
}

impl App {
    /// 清空表格中的文字选区（单元格里的和卡片里的）；有选区时重画。
    pub(crate) fn clear_table_text_selection(&mut self) {
        let changed = self.preview.tables.text.take().is_some();
        let changed = changed | self.preview.tables.card_text.take().is_some();
        if changed {
            self.request_redraw();
        }
    }

    /// 清空卡片中的文字选区（卡片没有显示时调用）。
    pub(crate) fn clear_table_card_selection(&mut self) {
        if self.preview.tables.card_text.take().is_some() {
            self.request_redraw();
        }
    }

    /// 返回 (`x`, `y`) 指向的单元格文字中的位置：（显示行，列，字符偏移）。
    ///
    /// 只按单元格显示的第一行文字换算；点在文字左侧为 0，右侧为行末。`clamp` 为真时表格外的
    /// 点算作最近的一格（拖选时鼠标移出表格）。
    pub(crate) fn table_text_pos(&self, x: f32, y: f32, clamp: bool) -> Option<TableTextPos> {
        let doc = self.editor.active()?;
        let view = doc.table.as_deref()?;
        let table = view.table()?;
        let sheet = table.sheets.get(view.sheet)?;
        let TableHit::Cell(row, column) =
            self.preview.table_layout.hit(x, y, view.scroll, clamp)?
        else {
            return None;
        };
        // 合并的格：文字在区域的左上角那一格，按整个区域的宽度换算（筛选、排序后不处理合并）。
        let (row, column, right) = match sheet.merge_at(row, column) {
            Some(merge) if !view.is_filtered_or_sorted() => {
                (merge.top, merge.left, merge.right + 1)
            }
            _ => (row, column, column + 1),
        };
        let layout = &self.preview.table_layout;
        let (&left_edge, &right_edge) = (layout.edges.get(column)?, layout.edges.get(right)?);
        let cell_left = layout.body.x + left_edge - view.scroll.0;
        let cell_w = right_edge - left_edge;
        let raw_row = view.sheet_row(row);
        let text = sheet.cell(raw_row, column);
        let line = text.split('\n').next().unwrap_or(text);
        let line = line.trim_end_matches('\r');
        let size = self.fonts.ui;
        let font = Font::ui(size);
        let room = (cell_w - 2.0 * CELL_PAD).max(0.0);
        if room <= 0.0 {
            return Some(TableTextPos {
                row,
                column,
                offset: 0,
            });
        }
        let line_w = self.fonts().measure(font, line);
        let numeric = parse_numeric(line).is_some();
        let start_x = if numeric && line_w <= room {
            cell_left + cell_w - CELL_PAD - line_w
        } else {
            cell_left + CELL_PAD
        };
        let mut offset = 0usize;
        for (i, ch) in line.char_indices() {
            let prefix = &line[..i + ch.len_utf8()];
            if start_x + self.fonts().measure(font, prefix) <= x {
                offset += 1;
            } else {
                break;
            }
        }
        Some(TableTextPos {
            row,
            column,
            offset,
        })
    }

    /// 在表格的单元格文字上按下：建立新的文字选区（起点与终点都在按下处）。
    ///
    /// 返回是否找到了文字上的位置。之后拖动时由 [`App::drag_table_text`] 更新终点。
    pub(crate) fn begin_table_text_selection(&mut self, x: f32, y: f32) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let Some(view) = doc.table.as_deref() else {
            return false;
        };
        if view.table().is_none() {
            return false;
        }
        let (doc_id, sheet) = (doc.id, view.sheet);
        let Some(pos) = self.table_text_pos(x, y, false) else {
            return false;
        };
        self.preview.tables.text = Some(TableTextSelection {
            doc: doc_id,
            sheet,
            anchor: pos,
            head: pos,
        });
        self.request_redraw();
        true
    }

    /// 拖着选单元格文字时鼠标移到 (`x`, `y`)：更新文字选区的终点。
    pub(crate) fn drag_table_text(&mut self, x: f32, y: f32) {
        let Some(pos) = self.table_text_pos(x, y, true) else {
            return;
        };
        let Some(selection) = self.preview.tables.text.as_mut() else {
            return;
        };
        if selection.head != pos {
            selection.head = pos;
            self.request_redraw();
        }
    }

    /// 双击（`count` 为 2）把文字选区扩大为按下处的词，三击扩大为整格文字。
    pub(crate) fn expand_table_text_selection(&mut self, count: u8) {
        let Some(selection) = self.preview.tables.text.as_ref() else {
            return;
        };
        let (doc_id, sheet_index, pos) = (selection.doc, selection.sheet, selection.head);
        let Some(doc) = self.editor.active() else {
            return;
        };
        if doc.id != doc_id {
            return;
        }
        let Some(view) = doc.table.as_deref() else {
            return;
        };
        if view.sheet != sheet_index {
            return;
        }
        let Some(table) = view.table() else {
            return;
        };
        let Some(sheet) = table.sheets.get(sheet_index) else {
            return;
        };
        let chars: Vec<char> = sheet
            .cell(view.sheet_row(pos.row), pos.column)
            .chars()
            .collect();
        if chars.is_empty() {
            return;
        }
        let (from, to) = if count >= 3 {
            (0, chars.len())
        } else {
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            let at = pos.offset.min(chars.len() - 1);
            if !is_word(chars[at]) {
                (at, at + 1)
            } else {
                let mut from = at;
                while from > 0 && is_word(chars[from - 1]) {
                    from -= 1;
                }
                let mut to = at + 1;
                while to < chars.len() && is_word(chars[to]) {
                    to += 1;
                }
                (from, to)
            }
        };
        if let Some(selection) = self.preview.tables.text.as_mut() {
            selection.anchor = TableTextPos {
                row: pos.row,
                column: pos.column,
                offset: from,
            };
            selection.head = TableTextPos {
                row: pos.row,
                column: pos.column,
                offset: to,
            };
        }
        self.request_redraw();
    }

    /// 返回 (`x`, `y`) 在当前格卡片文字中的位置：（行号，行内字符偏移）；卡片外的点取最近的位置。
    pub(crate) fn table_card_pos(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let layout = &self.preview.table_layout;
        let card = layout.card_text.as_ref()?;
        if card.lines.is_empty() || card.line_h <= 0.0 {
            return None;
        }
        let scroll = crate::layout::drawn_scroll(card.scroll);
        let rel = (y - card.origin.1 + scroll) / card.line_h;
        let index = (rel.max(0.0).floor() as usize).min(card.lines.len() - 1);
        let line = &card.lines[index];
        let font = Font::ui(self.fonts.ui);
        let mut offset = 0usize;
        for (i, ch) in line.char_indices() {
            let prefix = &line[..i + ch.len_utf8()];
            if card.origin.0 + self.fonts().measure(font, prefix) <= x {
                offset += 1;
            } else {
                break;
            }
        }
        Some((index, offset))
    }

    /// 在当前格的卡片里按下：建立卡片中的文字选区（起点与终点都在按下处）。
    pub(crate) fn begin_table_card_selection(&mut self, x: f32, y: f32) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(view) = doc.table.as_deref() else {
            return;
        };
        if view.table().is_none() {
            return;
        }
        let (doc_id, sheet, cell) = (doc.id, view.sheet, view.selection.1);
        let Some(pos) = self.table_card_pos(x, y) else {
            return;
        };
        self.preview.tables.text = None;
        self.preview.tables.card_text = Some(TableCardSelection {
            doc: doc_id,
            sheet,
            cell,
            anchor: pos,
            head: pos,
        });
        self.request_redraw();
    }

    /// 在卡片里拖着选文字时鼠标移到 (`x`, `y`)：更新选区的终点。
    pub(crate) fn drag_table_card(&mut self, x: f32, y: f32) {
        let Some(pos) = self.table_card_pos(x, y) else {
            return;
        };
        let Some(selection) = self.preview.tables.card_text.as_mut() else {
            return;
        };
        if selection.head != pos {
            selection.head = pos;
            self.request_redraw();
        }
    }

    /// 双击（`count` 为 2）把卡片里的文字选区扩大为按下处的词，三击选中卡片里的全部文字。
    pub(crate) fn expand_table_card_selection(&mut self, count: u8) {
        let Some(selection) = self.preview.tables.card_text.as_ref() else {
            return;
        };
        let Some(card) = self.preview.table_layout.card_text.as_ref() else {
            return;
        };
        let (line_index, offset) = selection.head;
        let Some(line) = card.lines.get(line_index) else {
            return;
        };
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            return;
        }
        let (anchor, head) = if count >= 3 {
            let last = card.lines.len().saturating_sub(1);
            let last_chars = card.lines.get(last).map_or(0, |line| line.chars().count());
            ((0usize, 0usize), (last, last_chars))
        } else {
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            let at = offset.min(chars.len() - 1);
            let (from, to) = if !is_word(chars[at]) {
                (at, at + 1)
            } else {
                let mut from = at;
                while from > 0 && is_word(chars[from - 1]) {
                    from -= 1;
                }
                let mut to = at + 1;
                while to < chars.len() && is_word(chars[to]) {
                    to += 1;
                }
                (from, to)
            };
            ((line_index, from), (line_index, to))
        };
        if let Some(selection) = self.preview.tables.card_text.as_mut() {
            selection.anchor = anchor;
            selection.head = head;
        }
        self.request_redraw();
    }

    /// 松开鼠标：卡片里只按下没有拖动时清掉空的文字选区。
    pub(crate) fn finish_table_card_drag(&mut self) {
        if let Some(selection) = self.preview.tables.card_text.as_ref()
            && selection.anchor == selection.head
        {
            self.preview.tables.card_text = None;
            self.request_redraw();
        }
    }

    /// 卡片 `cell` 的文字选区中 `lines` 各行被选中的字符范围：（行号，起始，结束）；没有选区
    /// 时为空。
    pub(crate) fn table_card_line_ranges_for(
        &self,
        lines: &[String],
        cell: (usize, usize),
    ) -> Vec<(usize, usize, usize)> {
        let Some(selection) = self.preview.tables.card_text.as_ref() else {
            return Vec::new();
        };
        if selection.cell != cell {
            return Vec::new();
        }
        let (start, end) = if selection.anchor <= selection.head {
            (selection.anchor, selection.head)
        } else {
            (selection.head, selection.anchor)
        };
        if start == end {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if index < start.0 || index > end.0 {
                continue;
            }
            let count = line.chars().count();
            let from = if index == start.0 {
                start.1.min(count)
            } else {
                0
            };
            let to = if index == end.0 {
                end.1.min(count)
            } else {
                count
            };
            if from < to {
                out.push((index, from, to));
            }
        }
        out
    }

    /// 返回卡片中选中的文字；没有卡片文字选区或选区为空时返回 `None`。
    pub(crate) fn table_card_selected(&self) -> Option<String> {
        let selection = self.preview.tables.card_text.as_ref()?;
        let doc = self.editor.active()?;
        if doc.id != selection.doc {
            return None;
        }
        let view = doc.table.as_deref()?;
        if view.sheet != selection.sheet || view.selection.1 != selection.cell {
            return None;
        }
        let card = self.preview.table_layout.card_text.as_ref()?;
        let mut parts = Vec::new();
        for (index, from, to) in self.table_card_line_ranges_for(&card.lines, selection.cell) {
            let line = card.lines.get(index)?;
            parts.push(slice_chars(line, from, to));
        }
        let text = parts.join("\n");
        (!text.is_empty()).then_some(text)
    }

    /// 松开鼠标：只按下没有拖动（起点与终点相同）时清掉空的文字选区。
    pub(crate) fn finish_table_text_drag(&mut self) {
        if let Some(selection) = self.preview.tables.text.as_ref()
            && selection.anchor == selection.head
        {
            self.preview.tables.text = None;
            self.request_redraw();
        }
    }

    /// 返回第 `row` 个显示行第 `column` 列中被文字选区选中的字符范围（从 0 起，左闭右开）。
    ///
    /// 不在选区中或选区为空时返回 `None`。`sheet_row` 是这一行的源行号（调用方已知）。
    pub(crate) fn table_text_cell_range(
        &self,
        doc: DocumentId,
        sheet_index: usize,
        row: usize,
        column: usize,
        cell_text: &str,
    ) -> Option<(usize, usize)> {
        let selection = self.preview.tables.text.as_ref()?;
        if selection.doc != doc || selection.sheet != sheet_index {
            return None;
        }
        let count = cell_text.chars().count();
        selection.range_in(row, column, count)
    }

    /// 返回文字选区选中的文字；没有文字选区或选区为空时返回 `None`。
    pub(crate) fn table_text_selected(&self) -> Option<String> {
        let selection = self.preview.tables.text.as_ref()?;
        let (start, end) = selection.ordered();
        if start == end {
            return None;
        }
        let doc = self.editor.active()?;
        if doc.id != selection.doc {
            return None;
        }
        let view = doc.table.as_deref()?;
        if view.sheet != selection.sheet {
            return None;
        }
        let table = view.table()?;
        let sheet = table.sheets.get(view.sheet)?;
        let rows = view.display_row_count(sheet);
        if rows == 0 || sheet.columns == 0 || start.row >= rows {
            return None;
        }
        let (min_row, max_row, min_col, max_col) = selection.rows_cols();
        let max_row = max_row.min(rows - 1);
        let max_col = max_col.min(sheet.columns - 1);
        let min_col = min_col.min(max_col);
        let mut lines = Vec::new();
        for row in min_row..=max_row {
            let raw_row = view.sheet_row(row);
            let mut parts = Vec::new();
            for column in min_col..=max_col {
                let text = sheet.cell(raw_row, column);
                let count = text.chars().count();
                let part = match selection.range_in(row, column, count) {
                    Some((from, to)) => slice_chars(text, from, to),
                    None => String::new(),
                };
                parts.push(part);
            }
            if parts.iter().all(String::is_empty) && row == max_row && max_row > min_row {
                continue;
            }
            lines.push(parts.join("\t"));
        }
        let text = lines.join("\n");
        (!text.is_empty()).then_some(text)
    }
}

/// 返回 `text` 中从第 `start` 个字符到第 `end` 个字符（至多）的文字。
fn slice_chars(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}
