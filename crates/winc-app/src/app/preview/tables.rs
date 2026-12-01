//! 表格预览：xlsx 工作簿和切换到预览的 csv、tsv 在后台线程读成表格，读好后显示。
//!
//! 与图片相同，只读当前标签；不在屏幕上的标签释放读好的表格（见 `release_hidden_pictures`）。
//! 过滤（各列与全局的搜索、勾选的值）同样在后台算出显示的行，见 [`FilterJobs`]。

mod split;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc;

use cpui_render::Rect;
use winc_editor::{DocumentId, FilterConditions, SheetFilter};
use winc_preview::table::{self, Area, Table};
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

use crate::app::{App, Drag, Focus, UserEvent};
use crate::field::TextField;
use crate::layout::{hscrollbar_thumb, scroll_for_thumb, scrollbar_thumb};

/// 后台读好的表格：文档、读取依据的文档版本号、读取结果。
type Done = (DocumentId, u64, Result<Table, String>);

/// 表格的后台任务状态。
pub(crate) struct TableJobs {
    sender: mpsc::Sender<Done>,
    receiver: mpsc::Receiver<Done>,
    /// 已提交后台、尚未返回的任务，键为（文档，文档版本号）。
    pending: HashSet<(DocumentId, u64)>,
}

impl Default for TableJobs {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            pending: HashSet::new(),
        }
    }
}

/// 后台算好的一列的唯一值：（值，是否因数量截断）。
type Values = (Vec<String>, bool);

/// 表格过滤的后台任务状态：显示行按文档排队的最新条件，一列的唯一值按（文档，工作表，列）。
///
/// 打字快过计算时，返回的结果按提交时的条件核对，对不上的丢弃，界面再按最新的条件提交
/// （同表格的读取，见 [`App::advance_tables`]）。
pub(crate) struct FilterJobs {
    rows_sender: mpsc::Sender<(DocumentId, FilterConditions, Option<Vec<usize>>)>,
    rows_receiver: mpsc::Receiver<(DocumentId, FilterConditions, Option<Vec<usize>>)>,
    values_sender: mpsc::Sender<(DocumentId, usize, usize, Values)>,
    values_receiver: mpsc::Receiver<(DocumentId, usize, usize, Values)>,
    /// 已提交、尚未返回的显示行计算，键为文档，值为提交时的条件；同一文档同时只有最新的一单。
    rows_pending: HashMap<DocumentId, FilterConditions>,
    /// 已提交、尚未返回的唯一值统计，键为（文档，工作表，列）。
    values_pending: HashSet<(DocumentId, usize, usize)>,
}

impl Default for FilterJobs {
    fn default() -> Self {
        let (rows_sender, rows_receiver) = mpsc::channel();
        let (values_sender, values_receiver) = mpsc::channel();
        Self {
            rows_sender,
            rows_receiver,
            values_sender,
            values_receiver,
            rows_pending: HashMap::new(),
            values_pending: HashSet::new(),
        }
    }
}

/// 过滤下拉的值列表最多统计的个数（个）：再多的截断，列表末尾提示。
pub(crate) const VALUES_MAX: usize = 1_000;

impl App {
    /// 当前标签的表格需要读取时，提交后台任务；每次绘制前调用。
    ///
    /// 工作簿按路径读磁盘上的文件；csv、tsv 读文档当前的文字，包含未保存的修改，大文件读磁盘上
    /// 的文件。同一文档同时只读一版：打字快过读取时，上一版回来以后直接读最新的，中间的版本
    /// 跳过。
    pub(crate) fn advance_tables(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(revision) = doc.table_to_load() else {
            return;
        };
        let key = (doc.id, revision);
        if self
            .preview
            .tables
            .pending
            .iter()
            .any(|&(id, _)| id == key.0)
        {
            return;
        }
        let path = doc.path.clone();
        let job: Box<dyn FnOnce() -> Result<Table, String> + Send> = if doc.unsupported.is_some() {
            let Some(path) = path else {
                return;
            };
            Box::new(move || table::load_workbook(&path))
        } else {
            let tabs = doc.highlighter.language().id == "tsv";
            match (doc.text().rope(), path) {
                (Some(rope), _) => {
                    // 文本在后台线程上取出，理由同图片预览。
                    let rope = rope.clone();
                    Box::new(move || {
                        let sheet = table::read_delimited(&rope.to_string(), tabs);
                        Ok(Table {
                            sheets: vec![sheet],
                        })
                    })
                }
                // 大文件的原文不在内存中，从磁盘读取。
                (None, Some(path)) => Box::new(move || table::load_delimited(&path, tabs)),
                (None, None) => return,
            }
        };
        self.preview.tables.pending.insert(key);
        let (sender, proxy) = (self.preview.tables.sender.clone(), self.link.proxy.clone());
        winc_editor::background::spawn(move || {
            let result = job();
            if sender.send((key.0, key.1, result)).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        });
    }

    /// 接收后台读好的表格，放入对应的文档。
    pub(crate) fn poll_tables(&mut self) {
        while let Ok((id, revision, result)) = self.preview.tables.receiver.try_recv() {
            self.preview.tables.pending.remove(&(id, revision));
            let doc = self.editor.documents.iter_mut().find(|d| d.id == id);
            if doc.is_some_and(|d| d.set_table(revision, result)) {
                self.request_redraw();
            }
        }
    }

    /// 当前标签是否显示着读好的表格，且 (`x`, `y`) 在表格上（编辑区，或分栏时的右边）。
    pub(crate) fn table_at(&self, x: f32, y: f32) -> bool {
        let shown = self
            .editor
            .active()
            .and_then(|d| d.table.as_deref())
            .is_some_and(|v| v.table().is_some());
        shown && self.preview.table_layout.area.contains(x, y)
    }

    /// 返回当前标签中表格的滚动位置（逻辑像素），已限制在可滚动的范围内；没有表格时为零。
    pub(crate) fn table_scroll(&self) -> (f32, f64) {
        let (max_x, max_y) = self.preview.table_layout.max_scroll;
        let view = self.editor.active().and_then(|doc| doc.table.as_deref());
        view.map_or((0.0, 0.0), |view| {
            (
                view.scroll.0.clamp(0.0, max_x),
                view.scroll.1.clamp(0.0, max_y),
            )
        })
    }

