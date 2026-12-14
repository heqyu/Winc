//! 表格预览中的查找：在单元格文字里查找，供查找条（`⌘F`）使用。
//!
//! 与文本查找共用查找条的查询与选项（区分大小写、全字、正则），但以单元格为单位计数：一个
//! 单元格里有几处命中都算一处，上一处、下一处按工作表、行、列顺序移动。查找整本工作簿：只看
//! 各工作表筛选、排序之后显示的行；命中在别的页签时自动切换过去。超大表格按时间片推进，按键
//! 时不会长时间阻塞界面。
//!
//! 查找条在表格上默认开启「只显示匹配的行」：当前工作表只显示有匹配的行，以及尚未搜索到的行
//! （搜索完成前不隐藏任何行）。行过滤叠加在筛选、排序之后的显示行上。

use std::time::{Duration, Instant};

use cpui_render::Rect;
use winc_editor::{DocumentId, TableView, TextSearch};
use winc_preview::table::Table;

use crate::app::App;

/// 一次查找所依据的文档、表格与条件；变化时从头查找。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableSearchKey {
    pub(crate) doc: DocumentId,
    pub(crate) revision: u64,
    /// 表格的 `Arc` 指针地址，区分同一版本的两份结果。
    pub(crate) table: usize,
    /// 可见行映射的变化次数：筛选、排序后结果按新的显示行重新计算。
    pub(crate) generation: u64,
    pub(crate) query: String,
    pub(crate) case_sensitive: bool,
    pub(crate) whole_word: bool,
    pub(crate) regex: bool,
}

/// 命中的单元格：（工作表，筛选排序后的显示行号，列号）。
pub(crate) type TableMatch = (usize, usize, usize);

/// 行过滤结果所依据的状态：（文档，工作表，表格的版本号，查找的版本，命中数，扫描断点）。
/// 各项都没变时不必重建 [`TableView::search_rows`]。
type RowsStamp = (DocumentId, usize, u64, u64, usize, Option<TableMatch>);

/// 表格查找的状态：匹配的单元格、当前一处，以及尚未扫描完的位置。
#[derive(Debug, Default)]
pub(crate) struct TableSearch {
    key: Option<TableSearchKey>,
    /// 按条件编译好的匹配器；查询为空或正则有误时为 `None`。
    matcher: Option<TextSearch>,
    /// 查询无法编译时的错误说明。
    error: Option<String>,
    /// 命中的单元格（工作表，显示行号，列号），按工作表、行、列升序。
    matches: Vec<TableMatch>,
    /// 当前命中在 `matches` 中的下标。
    current: Option<usize>,
    /// 下一次扫描开始的位置（工作表，显示行号，列号）；扫完时为 `None`。
    resume: Option<TableMatch>,
    /// 条件变化后还没有开始扫描：第一次只用 `FIRST_SLICE`。
    fresh: bool,
    /// 本帧已经扫描过一次。
    scanned: bool,
    /// 本帧只处理变化，不续查（见 [`TableSearch::begin_frame`]）。
    holding: bool,
    /// 扫描尚未完成时等待执行的跳转：（起点，是否反向）。
    pending: Option<(TableMatch, bool)>,
    /// 命中数是否已达到保存上限：计数是下限，不再继续扫描。
    capped: bool,
    /// 各工作表筛选、排序后的显示行映射（下标为工作表序号，`None` 为全部行）；条件变化时重算。
    visible: Vec<Option<Vec<usize>>>,
    /// 查找结果重置的次数：条件、版本变化时递增。
    version: u64,
    /// 上次建立行过滤时的状态，见 [`RowsStamp`]。
    rows_stamp: Option<RowsStamp>,
    /// 查找条在哪个表格文档上：换到另一个表格文档时重新默认开启「只显示匹配的行」。
    filtered_doc: Option<DocumentId>,
}

impl TableSearch {
    /// 命中的单元格（工作表，显示行号，列号）。
    pub(crate) fn matches(&self) -> &[TableMatch] {
        &self.matches
    }

