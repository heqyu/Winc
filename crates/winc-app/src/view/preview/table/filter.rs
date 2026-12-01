//! 表格预览的过滤控件：列头的漏斗按钮、角格的冻结按钮、打开的过滤下拉和顶部的全局搜索条。
//!
//! 控件画在表格上面（下拉和搜索条浮在其他内容的最上层），绘制时把可点击的矩形写回
//! [`TableLayout`]，点击、滚轮和键盘按它们处理（见 `app::preview::tables`）。

use cpui_render::{Font, Frame, Rect};
use winc_i18n::t;

use crate::app::preview::tables::VALUES_MAX;
use crate::app::{App, Focus};
use crate::icons;
use crate::layout::drawn_scroll;
use crate::theme::RADIUS_ROW;
use crate::view::fields::draw_bar_field;
use crate::view::{draw_floating_bar, ellipsize, ui_baseline};

/// 全局搜索条的高度（逻辑像素，取自调参）。
pub(super) const SEARCH_H: f32 = 30.0;
/// 列头过滤按钮和角格图钉按钮的边长（逻辑像素，取自调参）。
pub(super) const BUTTON_W: f32 = 16.0;
/// 工作表标签栏滚动箭头按钮的宽（逻辑像素，取自调参）。
pub(super) const ARROW_W: f32 = 22.0;
/// 标签栏左端两个箭头按钮占的宽度（含按钮间的间距，逻辑像素）。
pub(super) const ARROWS_LEAD: f32 = ARROW_W * 2.0 + 6.0;
/// 过滤下拉的宽度（逻辑像素，取自调参）。
const POPUP_W: f32 = 240.0;
/// 过滤下拉中输入框和「清除筛选」一行的高（逻辑像素，取自调参）。
const POPUP_ROW: f32 = 26.0;
/// 值列表中一行的高（逻辑像素，取自调参）。
const POPUP_LIST_ROW: f32 = 24.0;
/// 值列表最多显示的高（逻辑像素，取自调参）；更多时在列表中滚动。
const POPUP_LIST_H: f32 = 240.0;
/// 勾选框的边长（逻辑像素）。
const CHECK: f32 = 13.0;

/// 绘制列头的过滤按钮：漏斗；该列有过滤条件时用强调色画。
pub(super) fn draw_filter_button(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    active: bool,
    hovered: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    if hovered {
        frame.rect_corners(rect, [RADIUS_ROW; 4], p.hover, clip);
    }
    let color = if active {
        p.accent
    } else if hovered {
        p.text
    } else {
        p.text_muted
    };
    icons::filter(frame, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), color, clip);
}

/// 绘制角格中冻结首行的按钮：图钉；冻结时用强调色画。
pub(super) fn draw_freeze_button(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    frozen: bool,
    hovered: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    if hovered {
        frame.rect_corners(rect, [RADIUS_ROW; 4], p.hover, clip);
    }
    let color = if frozen {
        p.accent
    } else if hovered {
        p.text
    } else {
        p.text_muted
    };
    icons::push_pin(frame, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), color, clip);
}

/// 绘制输入框的底色和边框；有焦点时外圈是强调色。
fn field_box(app: &App, frame: &mut Frame<'_>, rect: Rect, clip: Rect, focused: bool) {
    let p = &*app.palette;
    frame.rect_clipped(rect, RADIUS_ROW, p.editor_bg, clip);
    frame.rect_clipped(rect, RADIUS_ROW, if focused { p.accent } else { p.border }, clip);
}