    /// 拖动表格的滚动条，`horizontal` 表示水平的一条。
    ///
    /// 鼠标位于 (`x`, `y`)，按下处距滑块起点 `grab`（逻辑像素）。
    pub(crate) fn drag_table_scrollbar(&mut self, horizontal: bool, (x, y): (f32, f32), grab: f32) {
        let layout = &self.preview.table_layout;
        let (body, (max_x, max_y)) = (layout.body, layout.max_scroll);
        // 滑块的位置先换算成 0 到 1 的比例，再乘以最大滚动距离。
        let part = if horizontal {
            hscrollbar_thumb(body, 0.0, body.w + max_x)
                .map(|thumb| scroll_for_thumb(body.x, body.w, thumb.w, x, grab, 1.0))
        } else {
            scrollbar_thumb(body, 0.0, body.h + max_y as f32)
                .map(|thumb| scroll_for_thumb(body.y, body.h, thumb.h, y, grab, 1.0))
        };
        let (Some(part), Some(view)) = (part, self.active_table_mut()) else {
            return;
        };
        if horizontal {
            view.scroll.0 = part * max_x;
        } else {
            view.scroll.1 = f64::from(part) * max_y;
        }
        self.request_redraw();
    }

    /// 按滚轮位移滚动当前标签的表格。
    ///
    /// `dx`、`dy` 为滚轮的横向、纵向位移（逻辑像素），(`x`, `y`) 为鼠标位置。在当前格的卡片
    /// 上时滚动卡片中的文字，在打开的过滤下拉上时滚动值列表，在底部的标签栏上时横向滚动标签；
    /// 只取主方向，触控板竖直滑动时不会同时左右移动。
    pub(crate) fn scroll_table(&mut self, dx: f32, dy: f32, (x, y): (f32, f32)) {
        let layout = &self.preview.table_layout;
        let (max_x, max_y) = layout.max_scroll;
        let (in_card, card_max) = (layout.card.contains(x, y), layout.card_max);
        let (in_bar, bar_max) = (layout.bar.contains(x, y), layout.bar_max);
        let (in_list, list_max) = layout
            .popup
            .as_ref()
            .filter(|popup| popup.list.contains(x, y) || popup.panel.contains(x, y))
            .map_or((false, 0.0), |popup| (true, popup.list_max));
        let Some(view) = self.active_table_mut() else {
            return;
        };
        if in_list {
            let popup = self.preview.table_layout.popup.as_mut().expect("刚检查过");
            popup.scroll = (popup.scroll - dy).clamp(0.0, list_max);
        } else if in_bar {
            let along = if dx.abs() > dy.abs() { dx } else { dy };
            view.bar_scroll = (view.bar_scroll - along).clamp(0.0, bar_max);
        } else if in_card {
            view.card_scroll = (view.card_scroll - dy).clamp(0.0, card_max);
        } else if dx.abs() > dy.abs() {
            view.scroll.0 = (view.scroll.0 - dx).clamp(0.0, max_x);
        } else {
            view.scroll.1 = (view.scroll.1 - f64::from(dy)).clamp(0.0, max_y);
        }
        self.request_redraw();
    }

    /// 当前标签的表格（工作簿，或只看预览、分栏时的 csv）。
    fn active_table_mut(&mut self) -> Option<&mut winc_editor::TableView> {
        self.editor.active_mut()?.table.as_deref_mut()
    }

    /// 当前标签读好的表格中显示的那张工作表。
    fn active_sheet(&self) -> Option<(std::sync::Arc<Table>, usize)> {
        let view = self.editor.active()?.table.as_deref()?;
        let table = view.table()?.clone();
        (view.sheet < table.sheets.len()).then_some((table, view.sheet))
    }

    /// 键盘作用于读好的表格（方向键、复制、全选）：焦点在编辑区，且编辑区只显示表格，或分栏时
    /// 最近一次点击在表格上（见 `split.rs`）。
    pub(crate) fn table_focused(&self) -> bool {
        let split_focus = self.preview.table_layout.focused;
        self.focus == Focus::Editor
            && self.editor.active().is_some_and(|d| {
                (!d.shows_text() || split_focus)
                    && d.table.as_deref().is_some_and(|v| v.table().is_some())
            })
    }

    /// 焦点是否在表格自己的输入框里（顶部的全局搜索条或过滤下拉）。
    pub(crate) fn table_field_focused(&self) -> bool {
        matches!(self.focus, Focus::TableSearch | Focus::TableFilter)
    }

    /// 是否正在表格中拖着选单元格。
    pub(crate) fn table_dragging(&self) -> bool {
        self.pointer.drag == Drag::TableCells
    }

    /// 鼠标是否正在拖动（任何目标）：拖动中各控件不画悬停效果。
    pub(crate) fn pointer_dragging(&self) -> bool {
        self.pointer.drag != Drag::None
    }