    /// 第 `sheet` 张工作表中有命中的单元格；按行、列升序。
    pub(crate) fn matches_for(&self, sheet: usize) -> &[TableMatch] {
        let start = self.matches.partition_point(|&(s, _, _)| s < sheet);
        let end = start + self.matches[start..].partition_point(|&(s, _, _)| s == sheet);
        &self.matches[start..end]
    }

    /// 当前命中的单元格。
    pub(crate) fn current_match(&self) -> Option<TableMatch> {
        self.current.map(|i| self.matches[i])
    }

    /// 第 `sheet` 张工作表前多少个显示行（筛选排序之后）已经搜索过；尚未搜索到的行不隐藏。
    pub(crate) fn scanned_rows(&self, sheet: usize, base_len: usize) -> usize {
        match self.resume {
            None => base_len,
            Some((at, row, _)) => match sheet.cmp(&at) {
                std::cmp::Ordering::Less => base_len,
                std::cmp::Ordering::Equal => row.min(base_len),
                std::cmp::Ordering::Greater => 0,
            },
        }
    }

    /// 当前命中在全部命中中的序号（从 0 起）。
    pub(crate) fn current_index(&self) -> Option<usize> {
        self.current
    }

    /// 命中总数。
    pub(crate) fn total(&self) -> usize {
        self.matches.len()
    }

    /// 查询的错误说明（正则语法错误）。
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 是否已经扫描完当前表格。
    pub(crate) fn is_complete(&self) -> bool {
        self.resume.is_none()
    }

    /// 是否有等待执行的跳转。
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// 命中数是否已达到保存上限，此时计数是下限。
    pub(crate) fn exceeds_limit(&self) -> bool {
        self.capped
    }

    /// 结果是否属于文档 `doc`。
    pub(crate) fn is_for(&self, doc: DocumentId) -> bool {
        self.key.as_ref().is_some_and(|key| key.doc == doc)
    }

    /// 清空查找结果并释放匹配列表与编译好的匹配器。
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// 记录等待执行的跳转：扫描还没找到 `pos` 之后（或之前）的命中。
    pub(crate) fn set_pending(&mut self, pos: TableMatch, backwards: bool) {
        self.pending = Some((pos, backwards));
    }

    /// 开始绘制一帧前的查找，须与 [`TableSearch::end_frame`] 成对调用。
    ///
    /// 上一帧之后已经查过（按键时的查找）时，本帧只处理条件的变化，不续查：一次按键到出帧
    /// 只占一个时间片。
    pub(crate) fn begin_frame(&mut self) {
        self.holding = std::mem::take(&mut self.scanned);
    }

    /// 结束绘制一帧前的查找。
    pub(crate) fn end_frame(&mut self) {
        self.holding = false;
        self.scanned = false;
    }

    /// 按 `key` 的条件查找，最多耗时 `slice`；条件变化时从头查找。`view` 当前的筛选、排序
    /// 条件决定各工作表要查找的显示行。
    pub(crate) fn update(
        &mut self,
        key: TableSearchKey,
        table: &Table,
        view: &TableView,
        slice: Duration,
    ) {
        if self.key.as_ref() != Some(&key) {
            self.reset(key, table, view);
        }
        self.scan(table, slice);
    }

    /// 条件变化：重新编译匹配器、清空结果，按当前各工作表的筛选排序条件重算显示行，下次扫描
    /// 从头开始。
    fn reset(&mut self, key: TableSearchKey, table: &Table, view: &TableView) {
        self.matcher = None;
        self.error = None;
        if !key.query.is_empty() {
            match TextSearch::new(&key.query, key.case_sensitive, key.whole_word, key.regex) {
                Ok(matcher) => self.matcher = Some(matcher),
                Err(error) => self.error = Some(error),
            }
        }
        self.matches.clear();
        self.current = None;
        self.pending = None;
        self.capped = false;
        self.fresh = true;
        self.resume = self.matcher.is_some().then_some((0, 0, 0));
        self.key = Some(key);
        self.version = self.version.wrapping_add(1);
        self.rows_stamp = None;
        self.visible = table
            .sheets
            .iter()
            .enumerate()
            .map(|(index, sheet)| {
                view.filters
                    .get(&index)
                    .and_then(|filter| filter.compute_rows(sheet))
            })
            .collect();
    }

