//! 编辑区底部的搜索结果视图：只列出命中的行，与上方源文件形成上下对照。
//!
//! 视图复用编辑器的文本绘制（行号、语法高亮、按行过滤、滚动），但只读：不画粘性滚动、
//! LSP 内联提示与诊断、追溯等装饰。本模块只负责开关、高度，以及把点击换算成源文件的行。

use std::time::Instant;

use winc_core::Selection;
use winc_editor::panes::PaneId;
use winc_editor::{Document, DocumentId, Search};

use super::*;
use crate::layout::{
    RESULTS_DEFAULT_ROWS, RESULTS_MIN_ROWS, RESULTS_ROW_MIN, ResultsHit, ResultsParts, Scrollbar,
    hscrollbar_thumb, results_max_rows, scroll_to_show, scrollbar_thumb,
};
use crate::theme::SCROLLBAR_HIT;

/// 搜索结果视图保存在文档里的视图编号：不是真实窗格，只借用 `Document` 按窗格保存的
/// 光标、滚动位置和行筛选。
pub(crate) const RESULTS_VIEW: PaneId = PaneId(u32::MAX);

/// 一组搜索条件：结果列表按组上色，高级搜索里每组模式各占一组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchGroup {
    /// 该组查找的内容。
    pub query: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// 命中高亮的颜色编号。
    pub color: usize,
    /// 该组的命中处数。
    pub hits: usize,
}

/// 一份统一的搜索结果：若干组条件，以及各组命中行合并、去重后按行号升序排列的行。
#[derive(Debug, Clone, Default)]
pub(crate) struct SearchResults {
    pub groups: Vec<SearchGroup>,
    pub lines: Vec<usize>,
    /// 所有组的命中处数之和。
    pub total: usize,
    /// 搜索是否已经完成；未完成时标题栏显示「正在搜索…」。
    pub complete: bool,
    /// 搜索耗时（毫秒），完成后才有值。
    pub elapsed_ms: Option<u128>,
}

impl SearchResults {
    /// 并入一组搜索命中的行：行号去重后仍保持升序，命中数累加。
    ///
    /// 多组搜索只要各调用一次本方法，就得到一份统一的结果列表。
    pub(crate) fn add_group(&mut self, group: SearchGroup, lines: &[usize]) {
        self.total += group.hits;
        self.groups.push(group);
        self.lines.extend_from_slice(lines);
        self.lines.sort_unstable();
        self.lines.dedup();
    }

    /// 返回光标所在（或其后最近的）命中行的序号，供当前条目使用。
    pub(crate) fn current(&self, caret_line: usize) -> Option<usize> {
        (!self.lines.is_empty()).then(|| {
            self.lines
                .partition_point(|&line| line < caret_line)
                .min(self.lines.len() - 1)
        })
    }

    /// 返回 `content` 上第一处匹配的列范围（字符偏移），供点击结果时在上方源文件里选中。
    ///
    /// 多组命中同一行时取最靠前的一处；该行已不匹配（文档已改）时返回 `None`。
    pub(crate) fn match_at(&self, content: &str) -> Option<(usize, usize)> {
        let mut first: Option<(usize, usize)> = None;
        for group in &self.groups {
            let Ok(matcher) = winc_editor::TextSearch::new(
                &group.query,
                group.case_sensitive,
                group.whole_word,
                group.regex,
            ) else {
                continue;
            };
            let Some(&(start, end)) = matcher.find_all(content).first() else {
                continue;
            };
            let (col, len) = (
                content[..start].chars().count(),
                content[start..end].chars().count(),
            );
            if first.is_none_or(|(at, _)| col < at) {
                first = Some((col, len));
            }
        }
        first
    }
}

/// 一次搜索的身份：这些条件变化时重新开始计时、清空滚动与当前条目。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResultsIdentity {
    doc: DocumentId,
    revision: u64,
    query: String,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
}