    /// 处理在表格上的单击，返回是否点中了表格。
    ///
    /// 打开的过滤下拉和全局搜索条先接住点在它们上面的单击，点在别处时关闭下拉；底部的工作表
    /// 标签换工作表；列头的过滤按钮打开下拉，角格的图钉切换冻结首行；单元格、行号、列名选中
    /// 该格、整行、整列，按着 `⇧` 时从原来的起点扩大到该处；按在单元格上可以拖着选。点在
    /// 当前格的卡片上不改选区。
    pub(crate) fn click_table(&mut self, x: f32, y: f32) -> bool {
        if self.preview.table_layout.card.contains(x, y) {
            return true;
        }
        if self.click_table_popup(x, y) || self.click_table_search(x, y) {
            return true;
        }
        if let Some(sheet) = self
            .preview
            .table_layout
            .sheets
            .iter()
            .position(|r| r.contains(x, y))
        {
            let switched = self.active_table_mut().is_some_and(|view| {
                if view.sheet != sheet {
                    view.sheet = sheet;
                    view.scroll = (0.0, 0.0);
                    view.selection = ((0, 0), (0, 0));
                    view.card_scroll = 0.0;
                    true
                } else {
                    false
                }
            });
            if switched {
                self.close_filter_popup();
            }
            // 只露出一部分的标签被点中后完整滚入可见范围。
            let Some(view) = self.active_table_mut() else {
                return false;
            };
            view.bar_revealed = false;
            self.request_redraw();
            return true;
        }
        if let Some(&(column, _)) = self
            .preview
            .table_layout
            .filter_buttons
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
        {
            self.close_filter_popup();
            self.open_filter_popup(column);
            return true;
        }
        if self
            .preview
            .table_layout
            .freeze_button
            .is_some_and(|rect| rect.contains(x, y))
        {
            self.toggle_table_freeze();
            return true;
        }
        // 底部标签栏两端的箭头和下沿的指示条。
        if let Some((left, right)) = self.preview.table_layout.bar_arrows {
            if left.contains(x, y) {
                self.step_table_bar(-1.0);
                return true;
            }
            if right.contains(x, y) {
                self.step_table_bar(1.0);
                return true;
            }
        }
        if let (Some(thumb), true) = (self.preview.table_layout.bar_thumb, self.preview.table_layout.bar_max > 0.0)
            && thumb.contains(x, y)
        {
            self.pointer.drag = Drag::TableBar { grab: x - thumb.x };
            return true;
        }
        let Some(view) = self.editor.active().and_then(|d| d.table.as_deref()) else {
            return false;
        };
        let Some(hit) = self.preview.table_layout.hit(x, y, view.scroll, false) else {
            return false;
        };
        let (rows, columns) = self.preview.table_layout.size;
        let (last_row, last_column) = (rows.saturating_sub(1), columns.saturating_sub(1));
        let extend = self.pointer.modifiers.shift_key();
        // 显示行换算成源行：选中的是源行号，被过滤隐藏的行不在其中。
        let rows = self.table_rows();
        let source = |display: usize| source_row(rows.as_deref(), display);
        let (anchor, head) = match hit {
            TableHit::Cell(row, column) => ((source(row), column), (source(row), column)),
            TableHit::Row(row) => ((source(row), 0), (source(row), last_column)),
            TableHit::Column(column) => ((0, column), (last_row, column)),
            TableHit::Corner => ((0, 0), (last_row, last_column)),
        };
        let start = view.selection.0;
        self.set_table_selection(if extend { start } else { anchor }, head, false);
        if matches!(hit, TableHit::Cell(..)) {
            self.pointer.drag = Drag::TableCells;
        }
        true
    }

    /// 处理点在打开的过滤下拉上的单击；点在别处时关闭下拉并返回 `false`。
    fn click_table_popup(&mut self, x: f32, y: f32) -> bool {
        let Some(popup) = self.preview.table_layout.popup.as_ref() else {
            return false;
        };
        if !popup.panel.contains(x, y) {
            self.close_filter_popup();
            return false;
        }
        if popup.input.contains(x, y) {
            self.focus = Focus::TableFilter;
            self.click_field(x, y);
            self.request_redraw();
            return true;
        }
        if let Some((value, _)) = popup.rows.iter().find(|(_, rect)| rect.contains(x, y)) {
            let value = value.clone();
            self.filter_popup_toggle(&value);
            return true;
        }
        if popup.all.is_some_and(|rect| rect.contains(x, y)) {
            self.filter_popup_toggle_all();
            return true;
        }
        if popup.clear.is_some_and(|rect| rect.contains(x, y)) {
            self.filter_popup_clear();
            return true;
        }
        true
    }

    /// 处理点在全局搜索条上的单击；点在别处时返回 `false`（搜索条保持打开）。
    fn click_table_search(&mut self, x: f32, y: f32) -> bool {
        let Some(bar) = self.preview.table_layout.search_bar.as_ref() else {
            return false;
        };
        if !bar.bar.contains(x, y) {
            return false;
        }
        if bar.close.contains(x, y) {
            self.close_table_search();
            return true;
        }
        self.focus = Focus::TableSearch;
        self.click_field(x, y);
        self.request_redraw();
        true
    }

    /// 拖着选单元格时鼠标移到 (`x`, `y`)：当前格跟到鼠标下的那一格（移出表格时取最近的一格）。
    pub(crate) fn drag_table(&mut self, x: f32, y: f32) {
        let Some(view) = self.editor.active().and_then(|d| d.table.as_deref()) else {
            return;
        };
        let anchor = view.selection.0;
        if let Some(TableHit::Cell(row, column)) =
            self.preview.table_layout.hit(x, y, view.scroll, true)
        {
            // 显示行换算成源行：选中的是源行号。
            let rows = self.table_rows();
            self.set_table_selection(anchor, (source_row(rows.as_deref(), row), column), false);
        }
    }

    /// 把选区设为以 `anchor`、`head` 为对角的区域；`reveal` 时滚动到当前格完整可见。
    ///
    /// 选区是源行号，被过滤隐藏的行不在显示中；只选一格且落在合并区域中时，选中的是区域的
    /// 左上角（卡片显示该格的文字）。
    fn set_table_selection(&mut self, anchor: (usize, usize), head: (usize, usize), reveal: bool) {
        let merged = self
            .active_sheet()
            .and_then(|(table, sheet)| table.sheets[sheet].merge_at(head.0, head.1));
        let (anchor, head) = match merged {
            Some(m) if anchor == head => ((m.top, m.left), (m.top, m.left)),
            _ => (anchor, head),
        };
        let Some(scroll) = self
            .editor
            .active()
            .and_then(|d| d.table.as_deref())
            .map(|v| v.scroll)
        else {
            return;
        };
        let scroll = if reveal {
            // 当前格的滚动按它在显示行中的位置算；被隐藏时取离它最近的。
            let rows = self.table_rows();
            let row = match rows.as_deref() {
                None => head.0,
                Some(rows) => nearest_display(rows, head.0).unwrap_or(0),
            };
            self.preview.table_layout.reveal((row, head.1), scroll)
        } else {
            scroll
        };
        let Some(view) = self.active_table_mut() else {
            return;
        };
        if view.selection.1 != head {
            view.card_scroll = 0.0;
            view.card_closed = false;
        }
        view.selection = (anchor, head);
        view.scroll = scroll;
        self.caret_follow_table(head);
        self.request_redraw();
    }