    /// 从断点起扫描一个时间片，命中的单元格追加到 `matches`。
    fn scan(&mut self, table: &Table, slice: Duration) {
        if self.holding && !self.fresh {
            return;
        }
        let slice = if std::mem::take(&mut self.fresh) {
            winc_editor::FIRST_SEARCH_SLICE
        } else {
            slice
        };
        let Some((mut sheet_index, mut row, mut column)) = self.resume else {
            return;
        };
        let Some(matcher) = self.matcher.as_ref() else {
            self.resume = None;
            self.scanned = true;
            return;
        };
        let started = Instant::now();
        let mut cells = 0usize;
        while sheet_index < table.sheets.len() {
            let sheet = &table.sheets[sheet_index];
            let visible = self
                .visible
                .get(sheet_index)
                .and_then(|rows| rows.as_deref());
            let rows = visible.map_or(sheet.row_count(), <[usize]>::len);
            while row < rows {
                let raw = visible.map_or(row, |rows| rows[row]);
                while column < sheet.columns {
                    cells += 1;
                    if cells.is_multiple_of(CLOCK_CELLS) && started.elapsed() >= slice {
                        self.resume = Some((sheet_index, row, column));
                        self.scanned = true;
                        return;
                    }
                    let text = sheet.cell(raw, column);
                    if !text.is_empty() && matcher.is_match(text) {
                        // 命中太多时只留前一批：计数是下限，导航在其中绕回，不再继续扫描。
                        if self.matches.len() >= winc_editor::MAX_MATCHES {
                            self.capped = true;
                            self.resume = None;
                            self.scanned = true;
                            return;
                        }
                        self.matches.push((sheet_index, row, column));
                    }
                    column += 1;
                }
                row += 1;
                column = 0;
            }
            sheet_index += 1;
            row = 0;
            column = 0;
        }
        self.resume = None;
        self.scanned = true;
    }

    /// 返回从 `pos` 起的下一处命中（`backwards` 时是上一处）并设为当前命中；到一端后绕回。
    ///
    /// 扫描尚未完成，且已经找到的命中里没有下一处时返回 `None`，由调用方记下等待的跳转，
    /// 扫描推进后再试。
    pub(crate) fn next_from(&mut self, pos: TableMatch, backwards: bool) -> Option<usize> {
        let len = self.matches.len();
        if len == 0 {
            return None;
        }
        let complete = self.is_complete();
        // 当前命中正好是选区所在的格时，上一处、下一处都要离开这一格。
        let skip = self.current_match() == Some(pos);
        let index = if backwards {
            // 反向查找总是找严格在选区之前的命中：选中的格里有一处命中时反向要跳过它。
            let before = self.matches.partition_point(|&cell| cell < pos);
            if before > 0 {
                before - 1
            } else if complete {
                len - 1
            } else {
                return None;
            }
        } else {
            let at = if skip {
                self.matches.partition_point(|&cell| cell <= pos)
            } else {
                self.matches.partition_point(|&cell| cell < pos)
            };
            if at < len {
                at
            } else if complete {
                0
            } else {
                return None;
            }
        };
        self.current = Some(index);
        Some(index)
    }

    /// 扫描推进后执行等待的跳转：找到下一处时返回它在 `matches` 中的下标。
    ///
    /// 扫描已经完成仍没有命中时放弃这次跳转。
    pub(crate) fn resolve_pending(&mut self) -> Option<usize> {
        let (pos, backwards) = self.pending?;
        let found = self.next_from(pos, backwards);
        if found.is_some() || self.is_complete() {
            self.pending = None;
        }
        found
    }
}

/// 扫描时检查一次时钟之间处理的单元格数。
const CLOCK_CELLS: usize = 4096;

impl App {
    /// 当前标签显示着表格，并且查找应作用于表格：只看表格，或分栏时最近一次点在表格上。
    pub(crate) fn table_find_subject(&self) -> bool {
        self.editor.active().is_some_and(|doc| {
            doc.table
                .as_deref()
                .is_some_and(|view| view.table().is_some())
                && (!doc.shows_text() || self.preview.table_layout.focused)
        })
    }