/// 一次搜索的进度：命中行数、命中处数与计数是否完成，变化时才重建结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResultsProgress {
    lines: usize,
    total: usize,
    counted: bool,
}

/// 结果视图当前的过滤条件：这些值不变时不必再改写文档的筛选。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResultsFilterKey {
    doc: DocumentId,
    revision: u64,
    query: String,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    lines: usize,
    searched: usize,
}

/// 搜索结果视图的界面状态：独立开关、可见行数、当前条目与展示用的结果。
#[derive(Debug)]
pub(crate) struct ResultsPanel {
    /// 面板是否显示；与查找条各自独立，关掉查找条不影响它。
    pub open: bool,
    /// 面板显示的行数（可为小数）：拖动上沿时连续变化，上限由窗口可用高度决定。
    pub rows: f32,
    /// 收缩前的编辑区卡片高度（逻辑像素），用于计算拖动时的最大行数。
    pub available: f32,
    /// 上次布局时的编辑区高度与面板卡片高度（逻辑像素）：几何变化时主动请求重绘。
    pub placed_available: f32,
    pub placed_h: f32,
    /// 当前展示的结果。
    pub results: SearchResults,
    /// 光标所在的命中行在结果列表中的序号。
    pub current: Option<usize>,
    /// 结果视图当前的滚动量（逻辑像素）、横向滚动量和内容信息；绘制时更新，供滚动条命中使用。
    pub scroll: f32,
    pub scroll_x: f32,
    pub content_rows: usize,
    pub max_x: f32,
    /// 正在用编辑器绘制结果视图：绘制路径据此跳过光标、LSP 等装饰。
    pub(crate) drawing: bool,
    identity: Option<ResultsIdentity>,
    progress: Option<ResultsProgress>,
    filter_key: Option<ResultsFilterKey>,
    started: Instant,
}

impl Default for ResultsPanel {
    fn default() -> Self {
        ResultsPanel {
            open: false,
            rows: RESULTS_DEFAULT_ROWS,
            available: 0.0,
            placed_available: 0.0,
            placed_h: 0.0,
            results: SearchResults::default(),
            current: None,
            scroll: 0.0,
            scroll_x: 0.0,
            content_rows: 0,
            max_x: 0.0,
            drawing: false,
            identity: None,
            progress: None,
            filter_key: None,
            started: Instant::now(),
        }
    }
}

impl ResultsPanel {
    /// 按查找条当前的搜索结果刷新面板数据；搜索是时间分片的，每帧都可能多出几行。
    fn sync(&mut self, search: &Search, doc: Option<&Document>) {
        let Some(doc) = doc.filter(|doc| search.is_for(doc)) else {
            self.results = SearchResults::default();
            self.identity = None;
            self.progress = None;
            self.current = None;
            self.filter_key = None;
            return;
        };
        let identity = ResultsIdentity {
            doc: doc.id,
            revision: doc.revision,
            query: search.query.clone(),
            case_sensitive: search.case_sensitive,
            whole_word: search.whole_word,
            regex: search.regex,
        };
        if self.identity.as_ref() != Some(&identity) {
            self.identity = Some(identity);
            self.progress = None;
            self.filter_key = None;
            self.started = Instant::now();
            self.current = None;
        }
        let progress = ResultsProgress {
            lines: search.lines().len(),
            total: search.total_matches(),
            counted: search.is_counted(),
        };
        if self.progress == Some(progress) {
            return;
        }
        self.progress = Some(progress);
        let mut results = SearchResults::default();
        if !search.query.is_empty() {
            let group = SearchGroup {
                query: search.query.clone(),
                case_sensitive: search.case_sensitive,
                whole_word: search.whole_word,
                regex: search.regex,
                color: 0,
                hits: search.total_matches(),
            };
            results.add_group(group, search.lines());
        }
        results.complete = progress.counted;
        results.elapsed_ms = progress.counted.then(|| self.started.elapsed().as_millis());
        self.results = results;
    }
}