    /// 处理焦点在表格上时的按键，返回是否处理了：方向键移动当前格（按着 `⇧` 扩大选区，按着
    /// `⌘`（其他平台 `Ctrl`）到表格边缘），Tab、回车向右、向下（按着 `⇧` 向左、向上），翻页键
    /// 按一屏移动，Home、End 到行首、行尾，Esc 只留当前格（只有一格时收起它的卡片）。
    ///
    /// 行按显示的行走：过滤后隐藏的行一步跳过；没有过滤时从合并区域的边上走出去。
    pub(crate) fn table_key(&mut self, key: &Key, cmd: bool) -> bool {
        if !self.table_focused() || (!cmd && self.table_yields_typing(key)) {
            return false;
        }
        // ⌘F 打开顶部的全局搜索条。
        if cmd && matches!(key, Key::Character(text) if text.as_str() == "f") {
            self.open_table_search();
            return true;
        }
        let Some((table, sheet)) = self.active_sheet() else {
            return false;
        };
        let sheet = &table.sheets[sheet];
        let columns = sheet.columns;
        let rows = self.table_rows();
        let count = rows.as_ref().map_or(sheet.row_count(), |r| r.len());
        if count == 0 || columns == 0 {
            return false;
        }
        let Some(view) = self.editor.active().and_then(|d| d.table.as_deref()) else {
            return false;
        };
        let (anchor, head) = view.selection;
        let shift = self.pointer.modifiers.shift_key();
        // 当前格所在的显示行：被过滤隐藏时取离它最近的一行。
        let here = match rows.as_deref() {
            None => head.0,
            Some(rows) => nearest_display(rows, head.0).unwrap_or(0),
        };
        // 从合并区域中移出时从区域的边上走：向右从最右一列的下一列开始，依此类推；过滤后
        // 隐藏的行不在显示中，上下按显示的行逐行走。
        let merge = sheet
            .merge_at(head.0, head.1)
            .unwrap_or(Area::spanning(head, head));
        let page = ((self.preview.table_layout.body.h / self.preview.table_layout.row_h.max(1.0))
            as usize)
            .saturating_sub(1)
            .max(1);
        let up = match rows.as_deref() {
            None => merge.top.saturating_sub(1),
            Some(_) => here.saturating_sub(1),
        };
        let down = match rows.as_deref() {
            None => (merge.bottom + 1).min(sheet.row_count() - 1),
            Some(_) => (here + 1).min(count - 1),
        };
        let next = match key {
            Key::Named(NamedKey::ArrowUp) if cmd => (0, head.1),
            Key::Named(NamedKey::ArrowDown) if cmd => (count - 1, head.1),
            Key::Named(NamedKey::ArrowLeft) if cmd => (here, 0),
            Key::Named(NamedKey::ArrowRight) if cmd => (here, columns - 1),
            Key::Named(NamedKey::ArrowUp) => (up, head.1),
            Key::Named(NamedKey::ArrowDown) => (down, head.1),
            Key::Named(NamedKey::ArrowLeft) => (here, merge.left.saturating_sub(1)),
            Key::Named(NamedKey::ArrowRight) => (here, (merge.right + 1).min(columns - 1)),
            Key::Named(NamedKey::Enter) => {
                if shift {
                    (up, head.1)
                } else {
                    (down, head.1)
                }
            }
            Key::Named(NamedKey::Tab) => {
                if shift {
                    (here, merge.left.saturating_sub(1))
                } else {
                    (here, (merge.right + 1).min(columns - 1))
                }
            }
            Key::Named(NamedKey::PageUp) => (here.saturating_sub(page), head.1),
            Key::Named(NamedKey::PageDown) => ((here + page).min(count - 1), head.1),
            Key::Named(NamedKey::Home) => (here, 0),
            Key::Named(NamedKey::End) => (here, columns - 1),
            // 选了多格时只留当前格；只有一格时收起它的卡片。
            Key::Named(NamedKey::Escape) => {
                if anchor == head {
                    if let Some(view) = self.active_table_mut() {
                        view.card_closed = true;
                    }
                    self.request_redraw();
                } else {
                    self.set_table_selection(head, head, true);
                }
                return true;
            }
            _ => return false,
        };
        // 显示行换算成源行：选中的是源行号。
        let next = (source_row(rows.as_deref(), next.0), next.1);
        let extends = shift && !matches!(key, Key::Named(NamedKey::Tab | NamedKey::Enter));
        self.set_table_selection(if extends { anchor } else { next }, next, true);
        true
    }

    /// 选中整张表。
    pub(crate) fn table_select_all(&mut self) {
        let (rows, columns) = self
            .active_sheet()
            .map(|(table, sheet)| (table.sheets[sheet].row_count(), table.sheets[sheet].columns))
            .unwrap_or_default();
        if rows > 0 && columns > 0 {
            self.set_table_selection((0, 0), (rows - 1, columns - 1), false);
        }
    }

    /// 复制选中的单元格：一格时是它的文字，多格时一行一行、格与格之间用制表符分开（粘贴到
    /// 表格软件中仍是这些格）。过滤后只复制显示出来的行，隐藏的行不复制。
    pub(crate) fn copy_table(&mut self) {
        let Some((table, sheet)) = self.active_sheet() else {
            return;
        };
        let Some(view) = self.editor.active().and_then(|d| d.table.as_deref()) else {
            return;
        };
        let sheet = &table.sheets[sheet];
        if sheet.row_count() == 0 || sheet.columns == 0 {
            return;
        }
        let rows = self.table_rows();
        let area = sheet.cover_merges(Area::spanning(view.selection.0, view.selection.1));
        let text = match rows.as_deref() {
            Some(rows) => sheet.copy_text_if(area, &|row| rows.binary_search(&row).is_ok()),
            None => sheet.copy_text(area),
        };
        self.set_clipboard(text, false);
        self.flash(winc_i18n::t!("editor-selection-copied"));
    }
}

/// 显示行换算源行：`rows` 为 `None`（没有过滤）时一一对应。
pub(crate) fn source_row(rows: Option<&Vec<usize>>, display: usize) -> usize {
    rows.and_then(|r| r.get(display).copied()).unwrap_or(display)
}