    /// 查找条正开着，并且查找作用于表格。
    pub(crate) fn table_find_active(&self) -> bool {
        self.bars.find.open && self.table_find_subject()
    }

    /// 表格查找是否还要继续推进：查找条开着但没扫完，或等着跳到尚未找到的下一处。
    pub(crate) fn table_find_scanning(&self) -> bool {
        self.table_find_subject()
            && (self.preview.table_search.has_pending()
                || (self.bars.find.open && !self.preview.table_search.is_complete()))
    }

    /// 当前表格中选中的单元格：（工作表，筛选排序后的显示行号，列号）。
    fn table_find_cell(&self) -> Option<TableMatch> {
        let view = self.editor.active()?.table.as_deref()?;
        view.table()?;
        let (row, column) = view.selection.1;
        Some((view.sheet, view.sheet_base_row(row), column))
    }

    /// 用查找条当前的条件推进表格查找，最多耗时 `slice`。
    fn update_table_search(&mut self, slice: Duration) {
        let Some(index) = self.editor.active else {
            return;
        };
        let doc_id = self.editor.documents[index].id;
        let Some(view) = self.editor.documents[index].table.as_deref() else {
            return;
        };
        let Some(table) = view.table() else {
            return;
        };
        let key = TableSearchKey {
            doc: doc_id,
            revision: view.revision,
            table: std::sync::Arc::as_ptr(table) as usize,
            generation: view.generation,
            query: self.bars.search.query.clone(),
            case_sensitive: self.bars.search.case_sensitive,
            whole_word: self.bars.search.whole_word,
            regex: self.bars.search.regex,
        };
        self.preview.table_search.update(key, table, view, slice);
    }

    /// 表格查找的上一处（`backwards`）、下一处命中。
    pub(crate) fn table_find_step(&mut self, backwards: bool) {
        self.update_table_search(winc_editor::SEARCH_SLICE);
        let Some(pos) = self.table_find_cell() else {
            return;
        };
        let found = self.preview.table_search.next_from(pos, backwards);
        if found.is_none() && !self.preview.table_search.is_complete() {
            self.preview.table_search.set_pending(pos, backwards);
        }
        // 先按新的查找结果更新行过滤，再把命中的格换算成新的显示行选中。
        self.refresh_table_search_rows();
        if let Some(index) = found {
            self.reveal_table_match(index);
        }
        self.request_redraw();
    }

    /// 切换表格查找的「只显示匹配的行」：翻转开关后按命中重建显示行。
    pub(crate) fn toggle_table_row_filter(&mut self) {
        self.bars.find.filter_lines = !self.bars.find.filter_lines;
        self.refresh_table_search_rows();
        self.request_redraw();
    }