impl App {
    /// 每帧把搜索结果整理成面板数据，让结果视图只显示命中行，并让当前条目跟着上方光标。
    pub(in crate::app) fn sync_results(&mut self) {
        let caret = self
            .editor
            .active()
            .map(|doc| doc.text().line_of(doc.selection.head));
        let (search, doc) = (&self.bars.search, self.editor.active());
        self.bars.results.sync(search, doc);
        self.apply_results_filter();
        let current = caret.and_then(|line| self.bars.results.results.current(line));
        if current != self.bars.results.current {
            self.bars.results.current = current;
            self.reveal_current_result();
        }
    }

    /// 把命中行写进结果视图的筛选：只有命中行显示，其余行隐藏。
    ///
    /// 结果视图借用文档上另存的一份视图状态（见 [`RESULTS_VIEW`]），与上方源文件互不影响。
    fn apply_results_filter(&mut self) {
        if !self.bars.results.open {
            return;
        }
        let Some(doc) = self.editor.active() else {
            self.bars.results.filter_key = None;
            return;
        };
        if !doc.shows_text() || !self.bars.search.is_for(doc) {
            return;
        }
        let key = ResultsFilterKey {
            doc: doc.id,
            revision: doc.revision,
            query: self.bars.search.query.clone(),
            case_sensitive: self.bars.search.case_sensitive,
            whole_word: self.bars.search.whole_word,
            regex: self.bars.search.regex,
            lines: self.bars.results.results.lines.len(),
            searched: self.bars.search.searched_lines(),
        };
        if self.bars.results.filter_key.as_ref() == Some(&key) {
            return;
        }
        // 查询为空（尚未输入）时显示全部行；大文件不能筛选时也退回全文。
        let shown =
            (!self.bars.search.query.is_empty()).then(|| self.bars.results.results.lines.clone());
        let searched = self.bars.search.searched_lines();
        let source = self.editor.panes.focused;
        let text_h = self.results_parts().text.h;
        if let Some(doc) = self.editor.active_mut() {
            doc.switch_view(RESULTS_VIEW);
            doc.filter_lines(shown.as_deref(), searched);
            // 筛选后显示的行变少：旧滚动量可能已超出末尾，收紧到最后一个显示行。
            if text_h > 0.0 {
                let last = doc.text().line_count().saturating_sub(1);
                let rows = doc.folds().row_of(last) as f32 + 1.0;
                let max = (rows - text_h / self.fonts.line_height.max(RESULTS_ROW_MIN)).max(0.0);
                if doc.scroll_line as f32 > max {
                    doc.scroll_line = max as f64;
                }
            }
            doc.switch_view(source);
        }
        self.bars.results.filter_key = Some(key);
        // 筛选改变后结果视图要立刻重画：否则可能停在上一次带提示/未筛选的画面上。
        self.request_redraw();
    }

    /// 把结果视图滚到当前条目可见，并把该行第一处匹配选中。
    fn reveal_current_result(&mut self) {
        if !self.bars.results.open {
            return;
        }
        let Some(index) = self.bars.results.current else {
            return;
        };
        let Some(&line) = self.bars.results.results.lines.get(index) else {
            return;
        };
        // 结果可能还是上一个文档的（切换标签后尚未同步）：行号超出当前文档时不做定位。
        let Some(line_count) = self.editor.active().map(|doc| doc.text().line_count()) else {
            return;
        };
        if line >= line_count {
            return;
        }
        let parts = self.results_parts();
        let view_h = view_height(&parts);
        if view_h <= 0.0 {
            return;
        }
        let source = self.editor.panes.focused;
        if let Some(doc) = self.editor.active_mut() {
            doc.switch_view(RESULTS_VIEW);
            let row = doc.folds().row_of(line);
            let scroll = doc.scroll_line as f32 * parts.row_h;
            let next = scroll_to_show(
                scroll,
                row as f32 * parts.row_h,
                (row + 1) as f32 * parts.row_h,
                view_h,
            );
            if (next - scroll).abs() >= 0.01 {
                doc.scroll_line = (next / parts.row_h) as f64;
            }
            let content = doc.text().line_content(line).slice().to_string();
            let start = doc.text().line_start(line);
            let (col, len) = self
                .bars
                .results
                .results
                .match_at(&content)
                .unwrap_or((0, 0));
            doc.selection = Selection::new(start + col, start + col + len);
            self.bars.results.scroll = doc.scroll_line as f32 * parts.row_h;
            doc.switch_view(source);
        }
    }