/// 源行换算离它最近的显示行的下标：它自己显示时是它的下标；隐藏时取它后面最近的一个，
/// 后面没有时取前面最近的一个。
fn nearest_display(rows: &[usize], source: usize) -> Option<usize> {
    let at = rows.partition_point(|&row| row < source);
    let display = if at < rows.len() { at } else { at.checked_sub(1)? };
    Some(display)
}

/// 选中的行区域换算成显示行的范围（两端都换成范围内可见的行）；整个区域都隐藏时为 `None`。
pub(crate) fn display_range(rows: Option<&Vec<usize>>, area: &Area) -> Option<(usize, usize)> {
    match rows {
        None => Some((area.top, area.bottom)),
        Some(rows) => {
            let first = rows.partition_point(|&row| row < area.top);
            let last = rows.partition_point(|&row| row <= area.bottom);
            (first < last).then(|| (first, last - 1))
        }
    }
}

impl App {
    /// 当前标签显示的工作表的显示行映射；没有过滤时为 `None`。
    fn table_rows(&self) -> Option<Arc<Vec<usize>>> {
        let view = self.editor.active()?.table.as_deref()?;
        view.filter(view.sheet)?.rows.clone()
    }

    /// 推进当前标签表格的过滤：条件变化后提交后台计算显示的行，没有条件时立即恢复全部行。
    ///
    /// 同一文档同时只算最新的一单：结果回来前条件又变了时，旧结果按条件核对不上丢弃，界面
    /// 再按最新的条件提交。
    pub(crate) fn advance_filters(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(view) = doc.table.as_deref() else {
            return;
        };
        let Some(table) = view.table() else {
            return;
        };
        let sheet_index = view.sheet;
        if table.sheets.get(sheet_index).is_none() {
            return;
        }
        let Some(filter) = view.filters.get(&sheet_index) else {
            return;
        };
        if !filter.stale() {
            return;
        }
        let request = filter.conditions();
        if !filter.active() {
            self.preview.filters.rows_pending.remove(&doc.id);
            self.set_sheet_filter(sheet_index, |filter| {
                *filter = SheetFilter::default();
            });
            return;
        }
        if self.preview.filters.rows_pending.get(&doc.id) == Some(&request) {
            return;
        }
        self.preview
            .filters
            .rows_pending
            .insert(doc.id, request.clone());
        let (id, table) = (doc.id, Arc::clone(table));
        let (sender, proxy) = (self.preview.filters.rows_sender.clone(), self.link.proxy.clone());
        winc_editor::background::spawn(move || {
            let sheet = &table.sheets[sheet_index];
            let rows = sheet.filtered(&request.1, &request.2, &request.0);
            if sender.send((id, request, Some(rows))).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        });
    }

    /// 接收后台算好的显示行，按提交时的条件核对后交给文档。
    pub(crate) fn poll_filters(&mut self) {
        while let Ok((id, request, rows)) = self.preview.filters.rows_receiver.try_recv() {
            if self.preview.filters.rows_pending.get(&id) != Some(&request) {
                continue;
            }
            self.preview.filters.rows_pending.remove(&id);
            let Some(doc) = self.editor.documents.iter_mut().find(|d| d.id == id) else {
                continue;
            };
            let Some(view) = doc.table.as_deref_mut() else {
                continue;
            };
            let Some(filter) = view.filters.get_mut(&view.sheet) else {
                continue;
            };
            if !filter.active() || filter.conditions() != request {
                continue;
            }
            filter.applied = Some(request);
            filter.rows = rows.map(Arc::new);
            self.request_redraw();
        }
    }

    /// 推进打开的过滤下拉：列的唯一值还没统计好时提交后台统计，按其他列过滤后的行算。
    pub(crate) fn advance_filter_values(&mut self) {
        let Some(popup) = self.preview.table_layout.popup.as_ref() else {
            return;
        };
        if popup.values.is_some() {
            return;
        }
        let (id, sheet_index, column) = popup.at;
        let key = (id, sheet_index, column);
        if self.preview.filters.values_pending.contains(&key) {
            return;
        }
        let Some(doc) = self.editor.active().filter(|doc| doc.id == id) else {
            return;
        };
        let Some(view) = doc.table.as_deref() else {
            return;
        };
        let Some(table) = view.table() else {
            return;
        };
        // 其他列的条件先算出可见的行，值列表只列这些行中出现过的值。
        let mut others = view.filters.get(&sheet_index).cloned().unwrap_or_default();
        others.columns.remove(&column);
        others.values.remove(&column);
        let (table, others) = (Arc::clone(table), (others.global, others.columns, others.values));
        self.preview.filters.values_pending.insert(key);
        let (sender, proxy) =
            (self.preview.filters.values_sender.clone(), self.link.proxy.clone());
        winc_editor::background::spawn(move || {
            let sheet = &table.sheets[sheet_index];
            let active = !others.0.is_empty()
                || others.1.values().any(|query| !query.is_empty())
                || !others.2.is_empty();
            let rows = active.then(|| sheet.filtered(&others.1, &others.2, &others.0));
            let (values, capped) = sheet.unique_values(column, rows.as_deref(), VALUES_MAX);
            if sender.send((id, sheet_index, column, (values, capped))).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        });
    }

    /// 接收后台统计好的列唯一值，交给还开着的下拉。
    pub(crate) fn poll_filter_values(&mut self) {
        while let Ok((id, sheet, column, values)) = self.preview.filters.values_receiver.try_recv()
        {
            if !self.preview.filters.values_pending.remove(&(id, sheet, column)) {
                continue;
            }
            let Some(popup) = self.preview.table_layout.popup.as_mut() else {
                continue;
            };
            if popup.at != (id, sheet, column) {
                continue;
            }
            popup.values = Some(Arc::new(values));
            popup.narrow();
        }
    }

    /// 修改当前标签显示的工作表的过滤条件；`edit` 拿到的是这一张工作表的条件。
    fn set_sheet_filter(&mut self, sheet: usize, edit: impl FnOnce(&mut SheetFilter)) {
        let Some(view) = self.active_table_mut() else {
            return;
        };
        edit(view.filters.entry(sheet).or_default());
        self.request_redraw();
    }