/// 绘制一个勾选框：勾上时是强调色的实心方块加勾，没有时是空框。
fn checkbox(app: &App, frame: &mut Frame<'_>, rect: Rect, checked: bool, clip: Rect) {
    let p = &*app.palette;
    if checked {
        frame.rect_clipped(rect, 3.0, p.accent, clip);
        icons::check(
            frame,
            (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
            7.0,
            p.popup_bg,
            clip,
        );
    } else {
        frame.rect_clipped(rect, 3.0, p.editor_bg, clip);
        frame.rect_clipped(rect, 3.0, p.border, clip);
    }
}

/// 绘制顶部的全局搜索条：放大镜、输入框、右边的匹配行数和关闭按钮。
///
/// 绘制时把整条、输入框和关闭按钮的矩形写回 [`crate::app::preview::tables::SearchBar`]，
/// 供点击使用。
pub(super) fn draw_search_bar(
    app: &mut App,
    frame: &mut Frame<'_>,
    bar: Rect,
    matches: (usize, usize),
) {
    let p = &*app.palette;
    frame.surface(bar, p.sidebar_bg);
    frame.rect(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), p.border);
    icons::search(frame, (bar.x + 15.0, bar.y + bar.h / 2.0), 0.8, p.text_muted, bar);
    let close = Rect::new(bar.right() - 24.0, bar.y + (bar.h - 18.0) / 2.0, 18.0, 18.0);
    // 匹配的行数写在关闭按钮的左边。
    let note = t!(
        "preview-table-search-matches",
        shown = matches.0,
        total = matches.1
    );
    let note_w = frame.measure(Font::ui(app.fonts.ui_small), &note);
    let baseline = ui_baseline(app, bar, app.fonts.ui_small);
    frame.text(
        Font::ui(app.fonts.ui_small),
        (close.x - 10.0 - note_w, baseline),
        &note,
        p.text_dim,
        bar,
    );
    let input = Rect::new(
        bar.x + 27.0,
        bar.y + 4.0,
        (close.x - 10.0 - note_w - bar.x - 27.0).max(40.0),
        bar.h - 8.0,
    );
    let focused = app.focus == Focus::TableSearch;
    let Some(mut state) = app.preview.table_layout.search_bar.take() else {
        return;
    };
    state.matches = matches;
    state.bar = bar;
    state.input = input;
    state.close = close;
    field_box(app, frame, input, bar, focused);
    if state.field.text().is_empty() && !focused {
        let placeholder = t!("preview-table-search-placeholder");
        let baseline = ui_baseline(app, input, app.fonts.ui);
        frame.text(
            Font::ui(app.fonts.ui),
            (input.x + 8.0, baseline),
            placeholder,
            p.text_dim,
            input,
        );
    }
    let caret = draw_bar_field(
        app,
        frame,
        input.inset(6.0, 0.0),
        &mut state.field,
        "",
        focused,
    );
    app.preview.table_layout.search_bar = Some(state);
    if focused {
        app.ime.cursor = caret;
    }
    let (mouse_x, mouse_y) = app.mouse_position();
    let hot = !app.pointer_dragging() && close.contains(mouse_x, mouse_y);
    if hot {
        frame.rect_corners(close, [RADIUS_ROW; 4], p.hover, bar);
    }
    icons::close(
        frame,
        (close.x + close.w / 2.0, close.y + close.h / 2.0),
        6.0,
        if hot { p.text } else { p.text_muted },
        bar,
    );
}