    /// 返回绘制与命中共用的结果视图几何。
    pub(crate) fn results_parts(&self) -> ResultsParts {
        ResultsParts::new(
            self.layout.results,
            self.fonts.line_height.max(RESULTS_ROW_MIN),
        )
    }

    /// 返回 `(x, y)` 处结果视图上的可点击部位；没打开或点在空白处时为 `None`。
    pub(in crate::app) fn results_hit_at(&self, x: f32, y: f32) -> Option<ResultsHit> {
        if self.layout.results.h <= 0.0 {
            return None;
        }
        self.results_parts().hit_at(x, y)
    }

    /// 返回 `(x, y)` 处结果视图自己的滚动条；竖直和水平两条，内容放得下时为 `None`。
    pub(in crate::app) fn results_scrollbar_hit(&self, x: f32, y: f32) -> Option<(Scrollbar, f32)> {
        if self.layout.results.h <= 0.0 {
            return None;
        }
        let parts = self.results_parts();
        let text = parts.text;
        if text.w <= SCROLLBAR_HIT || text.h <= SCROLLBAR_HIT {
            return None;
        }
        let vertical = Rect::new(
            text.right() - SCROLLBAR_HIT,
            text.y,
            SCROLLBAR_HIT,
            text.h - SCROLLBAR_HIT,
        );
        if vertical.contains(x, y) {
            let content = self.bars.results.content_rows as f32 * parts.row_h;
            let thumb = scrollbar_thumb(vertical, self.bars.results.scroll, content)?;
            let grab = if (thumb.y..thumb.y + thumb.h).contains(&y) {
                y - thumb.y
            } else {
                thumb.h / 2.0
            };
            return Some((Scrollbar::Results, grab));
        }
        let horizontal = Rect::new(
            text.x,
            text.bottom() - SCROLLBAR_HIT,
            text.w - SCROLLBAR_HIT,
            SCROLLBAR_HIT,
        );
        if horizontal.contains(x, y) {
            let content = horizontal.w + self.bars.results.max_x;
            let thumb = hscrollbar_thumb(horizontal, self.bars.results.scroll_x, content)?;
            let grab = if (thumb.x..thumb.x + thumb.w).contains(&x) {
                x - thumb.x
            } else {
                thumb.w / 2.0
            };
            return Some((Scrollbar::ResultsHorizontal, grab));
        }
        None
    }

    /// 按结果视图当前高度收紧滚动量，返回是否改变。
    ///
    /// 面板或窗口变高后，旧滚动量可能已超过新的上限：不收紧的话最后一行之后会留下整片空白。
    pub(in crate::app) fn clamp_results_view_scroll(&mut self) -> bool {
        if !self.bars.results.open {
            return false;
        }
        let parts = self.results_parts();
        let view_h = view_height(&parts);
        if view_h <= 0.0 {
            return false;
        }
        let source = self.editor.panes.focused;
        let mut tightened = false;
        if let Some(doc) = self.editor.active_mut() {
            doc.switch_view(RESULTS_VIEW);
            let line_count = doc.text().line_count();
            let rows = doc.folds().row_count(line_count) as f32;
            let max = (rows - view_h / parts.row_h).max(0.0);
            if doc.scroll_line as f32 > max {
                doc.scroll_line = max as f64;
                tightened = true;
            }
            self.bars.results.scroll = doc.scroll_line as f32 * parts.row_h;
            doc.switch_view(source);
        }
        tightened
    }