    /// 打开第 `column` 列的过滤下拉：输入框沿用该列已有的查询文字，值列表提交后台统计。
    pub(crate) fn open_filter_popup(&mut self, column: usize) {
        let Some((table, sheet)) = self.active_sheet() else {
            return;
        };
        if table.sheets.get(sheet).is_none_or(|s| column >= s.columns) {
            return;
        }
        let Some(doc) = self.editor.active() else {
            return;
        };
        let id = doc.id;
        let text = self
            .editor
            .active()
            .and_then(|d| d.table.as_deref())
            .and_then(|v| v.filters.get(&sheet))
            .and_then(|f| f.columns.get(&column))
            .cloned()
            .unwrap_or_default();
        let mut field = TextField::default();
        field.insert(&text);
        let popup = FilterPopup {
            at: (id, sheet, column),
            field,
            values: None,
            shown: Vec::new(),
            scroll: 0.0,
            list_max: 0.0,
            panel: Rect::default(),
            input: Rect::default(),
            list: Rect::default(),
            clear: None,
            all: None,
            rows: Vec::new(),
        };
        self.preview.table_layout.popup = Some(popup);
        self.focus = Focus::TableFilter;
        self.preview.table_layout.focused = true;
        self.request_redraw();
    }

    /// 关闭打开的过滤下拉；键盘焦点交回表格。
    pub(crate) fn close_filter_popup(&mut self) {
        if self.preview.table_layout.popup.take().is_some() {
            if self.focus == Focus::TableFilter {
                self.focus = Focus::Editor;
            }
            self.request_redraw();
        }
    }

    /// 过滤下拉的输入框中的文字变化后：按它更新该列的查询文字，收窄值列表。
    pub(crate) fn filter_popup_query_changed(&mut self) {
        let Some(popup) = self.preview.table_layout.popup.as_mut() else {
            return;
        };
        let (_, sheet, column) = popup.at;
        let query = popup.field.text().to_owned();
        popup.narrow();
        self.set_sheet_filter(sheet, |filter| {
            if query.is_empty() {
                filter.columns.remove(&column);
            } else {
                filter.columns.insert(column, query.clone());
            }
        });
    }

    /// 勾选或取消勾选值列表中的 `value`：更新该列勾选的值集合。
    pub(crate) fn filter_popup_toggle(&mut self, value: &str) {
        let Some(popup) = self.preview.table_layout.popup.as_ref() else {
            return;
        };
        let (_, sheet, column) = popup.at;
        let Some(values) = popup.values.as_ref() else {
            return;
        };
        let (values, value) = (Arc::clone(values), value.to_owned());
        let selected = self
            .editor
            .active()
            .and_then(|d| d.table.as_deref())
            .and_then(|v| v.filters.get(&sheet))
            .and_then(|f| f.values.get(&column))
            .cloned();
        let mut kept = selected.unwrap_or_else(|| (values.0.iter()).cloned().collect());
        if !kept.remove(value.as_str()) {
            kept.insert(value);
        }
        let all = values.0.len();
        self.set_sheet_filter(sheet, |filter| {
            // 与全部的值等价时条件没有意义，去掉；空集表示全部隐藏。
            if kept.len() == all {
                filter.values.remove(&column);
            } else {
                filter.values.insert(column, kept);
            }
        });
    }

    /// 勾选或取消勾选值列表中显示的全部值。
    pub(crate) fn filter_popup_toggle_all(&mut self) {
        let Some(popup) = self.preview.table_layout.popup.as_ref() else {
            return;
        };
        let (_, sheet, column) = popup.at;
        let Some(values) = popup.values.as_ref() else {
            return;
        };
        let (values, shown) = (Arc::clone(values), popup.shown.clone());
        let selected = self
            .editor
            .active()
            .and_then(|d| d.table.as_deref())
            .and_then(|v| v.filters.get(&sheet))
            .and_then(|f| f.values.get(&column))
            .cloned();
        let kept_now = selected.unwrap_or_else(|| (values.0.iter()).cloned().collect());
        let all_shown_kept = shown.iter().all(|value| kept_now.contains(value));
        let mut kept = kept_now;
        if all_shown_kept {
            for value in &shown {
                kept.remove(value);
            }
        } else {
            for value in &shown {
                kept.insert(value.clone());
            }
        }
        let all = values.0.len();
        self.set_sheet_filter(sheet, |filter| {
            // 与全部的值等价时条件没有意义，去掉；空集表示全部隐藏。
            if kept.len() == all {
                filter.values.remove(&column);
            } else {
                filter.values.insert(column, kept);
            }
        });
    }

    /// 清除第 `column` 列的全部过滤条件。
    pub(crate) fn filter_popup_clear(&mut self) {
        let Some(popup) = self.preview.table_layout.popup.as_ref() else {
            return;
        };
        let (_, sheet, column) = popup.at;
        self.set_sheet_filter(sheet, |filter| {
            filter.columns.remove(&column);
            filter.values.remove(&column);
        });
    }

    /// 打开表格上方的全局搜索条；再按 `⌘F` 或点击输入框回到它。
    pub(crate) fn open_table_search(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let at = (doc.id, doc.table.as_deref().map_or(0, |view| view.sheet));
        let search = self.preview.table_layout.search_bar.get_or_insert_with(|| {
            SearchBar {
                at,
                field: TextField::default(),
                bar: Rect::default(),
                input: Rect::default(),
                close: Rect::default(),
                matches: (0, 0),
            }
        });
        search.at = at;
        self.focus = Focus::TableSearch;
        self.preview.table_layout.focused = true;
        self.request_redraw();
    }

    /// 关闭全局搜索条并清掉全局的查询文字。
    pub(crate) fn close_table_search(&mut self) {
        if self.preview.table_layout.search_bar.take().is_none() {
            return;
        }
        if self.focus == Focus::TableSearch {
            self.focus = Focus::Editor;
        }
        let Some(view) = self.active_table_mut() else {
            return;
        };
        view.filters.entry(view.sheet).or_default().global.clear();
        self.request_redraw();
    }

    /// 全局搜索条中的文字变化后：更新全局的查询文字。
    pub(crate) fn table_search_changed(&mut self) {
        let Some(bar) = self.preview.table_layout.search_bar.as_ref() else {
            return;
        };
        let query = bar.field.text().to_owned();
        let Some(view) = self.active_table_mut() else {
            return;
        };
        view.filters.entry(view.sheet).or_default().global = query;
        self.request_redraw();
    }