/// 绘制打开的过滤下拉：面板浮在列头下面，里面是查询文字的输入框、勾选的值列表和
/// 「清除筛选」。
///
/// `anchor` 是该列的过滤按钮，面板与它的列对齐；`grid` 是表格的区域（含列名一行），面板
/// 不超出它。绘制时把面板和各部件的矩形写回下拉，供点击和滚轮使用。
pub(super) fn draw_filter_popup(app: &mut App, frame: &mut Frame<'_>, anchor: Rect, grid: Rect) {
    let p = &*app.palette;
    let Some(mut popup) = app.preview.table_layout.popup.take() else {
        return;
    };
    let (sheet, column) = (popup.at.1, popup.at.2);
    let loading = popup.values.is_none();
    // 该列有没有条件：有则面板底部放「清除筛选」。
    let column_filter = app
        .editor
        .active()
        .and_then(|d| d.table.as_deref())
        .and_then(|v| v.filters.get(&sheet))
        .map(|f| {
            (
                f.columns.contains_key(&column) || f.values.contains_key(&column),
                f.values.get(&column).cloned(),
            )
        });
    let (filtered, checked) = column_filter.unwrap_or((false, None));

    let w = POPUP_W.max(anchor.w).min((grid.w - 16.0).max(120.0));
    // 值列表：「全选」一行，其后各值一行，最后是截断说明；还没统计好时只有一行「…」。
    let capped = popup.values.as_ref().is_some_and(|values| values.1);
    let rows = if loading {
        1
    } else {
        popup.shown.len() + 1 + usize::from(capped)
    };
    let list_h = (rows as f32 * POPUP_LIST_ROW).clamp(POPUP_LIST_ROW, POPUP_LIST_H);
    let clear_h = if filtered { POPUP_ROW + 6.0 } else { 0.0 };
    let h = 8.0 + POPUP_ROW + 6.0 + list_h + clear_h + 8.0;
    let x = (anchor.x + anchor.w - w)
        .max(grid.x + 8.0)
        .min((grid.right() - w - 8.0).max(grid.x + 8.0));
    let y = (anchor.bottom() + 2.0).min((grid.bottom() - h).max(grid.y));
    let panel = Rect::new(x.round(), y.round(), w.round(), h.round());

    draw_floating_bar(frame, p, panel, grid);
    popup.panel = panel;

    // 输入框：按文字过滤该列。
    let input = Rect::new(panel.x + 8.0, panel.y + 8.0, panel.w - 16.0, POPUP_ROW);
    popup.input = input;
    let focused = app.focus == Focus::TableFilter;
    field_box(app, frame, input, grid, focused);
    if popup.field.text().is_empty() && !focused {
        let baseline = ui_baseline(app, input, app.fonts.ui);
        frame.text(
            Font::ui(app.fonts.ui),
            (input.x + 8.0, baseline),
            t!("preview-table-filter-search"),
            p.text_dim,
            input,
        );
    }
    let caret = draw_bar_field(
        app,
        frame,
        input.inset(6.0, 0.0),
        &mut popup.field,
        "",
        focused,
    );
    if focused {
        app.ime.cursor = caret;
    }

    // 值列表：按滚动位置画可见的行，行上记下矩形供点击。
    let list = Rect::new(panel.x + 4.0, input.bottom() + 6.0, panel.w - 8.0, list_h);
    popup.list = list;
    let scroll = drawn_scroll(popup.scroll);
    let row_rect =
        |i: usize| Rect::new(list.x + 4.0, list.y + i as f32 * POPUP_LIST_ROW - scroll, list.w - 8.0, POPUP_LIST_ROW);
    let visible = |rect: &Rect| rect.bottom() >= list.y && rect.y <= list.bottom();
    let (mouse_x, mouse_y) = app.mouse_position();
    let check_row = |app: &App, frame: &mut Frame<'_>, rect: Rect, text: &str, checked: bool, dim: bool| {
        let hot = !app.pointer_dragging() && rect.contains(mouse_x, mouse_y);
        if hot {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, list);
        }
        let box_rect = Rect::new(
            rect.x + 6.0,
            rect.y + (POPUP_LIST_ROW - CHECK) / 2.0,
            CHECK,
            CHECK,
        );
        checkbox(app, frame, box_rect, checked, list);
        let shown = ellipsize(frame, text, app.fonts.ui, rect.w - CHECK - 24.0);
        let baseline = ui_baseline(app, rect, app.fonts.ui);
        let font = if dim {
            Font::ui(app.fonts.ui).italic()
        } else {
            Font::ui(app.fonts.ui)
        };
        frame.text(
            font,
            (rect.x + CHECK + 12.0, baseline),
            &shown,
            if dim { p.text_dim } else { p.text },
            list,
        );
    };

    popup.rows.clear();
    if loading {
        // 值还没统计好：一行「…」。
        let rect = row_rect(0);
        popup.all = None;
        if visible(&rect) {
            let baseline = ui_baseline(app, rect, app.fonts.ui);
            frame.text(
                Font::ui(app.fonts.ui),
                (rect.x + CHECK + 12.0, baseline),
                "…",
                p.text_dim,
                list,
            );
        }
    } else {
        // 「全选」：显示中的值都勾着时是勾上的，点它取消或勾上显示中的全部。
        let rect = row_rect(0);
        let all = popup.shown.iter().all(|value| {
            checked
                .as_ref()
                .is_none_or(|kept| kept.contains(value.as_str()))
        });
        popup.all = visible(&rect).then_some(rect);
        if visible(&rect) {
            check_row(
                app,
                frame,
                rect,
                t!("preview-table-filter-all"),
                all,
                false,
            );
        }
        for (i, value) in popup.shown.iter().enumerate() {
            let rect = row_rect(i + 1);
            if !visible(&rect) {
                continue;
            }
            let is_checked = checked.as_ref().is_none_or(|kept| kept.contains(value.as_str()));
            let text = if value.is_empty() {
                t!("preview-table-filter-blank").to_owned()
            } else {
                value.clone()
            };
            popup.rows.push((value.clone(), rect));
            check_row(app, frame, rect, &text, is_checked, value.is_empty());
        }
        // 值太多只列出了前一部分时，列表末尾一行说明。
        if capped {
            let rect = row_rect(popup.shown.len() + 1);
            if visible(&rect) {
                let note = t!("preview-table-filter-values", count = VALUES_MAX);
                let baseline = ui_baseline(app, rect, app.fonts.ui_small);
                frame.text(
                    Font::ui(app.fonts.ui_small),
                    (rect.x + CHECK + 12.0, baseline),
                    &note,
                    p.text_dim,
                    list,
                );
            }
        }
    }
    let content = rows as f32 * POPUP_LIST_ROW;
    popup.list_max = (content - list.h).max(0.0);
    popup.scroll = popup.scroll.clamp(0.0, popup.list_max);

    // 「清除筛选」：该列有条件时放在面板底部。
    popup.clear = None;
    if filtered {
        let rect = Rect::new(
            panel.x + 8.0,
            panel.bottom() - POPUP_ROW - 6.0,
            panel.w - 16.0,
            POPUP_ROW,
        );
        let hot = !app.pointer_dragging() && rect.contains(mouse_x, mouse_y);
        if hot {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, grid);
        }
        let baseline = ui_baseline(app, rect, app.fonts.ui);
        frame.text(
            Font::ui(app.fonts.ui),
            (rect.x + 6.0, baseline),
            t!("preview-table-filter-clear"),
            p.accent,
            grid,
        );
        popup.clear = Some(rect);
    }

    app.preview.table_layout.popup = Some(popup);
}