    /// 切换底部搜索结果视图；只在能显示文本行的标签上可用。
    pub(in crate::app) fn toggle_results(&mut self) {
        if self.bars.results.open {
            self.close_results();
            return;
        }
        if !self.active_shows_text() || self.markdown_focused() || self.table_find_active() {
            return;
        }
        self.bars.results.open = true;
        self.bars.results.filter_key = None;
        self.relayout();
        self.sync_results();
        self.reveal_current_result();
        self.request_redraw();
    }

    /// 收起结果视图；结果与它保存的滚动位置保留，再打开时直接显示，也不影响查找条。
    pub(in crate::app) fn close_results(&mut self) {
        if !self.bars.results.open {
            return;
        }
        self.bars.results.open = false;
        self.relayout();
        self.request_redraw();
    }

    /// 处理结果视图上的点击：上沿用于拖动高度，正文点击定位上方源文件。
    pub(in crate::app) fn press_results(&mut self, hit: ResultsHit) {
        match hit {
            ResultsHit::Handle => {}
            ResultsHit::Text => self.press_results_text(),
        }
    }

    /// 点击结果视图的正文：按显示行换算出源文件的行，再在上方选中该行的第一处匹配。
    fn press_results_text(&mut self) {
        let (x, y) = self.pointer.mouse;
        let parts = self.results_parts();
        if !parts.text.contains(x, y) {
            return;
        }
        let source = self.editor.panes.focused;
        let line = if let Some(doc) = self.editor.active_mut() {
            doc.switch_view(RESULTS_VIEW);
            let line_count = doc.text().line_count();
            let last = line_count.saturating_sub(1);
            let rows = doc.folds().row_count(line_count).max(1);
            let row = ((y - parts.text.y) / parts.row_h + doc.scroll_line as f32).max(0.0) as usize;
            let line = doc.folds().line_of_row(row.min(rows - 1)).min(last);
            let start = doc.text().line_start(line);
            doc.selection = Selection::point(start);
            doc.switch_view(source);
            Some(line)
        } else {
            None
        };
        if let Some(line) = line {
            self.jump_to_line(line);
        }
    }