    /// 按表格查找的命中建立当前工作表的行过滤：保留表头行、有命中的行与尚未搜索到的行；
    /// 其余行隐藏。没有开启「只显示匹配的行」或查询为空时恢复显示全部行。
    pub(crate) fn refresh_table_search_rows(&mut self) {
        let Some(index) = self.editor.active else {
            return;
        };
        let doc_id = self.editor.documents[index].id;
        let active = self.bars.find.open
            && self.bars.find.filter_lines
            && !self.bars.search.query.is_empty()
            && self.table_find_subject()
            && self.preview.table_search.is_for(doc_id);
        if !active {
            let Some(view) = self.editor.documents[index].table.as_deref_mut() else {
                return;
            };
            let changed = view.search_rows.is_some();
            if changed {
                self.preview.tables.text = None;
                self.preview.tables.card_text = None;
                // 恢复显示全部行：选中的单元格保持在筛选排序后的同一行。
                let base = (
                    view.sheet_base_row(view.selection.0.0),
                    view.sheet_base_row(view.selection.1.0),
                );
                view.search_rows = None;
                let limit = view
                    .table()
                    .and_then(|table| table.sheets.get(view.sheet))
                    .map(|sheet| view.base_row_count(sheet))
                    .unwrap_or(0)
                    .saturating_sub(1);
                view.selection.0.0 = base.0.min(limit);
                view.selection.1.0 = base.1.min(limit);
            }
            self.preview.table_search.rows_stamp = None;
            if changed {
                self.request_redraw();
            }
            return;
        }
        let stamp = {
            let Some(view) = self.editor.documents[index].table.as_deref() else {
                return;
            };
            let search = &self.preview.table_search;
            (
                doc_id,
                view.sheet,
                view.generation,
                search.version,
                search.matches.len(),
                search.resume,
            )
        };
        if self.preview.table_search.rows_stamp == Some(stamp) {
            return;
        }
        let computed = {
            let Some(view) = self.editor.documents[index].table.as_deref() else {
                return;
            };
            let Some(table) = view.table() else {
                return;
            };
            let Some(sheet) = table.sheets.get(view.sheet) else {
                return;
            };
            let base_len = view.base_row_count(sheet);
            let search = &self.preview.table_search;
            let scanned = search.scanned_rows(view.sheet, base_len);
            let matched = search.matches_for(view.sheet);
            let mut rows = Vec::with_capacity(base_len);
            let mut at = 0usize;
            for base in 0..base_len {
                let mut is_match = false;
                while at < matched.len() && matched[at].1 == base {
                    is_match = true;
                    at += 1;
                }
                if base == 0 || is_match || base >= scanned {
                    rows.push(base);
                }
            }
            (rows.len() != base_len).then_some(rows)
        };
        let Some(view) = self.editor.documents[index].table.as_deref_mut() else {
            return;
        };
        let changed = view.search_rows != computed;
        if changed {
            self.preview.tables.text = None;
            self.preview.tables.card_text = None;
            // 保留选中的单元格：先按旧映射换算成筛选排序后的行号，再换回新映射的显示行。
            let base = (
                view.sheet_base_row(view.selection.0.0),
                view.sheet_base_row(view.selection.1.0),
            );
            let cols = view.selection;
            view.search_rows = computed;
            let limit = view
                .table()
                .and_then(|table| table.sheets.get(view.sheet))
                .map(|sheet| view.display_row_count(sheet))
                .unwrap_or(0)
                .saturating_sub(1);
            view.selection = (
                (view.final_display_row(base.0).min(limit), cols.0.1),
                (view.final_display_row(base.1).min(limit), cols.1.1),
            );
        } else {
            view.search_rows = computed;
        }
        self.preview.table_search.rows_stamp = Some(stamp);
        if changed {
            self.request_redraw();
        }
    }

    /// 每帧绘制之前推进表格查找，并执行扫描期间等待的跳转。
    pub(crate) fn advance_table_search(&mut self) {
        // 文本查找中的等待跳转属于之前的文档，换到表格后丢弃。
        self.bars.find.pending_jump = None;
        // 查找条在表格上默认开启「只显示匹配的行」：换到另一个表格文档时重新打开。
        let active_doc = self.editor.active().map(|doc| doc.id);
        if self.bars.find.open
            && active_doc.is_some()
            && self.preview.table_search.filtered_doc != active_doc
        {
            self.preview.table_search.filtered_doc = active_doc;
            if !self.bars.find.filter_lines {
                self.bars.find.filter_lines = true;
                self.request_redraw();
            }
        }
        // 表格只读：从文本标签切换过来时收起替换行。
        if self.bars.find.replace_open {
            self.bars.find.replace_open = false;
            if self.focus == crate::app::Focus::Replace {
                self.set_focus(crate::app::Focus::Search);
            }
            self.relayout();
        }
        let doc_changed = self.preview.table_search.key.as_ref().map(|k| k.doc) != active_doc;
        self.update_table_search(winc_editor::SEARCH_SLICE);
        self.refresh_table_search_rows();
        if let Some(index) = self.preview.table_search.resolve_pending() {
            self.reveal_table_match(index);
            self.refresh_table_search_rows();
            self.request_redraw();
            return;
        }
        // 查找条开着切到刚加载好的表格标签时，自动跳到第一处命中；同表筛选/排序时不强行跳走。
        if doc_changed
            && !self.bars.search.query.is_empty()
            && !self.preview.table_search.has_pending()
            && self.preview.table_search.current_index().is_none()
        {
            if !self.preview.table_search.matches().is_empty() {
                self.reveal_table_match(0);
                self.refresh_table_search_rows();
                self.request_redraw();
            } else if !self.preview.table_search.is_complete() {
                self.preview.table_search.set_pending((0, 0, 0), false);
            }
        }
    }