    /// 切换是否冻结第一个可见的行。
    pub(crate) fn toggle_table_freeze(&mut self) {
        let max = self.preview.table_layout.max_scroll.1;
        let Some(view) = self.active_table_mut() else {
            return;
        };
        view.frozen = !view.frozen;
        view.scroll.1 = view.scroll.1.clamp(0.0, max);
        self.request_redraw();
    }

    /// 点击标签栏一端的箭头后按方向滚动：一次滚过一个标签位（约五分之一栏宽）。
    pub(crate) fn step_table_bar(&mut self, direction: f32) {
        let (bar, max) = {
            let layout = &self.preview.table_layout;
            (layout.bar, layout.bar_max)
        };
        let Some(view) = self.active_table_mut() else {
            return;
        };
        let step = (bar.w / 5.0).max(60.0);
        view.bar_scroll = (view.bar_scroll + direction * step).clamp(0.0, max);
        self.request_redraw();
    }

    /// 拖动标签栏的滚动指示条：滑块跟到鼠标下（按下的位置不再移动）。
    pub(crate) fn drag_table_bar(&mut self, x: f32, grab: f32) {
        let layout = &self.preview.table_layout;
        let (Some(thumb), max) = (layout.bar_thumb, layout.bar_max) else {
            return;
        };
        if max <= 0.0 || thumb.w <= 0.0 {
            return;
        }
        let track = (layout.bar.w - 8.0 - thumb.w).max(1.0);
        let part = ((x - grab - layout.bar.x - 4.0) / track).clamp(0.0, 1.0);
        let Some(view) = self.active_table_mut() else {
            return;
        };
        view.bar_scroll = part * max;
        self.request_redraw();
    }

    /// 处理表格的过滤下拉和全局搜索条中的按键：`↩` 关闭下拉（搜索条保持打开），`Esc` 先
    /// 清空文字、空了再关闭，其余交给输入框。
    pub(in crate::app) fn on_key_table_field(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        match &event.logical_key {
            Key::Named(NamedKey::Enter) if self.focus == Focus::TableFilter => {
                self.close_filter_popup();
            }
            Key::Named(NamedKey::Escape) => {
                let empty = self
                    .focused_field()
                    .is_none_or(|field| field.text().is_empty());
                let close = |app: &mut Self| match app.focus {
                    Focus::TableFilter => app.close_filter_popup(),
                    Focus::TableSearch => app.close_table_search(),
                    _ => {}
                };
                if empty {
                    close(self);
                } else {
                    self.edit_field(|field| {
                        field.set_text("");
                        true
                    });
                }
            }
            _ if cmd && base == "v" => self.paste(),
            _ => self.on_key_field(event, base, cmd),
        }
    }
}

/// 绘制表格时留给输入处理的几何。
///
/// 每帧由 [`draw`] 写入，鼠标和键盘处理按它判断点在哪一格、滚动到哪里。
#[derive(Debug, Default)]
pub(crate) struct TableLayout {
    /// 底部各张工作表标签的可见部分，按工作表的顺序；不可见的为空矩形。
    pub(crate) sheets: Vec<Rect>,
    /// 底部标签栏中排列标签的区域；没有标签栏时为空矩形。
    pub(crate) bar: Rect,
    /// 标签栏的最大滚动距离（逻辑像素）。
    pub(crate) bar_max: f32,
    /// 横向、纵向的最大滚动距离（逻辑像素）。
    pub(crate) max_scroll: (f32, f64),
    /// 表格所在的区域：编辑区，或分栏时的右边。
    pub(crate) area: Rect,
    /// 当前格的卡片；没有显示时宽高为 0。
    pub(crate) card: Rect,
    /// 当前格卡片的最大滚动距离（逻辑像素）。
    pub(crate) card_max: f32,
    /// 单元格所在的区域（不含列名一行和行号一列）。
    pub(crate) body: Rect,
    /// 列名一行。
    pub(crate) header: Rect,
    /// 行号一列。
    pub(crate) numbers: Rect,
    /// 行高（逻辑像素）。
    pub(crate) row_h: f32,
    /// 各列左边在表格内容中的横坐标，最后多一项是最右边：第 `i` 列占 `edges[i]..edges[i + 1]`。
    pub(crate) edges: Vec<f32>,
    /// 绘制时的行数、列数。
    pub(crate) size: (usize, usize),
    /// 列宽缓存：（文档，表格的 `Arc` 指针地址，工作表序号）以及各列的宽度。
    pub(crate) widths: Option<((DocumentId, usize, usize), Vec<f32>)>,
    /// 卡片文字的换行结果缓存：[`CardKey`] 以及换好的各行。
    pub(crate) card_lines: Option<(CardKey, Vec<String>)>,
    /// 分栏时键盘是否作用于表格：点击表格后为真，点击其他位置或输入文字时为假。
    pub(crate) focused: bool,
    /// 上次与左侧文字同步时的状态，见 [`split::Synced`]；变化时才再同步。
    pub(crate) synced: Option<split::Synced>,
    /// 画出的工作表是否冻结了第一个可见的行。
    pub(crate) frozen: bool,
    /// 各列的过滤按钮：（列号，按钮矩形），只含有画出来的列。
    pub(crate) filter_buttons: Vec<(usize, Rect)>,
    /// 角格中冻结首行的按钮；没有单元格时为 `None`。
    pub(crate) freeze_button: Option<Rect>,
    /// 打开的列过滤下拉；关闭时为 `None`。
    pub(crate) popup: Option<FilterPopup>,
    /// 顶部的全局搜索条；关闭时为 `None`。
    pub(crate) search_bar: Option<SearchBar>,
    /// 底部标签栏两端的滚动箭头（左、右）；标签放得下时为 `None`。
    pub(crate) bar_arrows: Option<(Rect, Rect)>,
    /// 底部标签栏的滚动指示条；没有滚动余量时为 `None`。
    pub(crate) bar_thumb: Option<Rect>,
}