    /// 在上方源文件里跳到第 `line` 行，并选中该行的第一处匹配；焦点回到编辑区。
    pub(in crate::app) fn jump_to_line(&mut self, line: usize) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let line = line.min(doc.text().line_count().saturating_sub(1));
        let content = doc.text().line_content(line).slice().to_string();
        let (col, len) = self
            .bars
            .results
            .results
            .match_at(&content)
            .unwrap_or((0, 0));
        self.focus = Focus::Editor;
        self.go_to(line, col, len);
        self.request_redraw();
    }

    /// 把结果视图竖直滚到 `to`（逻辑像素）。
    pub(in crate::app) fn set_results_scroll(&mut self, to: f32) {
        let parts = self.results_parts();
        let view_h = view_height(&parts);
        let content = self.bars.results.content_rows as f32 * parts.row_h;
        let max = (content - view_h).max(0.0);
        let to = to.clamp(0.0, max);
        if (to - self.bars.results.scroll).abs() < 0.01 {
            return;
        }
        self.bars.results.scroll = to;
        let source = self.editor.panes.focused;
        if let Some(doc) = self.editor.active_mut() {
            doc.switch_view(RESULTS_VIEW);
            doc.scroll_line = (to / parts.row_h) as f64;
            doc.switch_view(source);
        }
        self.request_redraw();
    }

    /// 把结果视图横向滚到 `to`（逻辑像素）。
    pub(in crate::app) fn set_results_scroll_x(&mut self, to: f32) {
        let to = to.clamp(0.0, self.bars.results.max_x);
        if (to - self.bars.results.scroll_x).abs() < 0.01 {
            return;
        }
        self.bars.results.scroll_x = to;
        let source = self.editor.panes.focused;
        if let Some(doc) = self.editor.active_mut() {
            doc.switch_view(RESULTS_VIEW);
            doc.scroll_x = to;
            doc.switch_view(source);
        }
        self.request_redraw();
    }

    /// 滚轮滚动结果视图（不滚动上方源文件）。
    pub(in crate::app) fn scroll_results(&mut self, dy: f32) {
        let parts = self.results_parts();
        let view_h = view_height(&parts);
        if view_h <= 0.0 {
            return;
        }
        let content = self.bars.results.content_rows as f32 * parts.row_h;
        let max = (content - view_h).max(0.0);
        self.set_results_scroll((self.bars.results.scroll + dy).clamp(0.0, max));
    }

    /// 横向滚动结果视图（Shift+滚轮、横向滚轮或拖动水平滚动条）。
    pub(in crate::app) fn scroll_results_x(&mut self, dx: f32) {
        self.set_results_scroll_x(self.bars.results.scroll_x + dx);
    }

    /// 调整结果视图的行数（可为小数），拖动与双击复位都经过这里。
    ///
    /// 只限制最少一行和「上方源文件至少留两行」，不设固定最大行数；每次变化立刻重新布局并
    /// 请求重绘，使拖动过程中面板跟着指针走。
    pub(in crate::app) fn resize_results(&mut self, rows: f32) {
        let row_h = self.fonts.line_height.max(RESULTS_ROW_MIN);
        let max = results_max_rows(self.bars.results.available, row_h);
        let rows = rows.clamp(RESULTS_MIN_ROWS, max);
        if (rows - self.bars.results.rows).abs() < 0.01 {
            return;
        }
        self.bars.results.rows = rows;
        self.relayout();
        self.request_redraw();
    }

    /// 拖动上沿改变行数：向上拖增大面板，按像素连续变化。
    pub(in crate::app) fn drag_results_resize(&mut self, y: f32, start_y: f32, start_rows: f32) {
        let row_h = self.fonts.line_height.max(RESULTS_ROW_MIN);
        self.resize_results(start_rows + (start_y - y) / row_h);
        // 拖到边界时行数不再变化，也要刷新当前帧的悬停与光标。
        self.request_redraw();
    }
}

/// 结果视图正文的可见高度：文字区减去底部的横向滚动条。
fn view_height(parts: &ResultsParts) -> f32 {
    (parts.text.h - SCROLLBAR_HIT).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(query: &str, hits: usize, color: usize) -> SearchGroup {
        SearchGroup {
            query: query.into(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            color,
            hits,
        }
    }

    #[test]
    fn groups_merge_into_one_sorted_line_list() {
        let mut results = SearchResults::default();
        results.add_group(group("ERROR", 3, 0), &[2, 10, 20, 20]);
        results.add_group(group("timeout", 2, 1), &[1, 10, 30]);
        assert_eq!(results.lines, [1, 2, 10, 20, 30]);
        assert_eq!(results.total, 5);
        assert_eq!(results.groups.len(), 2);
        assert_eq!(results.current(10), Some(2));
        assert_eq!(results.current(11), Some(3));
        assert_eq!(results.current(99), Some(4));
        assert_eq!(SearchResults::default().current(0), None);
    }

    #[test]
    fn match_at_takes_the_earliest_match_of_any_group() {
        let mut results = SearchResults::default();
        results.add_group(group("timeout", 1, 0), &[7]);
        results.add_group(group("ERROR", 1, 1), &[7]);
        assert_eq!(results.match_at("ERROR after timeout"), Some((0, 5)));
        // 命中位置按字符计，多字节文字不会把列号算偏。
        assert_eq!(results.match_at("中文 timeout 结束"), Some((3, 7)));
        assert_eq!(results.match_at("nothing here"), None);
        assert_eq!(SearchResults::default().match_at("ERROR"), None);
    }
}
