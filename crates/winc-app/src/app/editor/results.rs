//! 编辑区底部的搜索结果面板：把命中的行单独列出来，与上方源文件形成上下对照。
//!
//! 面板只负责展示一份 [`SearchResults`]。目前这份结果由查找条的一组条件产生；将来高级搜索把
//! 多组条件的结果通过 [`SearchResults::add_group`] 合进同一份列表，面板的绘制与交互都不需要改。

use std::time::Instant;

use winc_editor::{Document, DocumentId, Search};

use super::*;
use crate::layout::{
    RESULTS_DEFAULT_ROWS, RESULTS_MIN_ROWS, RESULTS_ROW_MIN, ResultsHit, ResultsParts, Scrollbar,
    results_max_rows, scroll_to_show, scrollbar_thumb,
};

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

    /// 返回光标所在（或其后最近的）命中行的序号，供标题栏和选中行使用。
    pub(crate) fn current(&self, caret_line: usize) -> Option<usize> {
        (!self.lines.is_empty()).then(|| {
            self.lines
                .partition_point(|&line| line < caret_line)
                .min(self.lines.len() - 1)
        })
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

/// 搜索结果面板的界面状态：独立开关、可见行数、滚动、当前条目与展示用的结果。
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
    /// 结果列表的滚动量（逻辑像素）。
    pub scroll: f32,
    /// 当前展示的结果。
    pub results: SearchResults,
    /// 光标所在的命中行在结果列表中的序号。
    pub current: Option<usize>,
    identity: Option<ResultsIdentity>,
    progress: Option<ResultsProgress>,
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
            scroll: 0.0,
            results: SearchResults::default(),
            current: None,
            identity: None,
            progress: None,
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
            self.started = Instant::now();
            self.scroll = 0.0;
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

    /// 按结果列表当前高度收紧滚动量，返回是否改变。
    ///
    /// 面板或窗口变高后，旧滚动量可能已超过新的上限：不收紧的话列表最后一行之后会留下整片
    /// 空白，看起来像「没有重新渲染」，直到用户再滚一次滚轮才补齐。
    pub(crate) fn clamp_scroll(&mut self, list_h: f32, row_h: f32) -> bool {
        let max = (self.results.lines.len() as f32 * row_h - list_h).max(0.0);
        let scroll = self.scroll.min(max);
        if (scroll - self.scroll).abs() < 0.01 {
            return false;
        }
        self.scroll = scroll;
        true
    }
}

impl App {
    /// 每帧把搜索结果整理成面板数据，并让当前条目（与列表滚动）跟随上方源文件的光标。
    pub(in crate::app) fn sync_results(&mut self) {
        let caret = self
            .editor
            .active()
            .map(|doc| doc.text().line_of(doc.selection.head));
        let (search, doc) = (&self.bars.search, self.editor.active());
        self.bars.results.sync(search, doc);
        let current = caret.and_then(|line| self.bars.results.results.current(line));
        if current != self.bars.results.current {
            self.bars.results.current = current;
            self.reveal_current_result();
        }
    }

    /// 把结果列表滚到当前条目可见；面板收起时几何为空，不做滚动。
    fn reveal_current_result(&mut self) {
        if !self.bars.results.open {
            return;
        }
        let Some(index) = self.bars.results.current else {
            return;
        };
        let parts = self.results_parts();
        if parts.list.h <= 0.0 {
            return;
        }
        self.bars.results.scroll = scroll_to_show(
            self.bars.results.scroll,
            index as f32 * parts.row_h,
            (index + 1) as f32 * parts.row_h,
            parts.list.h,
        );
    }

    /// 返回绘制与命中共用的结果面板几何。
    pub(crate) fn results_parts(&self) -> ResultsParts {
        ResultsParts::new(
            self.layout.results,
            self.fonts.line_height.max(RESULTS_ROW_MIN),
        )
    }