/// 打开的列过滤下拉：按文字与勾选的值过滤一列。
#[derive(Debug)]
pub(crate) struct FilterPopup {
    /// 打开时的（文档，工作表，列）：切换标签后不再显示，点在面板外时关闭。
    pub(crate) at: (DocumentId, usize, usize),
    /// 按文字过滤该列的输入框。
    pub(crate) field: TextField,
    /// 该列的唯一值（字典序，至多 [`VALUES_MAX`] 个），后台统计好之前为 `None`。
    pub(crate) values: Option<Arc<(Vec<String>, bool)>>,
    /// 按输入框中的文字收窄后、显示在列表里的值。
    pub(crate) shown: Vec<String>,
    /// 值列表的滚动位置（逻辑像素）。
    pub(crate) scroll: f32,
    /// 值列表的最大滚动距离（逻辑像素），绘制时写入。
    pub(crate) list_max: f32,
    /// 面板和其中输入框、值列表的矩形，绘制时写入。
    pub(crate) panel: Rect,
    pub(crate) input: Rect,
    pub(crate) list: Rect,
    /// 「清除筛选」的矩形；该列没有条件时为 `None`。
    pub(crate) clear: Option<Rect>,
    /// 「全选」一行的矩形；还没有值时为 `None`。
    pub(crate) all: Option<Rect>,
    /// 各值一行的（值，矩形），绘制时写入。
    pub(crate) rows: Vec<(String, Rect)>,
}

impl FilterPopup {
    /// 按输入框中的文字收窄显示的值。
    pub(crate) fn narrow(&mut self) {
        let query = self.field.text().to_lowercase();
        self.shown = match &self.values {
            None => Vec::new(),
            Some(values) => (values.0.iter())
                .filter(|value| query.is_empty() || value.to_lowercase().contains(&query))
                .cloned()
                .collect(),
        };
        self.scroll = 0.0;
    }
}

/// 顶部的全局搜索条：任一单元格包含查询文字的行显示。
#[derive(Debug)]
pub(crate) struct SearchBar {
    /// 打开时的（文档，工作表）：切换标签后不再显示。
    pub(crate) at: (DocumentId, usize),
    /// 查询文字的输入框。
    pub(crate) field: TextField,
    /// 整条和其中关闭按钮的矩形，绘制时写入。
    pub(crate) bar: Rect,
    pub(crate) input: Rect,
    pub(crate) close: Rect,
    /// 显示的行数和全部的行数，绘制时写入。
    pub(crate) matches: (usize, usize),
}

/// 表格上一点对应的位置，见 [`TableLayout::hit`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableHit {
    /// 单元格（行号，列号）。
    Cell(usize, usize),
    /// 行号一列中的一行。
    Row(usize),
    /// 列名一行中的一列。
    Column(usize),
    /// 左上角：选中整张表。
    Corner,
}

/// 卡片换行结果的缓存键：文档、表格的 `Arc` 指针地址、工作表序号、单元格（行，列）、
/// 文字宽度和字号（`f32` 的位）。
pub(crate) type CardKey = (DocumentId, usize, usize, (usize, usize), u32, u32);

impl TableLayout {
    /// 返回窗口坐标 (`x`, `y`)（逻辑像素）处的单元格、行号或列名。
    ///
    /// `scroll` 是表格的滚动位置（逻辑像素）；点不在表格上时返回 `None`，`clamp` 时表格之外的
    /// 点算作最近的一格（拖选时鼠标移出表格）。
    pub(crate) fn hit(&self, x: f32, y: f32, scroll: (f32, f64), clamp: bool) -> Option<TableHit> {
        let (rows, columns) = self.size;
        if rows == 0 || columns == 0 || self.row_h <= 0.0 {
            return None;
        }
        let in_header = self.header.contains(x, y);
        let in_numbers = self.numbers.contains(x, y);
        let corner = Rect::new(self.numbers.x, self.header.y, self.numbers.w, self.header.h);
        if !clamp && corner.contains(x, y) {
            return Some(TableHit::Corner);
        }
        if !clamp && !in_header && !in_numbers && !self.body.contains(x, y) {
            return None;
        }
        let cx = (x - self.body.x + scroll.0).max(0.0);
        let column = self
            .edges
            .partition_point(|&edge| edge <= cx)
            .saturating_sub(1)
            .min(columns - 1);
        // 冻结首行时第一行钉在表体的顶上：点在钉住的一行上是第 0 行，其余行从它下面起算。
        let down = if self.frozen && f64::from(y - self.body.y) < f64::from(self.row_h) {
            0.0
        } else {
            f64::from(y - self.body.y) + scroll.1
        };
        let row = ((down / f64::from(self.row_h)).max(0.0) as usize).min(rows - 1);
        Some(match () {
            () if clamp => TableHit::Cell(row, column),
            () if in_header => TableHit::Column(column),
            () if in_numbers => TableHit::Row(row),
            () => TableHit::Cell(row, column),
        })
    }

    /// 让第 `row` 行第 `column` 列完整显示时的滚动位置（从 `scroll` 出发，移动得最少）。
    ///
    /// `row` 是显示行；冻结首行时第 0 行钉在顶上不用滚，其余行的滚动范围从钉住的一行下面起。
    pub(crate) fn reveal(&self, (row, column): (usize, usize), scroll: (f32, f64)) -> (f32, f64) {
        let (Some(&left), Some(&right)) = (self.edges.get(column), self.edges.get(column + 1))
        else {
            return scroll;
        };
        if self.frozen && row == 0 {
            return (
                scroll.0.clamp(0.0, self.max_scroll.0),
                scroll.1.clamp(0.0, self.max_scroll.1),
            );
        }
        let top = row as f64 * f64::from(self.row_h);
        let bottom = top + f64::from(self.row_h);
        // 冻结首行时钉住的一行占掉顶部一行高，滚动的视口从它下面开始。
        let span = match self.frozen {
            true => f64::from(self.body.h - self.row_h),
            false => f64::from(self.body.h),
        };
        let fit = |start: f64, end: f64, at: f64, span: f64| {
            if start < at {
                start
            } else if end > at + span {
                (end - span).min(start)
            } else {
                at
            }
        };
        (
            (fit(
                left.into(),
                right.into(),
                scroll.0.into(),
                self.body.w.into(),
            ) as f32)
                .clamp(0.0, self.max_scroll.0),
            fit(top, bottom, scroll.1, span).clamp(0.0, self.max_scroll.1),
        )
    }
}

#[cfg(test)]
mod tests;