    /// 选中第 `index` 处命中所在的单元格，滚动到完整可见；命中在别的页签里时先切换过去。
    fn reveal_table_match(&mut self, index: usize) {
        let Some(&(sheet, base_row, column)) = self.preview.table_search.matches().get(index)
        else {
            return;
        };
        self.preview.table_search.current = Some(index);
        let current_sheet = self
            .editor
            .active()
            .and_then(|doc| doc.table.as_deref())
            .map(|view| view.sheet);
        let switched = current_sheet != Some(sheet);
        if switched {
            let Some(view) = self
                .editor
                .active_mut()
                .and_then(|doc| doc.table.as_deref_mut())
            else {
                return;
            };
            view.sheet = sheet;
            view.scroll = (0.0, 0.0);
            view.selection = ((0, 0), (0, 0));
            view.card_scroll = 0.0;
            view.card_closed = false;
            view.bar_revealed = false;
            view.rebuild_visible_rows_for_sheet();
            self.preview.table_layout.filter_popover = None;
            self.refresh_table_search_rows();
        }
        let Some(view) = self.editor.active().and_then(|doc| doc.table.as_deref()) else {
            return;
        };
        let display_row = view.final_display_row(base_row);
        let cell = (display_row, column);
        if !switched {
            self.set_table_selection(cell, cell, true);
            self.clear_table_match_of_bar(cell);
            return;
        }
        // 换页后的最大滚动距离要等下一次绘制才知道：按行高、表体高度与冻结的首行直接求纵向位置，
        // 横向回到最左。
        let Some((table, _)) = self.active_sheet() else {
            return;
        };
        let count = view.display_row_count(&table.sheets[sheet]);
        let layout = &self.preview.table_layout;
        let (row_h, body_h, frozen) = (
            f64::from(layout.row_h),
            f64::from(layout.body.h),
            layout.frozen,
        );
        let max = (count as f64 * row_h - body_h).max(0.0);
        let y = if row_h <= 0.0 || (frozen && display_row == 0) {
            0.0
        } else {
            let (top, span) = match frozen {
                true => ((display_row - 1) as f64 * row_h, body_h - row_h),
                false => (display_row as f64 * row_h, body_h),
            };
            let bottom = top + row_h;
            if bottom > span {
                (bottom - span).min(top).max(0.0)
            } else {
                0.0
            }
        }
        .clamp(0.0, max);
        self.set_table_selection(cell, cell, false);
        if let Some(view) = self
            .editor
            .active_mut()
            .and_then(|doc| doc.table.as_deref_mut())
        {
            view.scroll = (0.0, y);
        }
        self.request_redraw();
    }

    /// 命中的格被右上角的查找条遮住时，把表格再往下滚一点，让整格露出来。
    fn clear_table_match_of_bar(&mut self, (row, column): (usize, usize)) {
        let bar = self.layout.search;
        let layout = &self.preview.table_layout;
        if bar.h <= 0.0 || layout.row_h <= 0.0 {
            return;
        }
        let (Some(&left), Some(&right)) = (layout.edges.get(column), layout.edges.get(column + 1))
        else {
            return;
        };
        let (Some(view), body) = (
            self.editor.active().and_then(|doc| doc.table.as_deref()),
            layout.body,
        ) else {
            return;
        };
        let y = if layout.frozen && row == 0 {
            body.y
        } else {
            body.y + (row as f64 * f64::from(layout.row_h) - view.scroll.1) as f32
        };
        let cell = Rect::new(body.x + left - view.scroll.0, y, right - left, layout.row_h);
        if cell.right() <= bar.x || cell.y >= bar.bottom() || cell.bottom() <= bar.y {
            return;
        }
        // 减小 `scroll.1` 让命中格往下移出右上角查找条的遮挡范围。
        let push = (bar.bottom() - cell.y).max(0.0);
        if let Some(view) = self
            .editor
            .active_mut()
            .and_then(|doc| doc.table.as_deref_mut())
        {
            view.scroll.1 = (view.scroll.1 - f64::from(push)).max(0.0);
        }
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests;