    /// 返回 `(x, y)` 处结果面板上的可点击部位；面板没打开或点在空白处时为 `None`。
    pub(in crate::app) fn results_hit_at(&self, x: f32, y: f32) -> Option<ResultsHit> {
        if self.layout.results.h <= 0.0 {
            return None;
        }
        let parts = self.results_parts();
        let max =
            (self.bars.results.results.lines.len() as f32 * parts.row_h - parts.list.h).max(0.0);
        parts.hit_at(
            x,
            y,
            self.bars.results.scroll.min(max),
            self.bars.results.results.lines.len(),
        )
    }

    /// 返回结果列表右端竖直滚动条的命中（滚动条、抓住滑块的位置）；内容放得下时为 `None`。
    pub(in crate::app) fn results_scrollbar_hit(&self, x: f32, y: f32) -> Option<(Scrollbar, f32)> {
        if self.layout.results.h <= 0.0 {
            return None;
        }
        let parts = self.results_parts();
        if !parts.list.contains(x, y) || x < parts.list.right() - crate::theme::SCROLLBAR_HIT {
            return None;
        }
        let content = self.bars.results.results.lines.len() as f32 * parts.row_h;
        let thumb = scrollbar_thumb(parts.list, self.bars.results.scroll, content)?;
        let grab = if (thumb.y..thumb.y + thumb.h).contains(&y) {
            y - thumb.y
        } else {
            thumb.h / 2.0
        };
        Some((Scrollbar::Results, grab))
    }

    /// 拖动滚动条时把结果列表滚到 `to`（逻辑像素）。
    pub(in crate::app) fn set_results_scroll(&mut self, to: f32) {
        let parts = self.results_parts();
        let max =
            (self.bars.results.results.lines.len() as f32 * parts.row_h - parts.list.h).max(0.0);
        let scroll = to.clamp(0.0, max);
        if (scroll - self.bars.results.scroll).abs() >= 0.01 {
            self.bars.results.scroll = scroll;
            self.request_redraw();
        }
    }

    /// 切换底部搜索结果面板；只在能显示文本行的标签上可用。
    pub(in crate::app) fn toggle_results(&mut self) {
        if self.bars.results.open {
            self.close_results();
            return;
        }
        if !self.active_shows_text() || self.markdown_focused() {
            return;
        }
        self.bars.results.open = true;
        self.relayout();
        self.sync_results();
        self.reveal_current_result();
        self.request_redraw();
    }

    /// 收起结果面板；搜索结果保留，再打开时直接显示，也不影响查找条。
    pub(in crate::app) fn close_results(&mut self) {
        if !self.bars.results.open {
            return;
        }
        self.bars.results.open = false;
        self.relayout();
        self.request_redraw();
    }

    /// 处理面板上的按钮和结果行：把手由按下时直接开始拖动，不走这里。
    pub(in crate::app) fn press_results(&mut self, hit: ResultsHit) {
        match hit {
            ResultsHit::Close => self.close_results(),
            ResultsHit::Handle => {}
            ResultsHit::Row(index) => self.jump_to_result(index),
        }
    }

    /// 点击第 `index` 条结果：上方源文件跳到对应行，焦点回到编辑区。
    pub(in crate::app) fn jump_to_result(&mut self, index: usize) {
        let Some(&line) = self.bars.results.results.lines.get(index) else {
            return;
        };
        self.bars.results.current = Some(index);
        self.focus = Focus::Editor;
        self.go_to(line, 0, 0);
        self.request_redraw();
    }

    /// 滚轮滚动结果列表（不滚动上方源文件）。
    pub(in crate::app) fn scroll_results(&mut self, dy: f32) {
        let parts = self.results_parts();
        let before = self.bars.results.scroll;
        self.bars.results.scroll = (before + dy).max(0.0);
        self.bars.results.clamp_scroll(parts.list.h, parts.row_h);
        if self.bars.results.scroll != before {
            self.request_redraw();
        }
    }

    /// 调整结果面板的行数（可为小数），拖动与双击复位都经过这里。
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
}
