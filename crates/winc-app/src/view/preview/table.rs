//! 表格预览的绘制：xlsx 工作簿和 csv、tsv 显示成只读的表格。
//!
//! 表格的读取（xlsx 包、数字格式、单元格文字）在 `winc_preview::table`，这一层只负责排版、
//! 绘制和命中测试。列名和行号滚动时固定；单元格只显示第一行，放不下时截短，数字靠右；
//! 合并的单元格画成一格，选中的区域有底色和边框，单选一格时浮出卡片显示完整文字；
//! 多张工作表或表格被截断时，底部一栏列出各张工作表，超出宽度时可以横向滚动。

mod filter_popover;

use std::borrow::Cow;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use cpui_render::{Font, Frame, Rect};
use winc_editor::{DocumentId, TableDiffView};
use winc_i18n::t;
use winc_preview::table::diff::{CellChange, SheetStatus};
use winc_preview::table::{Area, Sheet, SortOrder, Table, column_name, parse_numeric};

use crate::app::App;
use crate::icons::{self, Direction};
use crate::layout::drawn_scroll;
use crate::theme::{DiffShade, Palette, RADIUS_ROW};
use crate::view::workspace::top_bar::TAB_FADE;
use crate::view::{ScrollArea, ellipsize, fade, fit, ui_baseline};

/// 单元格左右的留白（逻辑像素，取自调参）。
const PAD: f32 = 8.0;
/// 列宽的下限（逻辑像素）：文字窄的列也保持这个宽度，相邻列不至于挨在一起。
const COLUMN_MIN: f32 = 64.0;
/// 列宽的上限（逻辑像素）：更长的文字截短显示，完整内容由当前格的卡片显示。
const COLUMN_MAX: f32 = 320.0;
/// 定列宽时看前多少行（行）：再往下的行不影响列宽，打开大表时不必量遍所有单元格。
const MEASURED_ROWS: usize = 200;
/// 底部工作表一栏的高度（逻辑像素，取自调参）。
const BAR: f32 = 36.0;
/// 表格差异顶部信息条的高度（逻辑像素）：两侧版本标题与改动统计。
const DIFF_HEADER: f32 = 32.0;
/// 当前格卡片的最小宽度（逻辑像素，取自调参）；格子更宽时按格子的宽度。
const CARD_MIN_W: f32 = 280.0;
/// 当前格卡片的最大宽度（逻辑像素，取自调参）；更宽时靠换行把文字排成更多行。
const CARD_MAX_W: f32 = 480.0;
/// 当前格卡片的最大高度（逻辑像素，取自调参）；文字更多时在卡片中滚动。
const CARD_MAX_H: f32 = 320.0;
/// 不放在行首的字符：换行时留在上一行末尾，含常见的中英文标点和百分号。
const NO_LINE_START: &str = "，。、；：！？）」』》】〕,.;:!?)]}%";
/// 当前格卡片的内边距（逻辑像素，取自调参）。
const CARD_PAD: f32 = 12.0;
/// 卡片与格子、与表格边缘的间距（逻辑像素，取自调参）。
const CARD_GAP: f32 = 4.0;

/// 在 `area`（窗口坐标，逻辑像素）中绘制第 `index` 个文档读好的表格。
///
/// 文档没有读好的表格时不绘制。
///
/// # Panics
///
/// `index` 超出 `app.editor.documents` 的范围时 panic。
pub(in crate::view) fn draw(app: &mut App, frame: &mut Frame<'_>, index: usize, area: Rect) {
    let doc = &app.editor.documents[index];
    let Some(view) = doc.table.as_deref() else {
        return;
    };
    let diff = doc.table_diff.as_ref().map(Arc::clone);
    let (id, sheet_index, scroll) = (doc.id, view.sheet, view.scroll);
    let (selection, card_scroll, card_closed) =
        (view.selection, view.card_scroll, view.card_closed);
    let frozen = view.frozen;
    let diff_only = view.diff_only;
    let visible_rows = view.visible_rows.clone();
    let search_rows = view.search_rows.clone();
    let active_filter = view.active_filter().cloned();
    let Some(table) = view.table().map(Arc::clone) else {
        return;
    };
    let Some(sheet) = table.sheets.get(sheet_index) else {
        return;
    };
    let filtered = visible_rows.is_some() && !diff_only;
    // 查找条开着「只显示匹配的行」时，显示行先按查找过滤（行号是筛选排序后的显示行号）。
    let mapped = visible_rows.is_some() || search_rows.is_some();
    let display_rows = match (&search_rows, &visible_rows) {
        (Some(rows), _) => rows.len(),
        (None, Some(rows)) => rows.len(),
        _ => sheet.row_count(),
    };
    let base_row = |display: usize| {
        search_rows.as_ref().map_or(display, |rows| {
            rows.get(display).copied().unwrap_or(display)
        })
    };
    let sheet_row = |display: usize| {
        let base = base_row(display);
        visible_rows
            .as_ref()
            .map_or(base, |rows| rows.get(base).copied().unwrap_or(base))
    };
    // 没有行时没有可钉住的首行。
    // 只显示改动行时若原来的首行（表头）被隐藏，就不把第一行改动钉在顶部。
    let frozen = frozen && display_rows > 0 && (!diff_only || sheet_row(0) == 0);

    let palette = std::sync::Arc::clone(&app.palette);

    let p = &*palette;
    let layout = &mut app.preview.table_layout;
    layout.area = area;
    layout.diff_prev = Rect::default();
    layout.diff_next = Rect::default();
    layout.diff_only = Rect::default();
    frame.surface(area, p.editor_bg);
    let bar = (table.sheets.len() > 1 || sheet.truncated || filtered)
        .then(|| Rect::new(area.x, area.bottom() - BAR, area.w, BAR));
    let header_h = if diff.is_some() { DIFF_HEADER } else { 0.0 };
    if let Some(diff) = diff.as_deref() {
        let header = Rect::new(area.x, area.y, area.w, DIFF_HEADER);
        draw_diff_header(app, frame, header, diff);
    }
    let sheet_diff = diff.as_deref().and_then(|d| d.sheets.get(sheet_index));

    let head = selection.1;
    let grid = Rect::new(
        area.x,
        area.y + header_h,
        area.w,
        area.h - header_h - bar.map_or(0.0, |b| b.h),
    );

    let size = app.fonts.ui;
    let row_h = (size * 2.0).round();
    let numbers_w =
        frame.measure(Font::ui(size), &sheet.row_count().max(1).to_string()) + 2.0 * PAD;
    let numbers_w = numbers_w.max(40.0).round();
    let widths = column_widths(
        app,
        frame,
        (id, Arc::as_ptr(&table) as usize, sheet_index),
        sheet,
        sheet_index,
    );
    let mut edges = Vec::with_capacity(widths.len() + 1);
    edges.push(0.0);
    for w in &widths {
        edges.push(edges.last().copied().unwrap_or(0.0) + w);
    }

    let body = Rect::new(
        grid.x + numbers_w,
        grid.y + row_h,
        (grid.w - numbers_w).max(0.0),
        (grid.h - row_h).max(0.0),
    );
    let header = Rect::new(body.x, grid.y, body.w, row_h);
    let numbers = Rect::new(grid.x, body.y, numbers_w, body.h);
    // 滚动区：冻结首行时钉住的一行占掉顶部一行高。
    let scroll_clip = if frozen {
        Rect::new(body.x, body.y + row_h, body.w, (body.h - row_h).max(0.0))
    } else {
        body
    };
    let content = (
        edges.last().copied().unwrap_or(0.0),
        display_rows as f32 * row_h,
    );
    let tall = display_rows as f64 * f64::from(row_h);
    let max_scroll = (
        (content.0 - body.w).max(0.0),
        (tall - f64::from(body.h)).max(0.0),
    );
    let (sx, sy) = (
        scroll.0.clamp(0.0, max_scroll.0),
        scroll.1.clamp(0.0, max_scroll.1),
    );
    let layout = &mut app.preview.table_layout;
    layout.max_scroll = max_scroll;
    layout.body = body;
    layout.header = header;
    layout.numbers = numbers;
    layout.row_h = row_h;
    layout.size = (display_rows, sheet.columns);
    // 第 `row` 行上边缘的纵坐标（窗口坐标）：先用 `f64` 求出相对视口的位置，行数很多时不失精度。
    let drawn_sy = sy.round();
    let row_y = |row: usize| {
        if frozen && row == 0 {
            body.y
        } else {
            body.y + (row as f64 * f64::from(row_h) - drawn_sy) as f32
        }
    };
    // 区域在窗口中的矩形（逻辑像素）：左上角的横纵坐标由列边界和行号换算。列号超出表格时取
    // 最右的边界，区域的宽度为 0。
    let edge = |column: usize| edges.get(column).or(edges.last()).copied().unwrap_or(0.0);
    let area_rect = |a: &Area| {
        let x = body.x + edge(a.left) - sx;
        // 行数很多时纵坐标超出 `f32` 能精确表示的范围，先用 `f64` 求出相对视口的位置。
        let y = row_y(a.top);
        Rect::new(
            x,
            y,
            edge(a.right + 1) - edge(a.left),
            (a.bottom.saturating_sub(a.top) + 1) as f32 * row_h,
        )
    };

    // 可见的列：（列号，左边的横坐标，宽度）。
    let columns: Vec<(usize, f32, f32)> = widths
        .iter()
        .enumerate()
        .map(|(c, &w)| (c, body.x + edges[c] - sx, w))
        .skip_while(|&(_, x, w)| x + w <= body.x)
        .take_while(|&(_, x, _)| x < body.right())
        .collect();
    let (top, row) = (sy, f64::from(row_h));
    // 冻结首行时第 0 行钉在顶上（单独画），滚动的从第 1 行起。
    let first = match frozen {
        true => ((top / row).floor() as usize + 1).min(display_rows),
        false => (top / row).floor() as usize,
    };
    let last = (((top + f64::from(body.h)) / row).ceil() as usize).min(display_rows);
    let merge_first = if frozen { 0 } else { first };
    let visible = match (columns.first(), columns.last()) {
        (Some(l), Some(r)) if merge_first < last => Some(Area {
            top: merge_first,
            left: l.0,
            bottom: last - 1,
            right: r.0,
        }),
        _ => None,
    };
    let merges: Vec<Area> = if mapped {
        Vec::new()
    } else {
        visible.map_or_else(Vec::new, |v| {
            sheet
                .merges()
                .iter()
                .filter(|m| m.overlaps(&v))
                .copied()
                .collect()
        })
    };

    // 选中的区域：底色（当前格除外）先铺上，文字画在上面。
    let selected = if filtered {
        Area::spanning(selection.0, selection.1)
    } else {
        sheet.cover_merges(Area::spanning(selection.0, selection.1))
    };
    let current = if filtered {
        Area::spanning(head, head)
    } else {
        sheet
            .merge_at(head.0, head.1)
            .unwrap_or(Area::spanning(head, head))
    };
    let has_cells = sheet.columns > 0 && display_rows > 0;
    let clamp_area = |a: &Area| Area {
        bottom: a.bottom.min(display_rows.saturating_sub(1)),
        right: a.right.min(sheet.columns.saturating_sub(1)),
        ..*a
    };
    let selected = clamp_area(&selected);
    let current = clamp_area(&current);
    // 选中的区域与当前格的底色。冻结首行时行 0 钉在顶上，与滚动区按行分开画：这里只画滚动区，
    // 钉住的一行在下面钉住的条带里画。
    let paint = |frame: &mut Frame<'_>, area: &Area, color: cpui_render::Color, surface: bool| {
        let piece = |frame: &mut Frame<'_>, a: &Area, clip: Rect| {
            let rect = area_rect(a);
            if surface {
                frame.surface_clipped(rect, 0.0, color, clip);
            } else {
                frame.rect_clipped(rect, 0.0, color, clip);
            }
        };
        if !frozen {
            piece(frame, area, body);
        } else if area.top >= 1 && area.top <= area.bottom {
            piece(frame, area, scroll_clip);
        }
    };
    if has_cells && selected != current {
        paint(frame, &selected, p.selection, false);
        paint(frame, &current, p.editor_bg, true);
    }

    // 表格查找的命中：直接在有序切片上二分，零堆分配且不遗漏顶行滚出视口的合并单元格。
    let table_find = app.table_find_active() && app.preview.table_search.is_for(id);
    let find_color = |cell: (usize, usize)| {
        if !table_find {
            return None;
        }
        let search = &app.preview.table_search;
        let base = (sheet_index, base_row(cell.0), cell.1);
        search.matches().binary_search(&base).ok()?;
        Some(if search.current_match() == Some(base) {
            p.search_current
        } else {
            p.search_match
        })
    };

    // 单元格和格线；合并区域中的格之后整个画。冻结首行时滚动的内容裁剪在钉住的一行下面。
    for row in first..last {
        let y = row_y(row);
        let raw_row = sheet_row(row);
        if mapped && diff.is_none() && row == 0 {
            frame.rect_clipped(
                Rect::new(body.x, y, body.w, row_h),
                0.0,
                p.sidebar_bg.alpha(0.5),
                scroll_clip,
            );
        }
        for &(column, x, w) in &columns {
            let cell = Rect::new(x, y, w, row_h);
            // 表格差异的改动格铺上对应颜色的底色，左边一条深色竖线标出改动种类。
            if let Some(change) = sheet_diff.and_then(|diff| diff.cell(raw_row, column)) {
                let shade = change_shade(p, change.kind);
                frame.rect_clipped(cell, 0.0, shade.line, scroll_clip);
                frame.rect_clipped(
                    Rect::new(cell.x, cell.y, 2.0, cell.h),
                    0.0,
                    shade.mark,
                    scroll_clip,
                );
            }
            // 查找命中铺在文字下面，当前一处用更浓的底色。
            if let Some(color) = find_color((row, column)) {
                frame.rect_clipped(cell, 0.0, color, scroll_clip);
            }
            let text = sheet.cell(raw_row, column);
            if text.is_empty() || merges.iter().any(|m| m.contains(row, column)) {
                continue;
            }
            if let Some((from, to)) = app.table_text_cell_range(id, sheet_index, row, column, text)
            {
                draw_text_selection_highlight(app, frame, cell, text, from, to, scroll_clip);
            }
            draw_cell(app, frame, cell, text, cell.intersect(scroll_clip));
        }
        let line_color = if mapped && diff.is_none() && row == 0 {
            p.border
        } else {
            p.separator
        };
        frame.rect_clipped(
            Rect::new(body.x, y + row_h - 1.0, body.w, 1.0),
            0.0,
            line_color,
            scroll_clip,
        );
    }
    for &(_, x, w) in &columns {
        let below = (tall - sy).min(f64::from(body.h)) as f32;
        let line = Rect::new(x + w - 1.0, grid.y, 1.0, row_h + below);
        frame.rect_clipped(
            line,
            0.0,
            p.separator,
            Rect::new(body.x, grid.y, body.w, grid.h),
        );
    }
    // 合并区域：遮住内部的格线（在选区中的用选区的底色），文字放在整个区域中。伸进钉住行的
    // 合并区域在这里只画滚动区的一段，文字由钉住的那一遍画。
    for merge in &merges {
        if frozen && merge.top == 0 {
            if merge.bottom >= 1 {
                let part = Area { top: 1, ..*merge };
                let rect = area_rect(&part);
                let inner = Rect::new(rect.x, rect.y, rect.w - 1.0, rect.h - 1.0);
                let picked = selected != current && *merge != current && selected.overlaps(merge);
                if picked {
                    frame.rect_clipped(inner, 0.0, p.selection, scroll_clip);
                } else {
                    frame.surface_clipped(inner, 0.0, p.editor_bg, scroll_clip);
                }
            }
            continue;
        }
        let rect = area_rect(merge);
        let inner = Rect::new(rect.x, rect.y, rect.w - 1.0, rect.h - 1.0);
        let picked = selected != current && *merge != current && selected.overlaps(merge);
        if picked {
            frame.rect_clipped(inner, 0.0, p.selection, scroll_clip);
        } else {
            frame.surface_clipped(inner, 0.0, p.editor_bg, scroll_clip);
        }
        // 合并区域的文字在左上角那一格上，命中按这一格记。
        if let Some(color) = find_color((merge.top, merge.left)) {
            frame.rect_clipped(inner, 0.0, color, scroll_clip);
        }
        let text = sheet.cell(merge.top, merge.left);
        if !text.is_empty() {
            if let Some((from, to)) =
                app.table_text_cell_range(id, sheet_index, merge.top, merge.left, text)
            {
                draw_text_selection_highlight(app, frame, rect, text, from, to, scroll_clip);
            }
            draw_cell(app, frame, rect, text, rect.intersect(scroll_clip));
        }
    }

    // 冻结的首行：钉在滚动区上面。先铺冻结行的底色遮住滚到下面的内容，再画选区底色、格线、
    // 合并区域和单元格。
    if frozen {
        let strip = Rect::new(body.x, body.y, body.w, row_h);
        frame.rect_clipped(strip, 0.0, p.frozen_row, body);
        if has_cells && selected != current && selected.top == 0 {
            let row0 = Area {
                bottom: 0,
                ..selected
            };
            frame.rect_clipped(area_rect(&row0), 0.0, p.selection, strip);
            if current.top == 0 {
                let cur = Area {
                    bottom: 0,
                    ..current
                };
                frame.surface_clipped(area_rect(&cur), 0.0, p.frozen_row, strip);
            }
        }
        for &(column, x, w) in &columns {
            let cell = Rect::new(x, strip.y, w, row_h);
            if let Some(change) = sheet_diff.and_then(|diff| diff.cell(sheet_row(0), column)) {
                let shade = change_shade(p, change.kind);
                frame.rect_clipped(cell, 0.0, shade.line, strip);
                frame.rect_clipped(
                    Rect::new(cell.x, cell.y, 2.0, cell.h),
                    0.0,
                    shade.mark,
                    strip,
                );
            }
            if let Some(color) = find_color((0, column)) {
                frame.rect_clipped(cell, 0.0, color, strip);
            }
            let text = sheet.cell(sheet_row(0), column);
            if text.is_empty() || merges.iter().any(|m| m.contains(0, column)) {
                continue;
            }
            if let Some((from, to)) = app.table_text_cell_range(id, sheet_index, 0, column, text) {
                draw_text_selection_highlight(app, frame, cell, text, from, to, strip);
            }
            draw_cell(app, frame, cell, text, cell.intersect(strip));
        }
        for merge in &merges {
            if merge.top != 0 {
                continue;
            }
            let rect = area_rect(&Area {
                bottom: 0,
                ..*merge
            });
            let inner = Rect::new(rect.x, rect.y, rect.w - 1.0, rect.h - 1.0);
            let picked = selected != current && *merge != current && selected.overlaps(merge);
            if picked {
                frame.rect_clipped(inner, 0.0, p.selection, strip);
            } else {
                frame.surface_clipped(inner, 0.0, p.frozen_row, strip);
            }
            if let Some(color) = find_color((0, merge.left)) {
                frame.rect_clipped(inner, 0.0, color, strip);
            }
            let text = sheet.cell(sheet_row(0), merge.left);
            if !text.is_empty() {
                if let Some((from, to)) =
                    app.table_text_cell_range(id, sheet_index, 0, merge.left, text)
                {
                    draw_text_selection_highlight(app, frame, rect, text, from, to, strip);
                }
                draw_cell(app, frame, rect, text, rect.intersect(strip));
            }
        }
        for &(_, x, w) in &columns {
            frame.rect_clipped(
                Rect::new(x + w - 1.0, strip.y, 1.0, row_h),
                0.0,
                p.separator,
                strip,
            );
        }
        frame.rect_clipped(
            Rect::new(strip.x, strip.y + row_h - 1.0, strip.w, 1.0),
            0.0,
            p.separator,
            strip,
        );
    }

    // 选中的区域外面一圈边框：冻结首行时分钉住的行和滚动区两段画。
    if has_cells {
        let draw_border = |frame: &mut Frame<'_>, rect: Rect, clip: Rect| {
            let edge = 2.0;
            for side in [
                Rect::new(rect.x - 1.0, rect.y - 1.0, rect.w + 1.0, edge),
                Rect::new(rect.x - 1.0, rect.bottom() - 1.0, rect.w + 1.0, edge),
                Rect::new(rect.x - 1.0, rect.y - 1.0, edge, rect.h + 1.0),
                Rect::new(rect.right() - 1.0, rect.y - 1.0, edge, rect.h + 2.0),
            ] {
                frame.rect_clipped(side, 0.0, p.accent, clip);
            }
        };
        if !frozen {
            draw_border(frame, area_rect(&selected), body);
        } else {
            if selected.top == 0 {
                let strip = Rect::new(body.x, body.y, body.w, row_h);
                let rect = area_rect(&Area {
                    bottom: 0,
                    ..selected
                });
                draw_border(frame, rect, strip);
            }
            if selected.bottom >= 1 {
                let rest = Area {
                    top: selected.top.max(1),
                    ..selected
                };
                draw_border(frame, area_rect(&rest), scroll_clip);
            }
        }
    }

    // 列名一行和行号一列：底色遮住滚到下面的单元格，选中的列、行加底色。
    let (mx, my) = app.mouse_position();
    let open_filter_col = app
        .preview
        .table_layout
        .filter_popover
        .as_ref()
        .filter(|pop| pop.doc == id && pop.sheet == sheet_index)
        .map(|pop| pop.column);
    let can_filter = diff.is_none() && sheet.row_count() > 1;
    let mut header_filters = Vec::new();
    let mut popover_anchor = None;

    let popover_blocks_hover = app
        .preview
        .table_layout
        .filter_popover
        .as_ref()
        .is_some_and(|pop| pop.doc == id && pop.sheet == sheet_index && pop.rect.contains(mx, my));

    frame.surface(header, p.sidebar_bg);
    for &(column, x, w) in &columns {
        let cell = Rect::new(x, grid.y, w, row_h);
        let picked = (selected.left..=selected.right).contains(&column);
        let sort = active_filter.as_ref().and_then(|f| f.column_sort(column));
        let col_filtered = active_filter
            .as_ref()
            .is_some_and(|f| f.is_column_filtered(column));
        let is_open = open_filter_col == Some(column);
        let hovered = !popover_blocks_hover && cell.intersect(header).contains(mx, my);
        let show_trigger =
            can_filter && w >= 32.0 && (is_open || hovered || sort.is_some() || col_filtered);
        // 有筛选/排序图标时列名在左侧余下宽度内居中，避免与图标拥挤。
        let label_pad = if show_trigger { 18.0 } else { 0.0 };
        draw_label(
            app,
            frame,
            cell,
            header,
            &column_name(column),
            picked,
            true,
            false,
            label_pad,
        );
        if can_filter && w >= 32.0 {
            let btn_w = 18.0_f32.min(w - 4.0);
            let trigger = Rect::new(cell.right() - btn_w - 3.0, cell.y + 4.0, btn_w, row_h - 8.0);
            let visible_trigger = trigger.intersect(header);
            if visible_trigger.w > 0.0 {
                header_filters.push((column, visible_trigger));
                if show_trigger {
                    if is_open || (!popover_blocks_hover && visible_trigger.contains(mx, my)) {
                        frame.rect_clipped(trigger, [RADIUS_ROW; 4], p.hover, header);
                    }
                    let center = (trigger.x + trigger.w / 2.0, trigger.y + trigger.h / 2.0);
                    match (sort, col_filtered) {
                        (Some(order), _) => {
                            let dir = match order {
                                SortOrder::Ascending => Direction::Up,
                                SortOrder::Descending => Direction::Down,
                            };
                            icons::chevron(frame, center, 7.0, dir, p.accent, header);
                            if col_filtered {
                                let dot =
                                    Rect::new(trigger.right() - 4.5, trigger.y + 2.5, 3.5, 3.5);
                                frame.rect_clipped(dot, 1.75, p.accent, header);
                            }
                        }
                        (None, true) => {
                            filter_popover::draw_funnel(frame, center, p.accent, header);
                        }
                        (None, false) => {
                            let color = if is_open { p.accent } else { p.text_muted };
                            icons::chevron(frame, center, 6.5, Direction::Down, color, header);
                        }
                    }
                }
            }
            if open_filter_col == Some(column) {
                popover_anchor = Some(cell);
            }
        }
    }
    let has_col_filter = active_filter
        .as_ref()
        .is_some_and(|f| f.columns.values().any(|c| c.is_active()));
    frame.surface(numbers, p.sidebar_bg);
    let numbers_clip = if frozen {
        Rect::new(grid.x, body.y + row_h, numbers_w, (body.h - row_h).max(0.0))
    } else {
        numbers
    };
    for row in first..last {
        let y = row_y(row);
        let cell = Rect::new(grid.x, y, numbers_w, row_h);
        let picked = (selected.top..=selected.bottom).contains(&row);
        let raw_row = sheet_row(row);
        let accent = has_col_filter && row > 0;
        draw_label(
            app,
            frame,
            cell,
            numbers_clip,
            &(raw_row + 1).to_string(),
            picked,
            false,
            accent,
            0.0,
        );
    }
    if frozen {
        let strip = Rect::new(grid.x, body.y, numbers_w, row_h);
        let picked = (selected.top..=selected.bottom).contains(&0);
        let raw_row = sheet_row(0);
        draw_label(
            app,
            frame,
            strip,
            strip,
            &(raw_row + 1).to_string(),
            picked,
            false,
            false,
            0.0,
        );
    }
    let corner = Rect::new(grid.x, grid.y, numbers_w, row_h);
    frame.surface(corner, p.sidebar_bg);
    let mut freeze_button = Rect::default();
    if has_cells {
        let button = Rect::new(
            corner.x + (corner.w - 16.0) / 2.0,
            corner.y + (corner.h - 16.0) / 2.0,
            16.0,
            16.0,
        );
        freeze_button = button;
        let hovered = button.contains(mx, my);
        if hovered {
            frame.rect_clipped(button, [RADIUS_ROW; 4], p.hover, corner);
        }
        let color = if frozen {
            p.accent
        } else if hovered {
            p.text
        } else {
            p.text_muted
        };
        icons::pin(
            frame,
            (button.x + button.w / 2.0, button.y + button.h / 2.0),
            color,
            corner,
        );
    }
    frame.rect(Rect::new(grid.x, body.y - 1.0, grid.w, 1.0), p.border);
    frame.rect(Rect::new(body.x - 1.0, grid.y, 1.0, grid.h), p.border);

    if sheet.columns == 0 || (diff_only && display_rows == 0) {
        let message = if sheet.columns == 0 {
            t!("preview-table-empty")
        } else {
            t!("editor-diff-identical")
        };
        let text_w = frame.measure(Font::ui(size), message);
        let row = Rect::new(body.x, body.y + 24.0, body.w, row_h);
        let left = (body.x + (body.w - text_w) / 2.0).round();
        let baseline = ui_baseline(app, row, size);
        frame.text(Font::ui(size), (left, baseline), message, p.text_dim, body);
    }

    // 当前格的卡片：只选了一格（或一个合并区域）时浮在格子旁边；改动格总是显示新旧值，
    // 其余格子文字没有显示全时显示完整文字。拖着选的时候、按 Esc 收起以后不显示。
    app.preview.table_layout.card = Rect::default();
    app.preview.table_layout.card_text = None;
    let text = if has_cells {
        sheet.cell(sheet_row(current.top), current.left)
    } else {
        ""
    };
    let change = if has_cells {
        sheet_diff.and_then(|diff| diff.cell(sheet_row(current.top), current.left))
    } else {
        None
    };
    let detail = change.map(|change| match change.kind {
        CellChange::Modified => format!(
            "{}\n{}",
            t!("preview-table-diff-old", value = change.old.as_str()),
            t!("preview-table-diff-new", value = change.new.as_str())
        ),
        CellChange::Added => t!("preview-table-diff-cell-added", value = change.new.as_str()),
        CellChange::Removed => t!("preview-table-diff-cell-removed", value = change.old.as_str()),
    });
    let cell = area_rect(&current);
    let show_card = has_cells
        && selected == current
        && !card_closed
        && open_filter_col.is_none()
        && !app.table_dragging()
        && cell.intersect(body).w > 0.0
        && cell.intersect(body).h > 0.0
        && match &detail {
            Some(_) => true,
            None => !text.is_empty() && cut_off(frame, text, size, cell),
        };
    if show_card {
        let key = (
            Arc::as_ptr(&table) as usize,
            sheet_index,
            (sheet_row(current.top), current.left),
        );
        draw_cell_card(
            app,
            frame,
            (body, cell),
            (id, key),
            (current.top, current.left),
            detail.as_deref().unwrap_or(text),
            card_scroll,
        );
    } else {
        app.clear_table_card_selection();
    }

    let content = (body.w + max_scroll.0, body.h + max_scroll.1 as f32);
    let area_scroll = ScrollArea::Table;
    crate::view::draw_scrollbar(app, frame, area_scroll, id.0, body, sy as f32, content.1);
    let thumb = crate::layout::hscrollbar_thumb(body, sx, content.0);
    let area_hscroll = ScrollArea::TableHorizontal;
    let look = app.scrollbar_look(area_hscroll, id.0, sx, thumb.map(|_| body));
    if let Some(thumb) = thumb {
        crate::view::draw_thumb(frame, &app.palette, thumb, look);
    }

    let layout = &mut app.preview.table_layout;
    layout.edges = edges;
    layout.header_filters = header_filters;
    layout.clear_filters_btn = Rect::default();
    layout.freeze_button = freeze_button;
    layout.frozen = frozen;
    layout.sheets.clear();
    (layout.bar, layout.bar_max) = (Rect::default(), 0.0);
    if let Some(bar) = bar {
        let filter_counts = filtered.then(|| {
            (
                display_rows.saturating_sub(1),
                sheet.row_count().saturating_sub(1),
            )
        });
        draw_bar(app, frame, bar, index, &table, filter_counts);
    }

    if let Some(anchor) = popover_anchor {
        filter_popover::draw(app, frame, area, anchor, active_filter.as_ref());
    } else if open_filter_col.is_some() {
        app.preview.table_layout.filter_popover = None;
    }
}

/// 返回一种改动使用的颜色。
fn change_shade(p: &Palette, kind: CellChange) -> DiffShade {
    match kind {
        CellChange::Added => p.diff_added,
        CellChange::Modified => p.diff_modified,
        CellChange::Removed => p.diff_deleted,
    }
}

/// 绘制表格差异顶部的信息条：左侧是旧、新两个版本的标题，右侧依次是改动统计、只显示改动开关、
/// 上一处与下一处按钮及位置。
fn draw_diff_header(app: &mut App, frame: &mut Frame<'_>, bar: Rect, diff: &TableDiffView) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let size = app.fonts.ui_small;
    frame.surface(bar, p.sidebar_bg);
    frame.rect(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), p.separator);
    let baseline = ui_baseline(app, bar, size);
    let (mx, my) = app.mouse_position();
    let (current, total) = app.table_diff_navigation();
    let only = app.table_diff_only();
    let enabled = !diff.spots.is_empty();
    // 只有一处改动时也允许点击箭头定位到那一处（例如选区被点到别处后）。
    let nav_enabled = total > 0;
    const BUTTON: f32 = 24.0;
    const CHIP: f32 = 8.0;
    const GAP: f32 = 12.0;
    let y = bar.y + (bar.h - BUTTON) / 2.0;

    // 最右端：上一处、位置、下一处。
    let mut right = bar.right() - 12.0;
    let next_rect = Rect::new(right - BUTTON, y, BUTTON, BUTTON);
    right = next_rect.x - 4.0;
    let counter = format!("{current} / {total}");
    let counter_text_w = frame.measure(Font::ui(size), &counter);
    let counter_w = counter_text_w.max(34.0).ceil();
    let counter_rect = Rect::new(right - counter_w, bar.y, counter_w, bar.h);
    frame.text(
        Font::ui(size),
        (
            counter_rect.x + (counter_w - counter_text_w) / 2.0,
            baseline,
        ),
        &counter,
        if enabled && current > 0 { p.text } else { p.text_dim },
        bar,
    );
    right = counter_rect.x - 4.0;
    let prev_rect = Rect::new(right - BUTTON, y, BUTTON, BUTTON);
    for (rect, direction) in [
        (prev_rect, Direction::Up),
        (next_rect, Direction::Down),
    ] {
        let hovered = nav_enabled && rect.contains(mx, my);
        if hovered {
            frame.rect_clipped(rect, [RADIUS_ROW; 4], p.hover, bar);
        }
        let color = if !nav_enabled {
            p.text_dim
        } else if hovered {
            p.text
        } else {
            p.text_muted
        };
        icons::chevron(
            frame,
            (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
            8.0,
            direction,
            color,
            rect,
        );
    }
    right = prev_rect.x - 16.0;

    // 改动统计。
    let legend_left = if diff.changes() == 0 {
        let label = t!("editor-diff-identical");
        let w = frame.measure(Font::ui(size), label);
        let x = (right - w).max(bar.x + 12.0);
        frame.text(Font::ui(size), (x, baseline), label, p.text_muted, bar);
        x
    } else {
        let items: [(String, cpui_render::Color); 3] = [
            (
                t!("preview-table-diff-added", count = diff.added),
                p.diff_added.mark,
            ),
            (
                t!("preview-table-diff-modified", count = diff.modified),
                p.diff_modified.mark,
            ),
            (
                t!("preview-table-diff-removed", count = diff.removed),
                p.diff_deleted.mark,
            ),
        ];
        let total: f32 = (items.iter().enumerate())
            .map(|(i, (label, _))| {
                frame.measure(Font::ui(size), label) + CHIP + 5.0 + if i > 0 { GAP } else { 0.0 }
            })
            .sum();
        let mut x = (right - total).max(bar.x + 12.0);
        let left = x;
        let chip_y = bar.y + (bar.h - CHIP) / 2.0;
        for (i, (label, color)) in items.iter().enumerate() {
            if i > 0 {
                x += GAP;
            }
            frame.rect(Rect::new(x, chip_y, CHIP, CHIP), *color);
            x += CHIP + 5.0;
            let w = frame.measure(Font::ui(size), label);
            frame.text(Font::ui(size), (x, baseline), label, p.text_muted, bar);
            x += w;
        }
        left
    };
    right = legend_left - 16.0;

    // 「仅显示改动」开关。
    let only_label = t!("preview-table-diff-only");
    let only_text_w = frame.measure(Font::ui(size), only_label);
    let only_w = only_text_w + 16.0;
    let only_h = 22.0;
    let only_rect = Rect::new(
        (right - only_w).max(bar.x + 12.0),
        bar.y + (bar.h - only_h) / 2.0,
        only_w,
        only_h,
    );
    let hovered = enabled && only_rect.contains(mx, my);
    if enabled && only {
        frame.rect_clipped(only_rect, [RADIUS_ROW; 4], p.selected, bar);
    } else if hovered {
        frame.rect_clipped(only_rect, [RADIUS_ROW; 4], p.hover, bar);
    }
    let color = if !enabled {
        p.text_dim
    } else if only {
        p.accent
    } else if hovered {
        p.text
    } else {
        p.text_muted
    };
    let only_baseline = ui_baseline(app, only_rect, size);
    frame.text(
        Font::ui(size),
        (
            only_rect.x + (only_rect.w - only_text_w) / 2.0,
            only_baseline,
        ),
        only_label,
        color,
        only_rect,
    );
    let layout = &mut app.preview.table_layout;
    layout.diff_prev = if nav_enabled { prev_rect } else { Rect::default() };
    layout.diff_next = if nav_enabled { next_rect } else { Rect::default() };
    layout.diff_only = if enabled { only_rect } else { Rect::default() };

    let clip = Rect::new(
        bar.x + 12.0,
        bar.y,
        (only_rect.x - 12.0 - (bar.x + 12.0)).max(0.0),
        bar.h,
    );
    if clip.w <= 0.0 {
        return;
    }
    let arrow = "→";
    let arrow_w = frame.measure(Font::ui(size), arrow);
    let room = (clip.w - arrow_w - 16.0).max(0.0);
    let old_measured = frame.measure(Font::ui(size), &diff.old_title);
    let new_measured = frame.measure(Font::ui(size), &diff.new_title);
    let (old_room, new_room) = if old_measured + new_measured <= room {
        (old_measured, new_measured)
    } else {
        let old_share = (room * 0.45).floor().min(old_measured);
        (old_share, (room - old_share).max(0.0))
    };
    let old_text = ellipsize(frame, &diff.old_title, size, old_room);
    let old_end = frame.text(Font::ui(size), (clip.x, baseline), &old_text, p.text_muted, clip);
    let arrow_end = frame.text(Font::ui(size), (old_end + 8.0, baseline), arrow, p.text_dim, clip);
    let new_text = ellipsize(frame, &diff.new_title, size, new_room);
    frame.text(
        Font::ui(size),
        (arrow_end + 8.0, baseline),
        &new_text,
        p.text,
        clip,
    );
}

/// 绘制列名或行号的一格：`picked` 时加底色；`centered` 时居中（列名），否则靠右（行号）。
#[allow(clippy::too_many_arguments)]
fn draw_label(
    app: &App,
    frame: &mut Frame<'_>,
    cell: Rect,
    clip: Rect,
    label: &str,
    picked: bool,
    centered: bool,
    accent: bool,
    right_reserve: f32,
) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let clip = cell.intersect(clip);
    if picked {
        frame.rect_clipped(cell, 0.0, p.selected, clip);
    }
    let text_w = frame.measure(Font::ui(size), label);
    let left = if centered {
        let avail = (cell.w - right_reserve).max(text_w);
        (cell.x + (avail - text_w) / 2.0).round()
    } else {
        cell.right() - PAD - text_w
    };
    let baseline = ui_baseline(app, cell, size);
    let color = if accent {
        p.accent
    } else if picked {
        p.text
    } else {
        p.text_muted
    };
    frame.text(Font::ui(size), (left, baseline), label, color, clip);
    if centered {
        let line = Rect::new(cell.right() - 1.0, cell.y, 1.0, cell.h);
        frame.rect_clipped(line, 0.0, p.border, clip);
    }
}

/// 绘制当前格的卡片，显示单元格 `cell` 中完整的文字 `text`。
///
/// 卡片浮在 `cell` 下方，下方放不下时在上方，浮在表格上、不挤动表格；文字按卡片宽度换行，
/// 高过 [`CARD_MAX_H`] 时在卡片中按 `scroll` 滚动。第四个参数是（文档，（表格的 `Arc` 指针
/// 地址，工作表序号，单元格））：同一格、同一宽度下换行的结果缓存起来，不必每帧重新量文字。
fn draw_cell_card(
    app: &mut App,
    frame: &mut Frame<'_>,
    (body, cell): (Rect, Rect),
    (id, (table, sheet, at)): (DocumentId, (usize, usize, (usize, usize))),
    card_cell: (usize, usize),
    text: &str,
    scroll: f32,
) {
    let p = &*app.palette;
    let size = app.fonts.ui;
    let line_h = (size * 1.5).round();
    let room = body.inset(CARD_GAP, CARD_GAP);
    let w = cell.w.clamp(CARD_MIN_W, CARD_MAX_W).min(room.w);
    if w <= 2.0 * CARD_PAD || room.h <= 0.0 {
        return;
    }
    let key = (id, table, sheet, at, w.to_bits(), size.to_bits());
    let lines = match app.preview.table_layout.card_lines.take() {
        Some((cached, lines)) if cached == key => lines,
        _ => wrap(frame, text, size, w - 2.0 * CARD_PAD),
    };
    let content = lines.len() as f32 * line_h;
    let max_h = CARD_MAX_H.min(room.h * 0.6).max(line_h + 2.0 * CARD_PAD);
    let h = (content + 2.0 * CARD_PAD).min(max_h).round();
    let x = cell.x.min(room.right() - w).max(room.x);
    let below = cell.bottom() + CARD_GAP;
    let above = cell.y - CARD_GAP - h;
    let y = if below + h <= room.bottom() {
        below
    } else if above >= room.y {
        above
    } else {
        (room.bottom() - h).max(room.y)
    };
    let card = Rect::new(x.round(), y.round(), w.round(), h);
    let max_scroll = (content - (h - 2.0 * CARD_PAD)).max(0.0);
    let scroll = scroll.clamp(0.0, max_scroll);
    app.preview.table_layout.card = card;
    app.preview.table_layout.card_max = max_scroll;

    crate::view::draw_floating_bar(frame, p, card, body);
    let clip = card.inset(1.0, CARD_PAD - 4.0).intersect(body);
    // 卡片里拖选的文字：选中片段的底色画在文字下面。
    for (index, from, to) in app.table_card_line_ranges_for(&lines, card_cell) {
        let Some(line) = lines.get(index) else {
            continue;
        };
        let top = card.y + CARD_PAD + index as f32 * line_h - drawn_scroll(scroll);
        if top + line_h < card.y || top > card.bottom() {
            continue;
        }
        let prefix = |count: usize| -> String { line.chars().take(count).collect() };
        let x1 = card.x + CARD_PAD + frame.measure(Font::ui(size), &prefix(from));
        let x2 = card.x + CARD_PAD + frame.measure(Font::ui(size), &prefix(to));
        if x2 > x1 {
            frame.rect_clipped(Rect::new(x1, top, x2 - x1, line_h), 2.0, p.selection, clip);
        }
    }
    for (i, line) in lines.iter().enumerate() {
        let top = card.y + CARD_PAD + i as f32 * line_h - drawn_scroll(scroll);
        if top + line_h < card.y || top > card.bottom() {
            continue;
        }
        let row = Rect::new(card.x + CARD_PAD, top, w - 2.0 * CARD_PAD, line_h);
        let baseline = ui_baseline(app, row, size);
        frame.text(Font::ui(size), (row.x, baseline), line, p.text, clip);
    }
    // 文字比卡片高时，右边一条细的滑块表示还能滚动、滚动到的位置。
    if max_scroll > 0.0 {
        let track = card.inset(3.0, 6.0);
        let thumb_h = (track.h * (h - 2.0 * CARD_PAD) / content).max(16.0);
        let y = track.y + (track.h - thumb_h) * scroll / max_scroll;
        let thumb = Rect::new(track.right() - 3.0, y, 3.0, thumb_h);
        frame.rect_clipped(thumb, 1.5, p.scrollbar, card);
    }
    app.preview.table_layout.card_text = Some(crate::app::preview::tables::CardText {
        lines: lines.clone(),
        origin: (card.x + CARD_PAD, card.y + CARD_PAD),
        line_h,
        scroll,
    });
    app.preview.table_layout.card_lines = Some((key, lines));
}

/// 单元格 `cell` 中的文字 `text` 是否没有显示全：有多行，或者第一行放不下。
fn cut_off(frame: &mut Frame<'_>, text: &str, size: f32, cell: Rect) -> bool {
    let (_, over, more) = visible(frame, text, size, cell.w - 2.0 * PAD);
    over || more
}

/// 返回单元格文字的第一行中显示得到的部分。
///
/// 返回（这部分文字，是否超过了 `room`，换行之后是否还有文字）。逐个字素量到总宽超过 `room`
/// 或遇到换行为止，超过时返回的部分包含越界的那个字素。只量开头，单元格的文字再长，每帧的
/// 开销也只和格子的宽度有关。
fn visible<'a>(
    frame: &mut Frame<'_>,
    text: &'a str,
    size: f32,
    room: f32,
) -> (&'a str, bool, bool) {
    let mut width = 0.0;
    for (i, g) in text.grapheme_indices(true) {
        if g.ends_with('\n') {
            let more = !text[i..].trim_start().is_empty();
            return (&text[..i], false, more);
        }
        width += frame.measure(Font::ui(size), g);
        if width > room {
            return (&text[..i + g.len()], true, false);
        }
    }
    (text, false, false)
}

/// 把 `text` 按宽度 `max`（逻辑像素）换成多行。
///
/// 先按原有的换行分段，段内在放不下的地方断开：有空格时在最后一个空格处断，没有空格（如中文）
/// 时在字与字之间断。逗号、句号、右括号这类不放在行首的标点留在上一行末尾，允许稍微超出宽度。
fn wrap(frame: &mut Frame<'_>, text: &str, size: f32, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
        let mut line = String::new();
        let mut width = 0.0;
        for c in paragraph.chars() {
            let w = frame.measure(Font::ui(size), c.encode_utf8(&mut [0; 4]));
            if width + w > max && !line.is_empty() && !NO_LINE_START.contains(c) {
                let rest = match line.rfind(' ') {
                    Some(at) if at > 0 && !c.is_whitespace() => line.split_off(at + 1),
                    _ => String::new(),
                };
                lines.push(std::mem::replace(&mut line, rest));
                width = frame.measure(Font::ui(size), &line);
                // 断在空格处时，空格不留到下一行的开头。
                if c == ' ' {
                    continue;
                }
            }
            line.push(c);
            width += w;
        }
        lines.push(line);
    }
    lines
}

/// 在单元格文字下面画出选中的字符片段 `from..to`（从 0 起的字符下标）。
///
/// 与 [`draw_cell`] 一样只取第一行、数字靠右；超出格宽的部分裁掉。
fn draw_text_selection_highlight(
    app: &App,
    frame: &mut Frame<'_>,
    cell: Rect,
    text: &str,
    from: usize,
    to: usize,
    clip: Rect,
) {
    let p = &*app.palette;
    let size = app.fonts.ui;
    let room = cell.w - 2.0 * PAD;
    if room <= 0.0 || from >= to {
        return;
    }
    let line = text.split('\n').next().unwrap_or(text);
    let line = line.trim_end_matches('\r');
    let chars: Vec<char> = line.chars().collect();
    let (from, to) = (from.min(chars.len()), to.min(chars.len()));
    if from >= to {
        return;
    }
    let prefix = |count: usize| -> String { chars[..count].iter().collect() };
    let line_w = frame.measure(Font::ui(size), line);
    let numeric = parse_numeric(line).is_some();
    let left = if numeric && line_w <= room {
        cell.right() - PAD - line_w
    } else {
        cell.x + PAD
    };
    let total = line_w.min(room);
    let x1 = left + frame.measure(Font::ui(size), &prefix(from)).min(total);
    let x2 = left + frame.measure(Font::ui(size), &prefix(to)).min(total);
    if x2 > x1 {
        let rect = Rect::new(x1, cell.y + 2.0, x2 - x1, (cell.h - 4.0).max(0.0));
        frame.rect_clipped(rect, 2.0, p.selection, clip);
    }
}

/// 绘制一个单元格的文字：只取第一行，放不下时截短；看起来是数字的靠右。
fn draw_cell(app: &App, frame: &mut Frame<'_>, cell: Rect, text: &str, clip: Rect) {
    let size = app.fonts.ui;
    let room = cell.w - 2.0 * PAD;
    if room <= 0.0 {
        return;
    }
    let (first, over, more) = visible(frame, text, size, room);
    let shown = if over || more {
        Cow::Owned(format!("{first}…"))
    } else {
        Cow::Borrowed(first)
    };
    let fitted = fit(frame, &shown, size, room, false);
    let baseline = ui_baseline(app, cell, size);
    let left = if !over && parse_numeric(first).is_some() {
        cell.right() - PAD - frame.measure(Font::ui(size), &fitted)
    } else {
        cell.x + PAD
    };
    frame.text(
        Font::ui(size),
        (left, baseline),
        &fitted,
        app.palette.text,
        clip,
    );
}

/// 绘制第 `index` 个文档底部的一栏：左边各张工作表的标签（当前的一张有底色），右边说明表格
/// 是否被截断。标签超出宽度时横向滚动，滚出的一侧渐隐。
fn draw_bar(
    app: &mut App,
    frame: &mut Frame<'_>,
    bar: Rect,
    index: usize,
    table: &Table,
    filter_counts: Option<(usize, usize)>,
) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let (mx, my) = app.mouse_position();
    frame.surface(bar, p.sidebar_bg);
    frame.rect(Rect::new(bar.x, bar.y, bar.w, 1.0), p.border);
    let diff = app.editor.documents[index].table_diff.clone();
    let Some(view) = app.editor.documents[index].table.as_deref() else {
        return;
    };
    let (current, mut bar_scroll, revealed) = (view.sheet, view.bar_scroll, view.bar_revealed);

    let mut right = bar.right() - 12.0;
    let mut clear_btn = Rect::default();
    if let Some((shown, total)) = filter_counts {
        let clear_label = t!("preview-table-filter-clear-all");
        let clear_w = frame.measure(Font::ui(size), clear_label) + 14.0;
        let btn = Rect::new(right - clear_w, bar.y + 6.0, clear_w, bar.h - 12.0);
        if btn.contains(mx, my) {
            frame.rect_clipped(btn, [RADIUS_ROW; 4], p.hover, bar);
        }
        let baseline = ui_baseline(app, btn, size);
        frame.text(
            Font::ui(size),
            (btn.x + 7.0, baseline),
            clear_label,
            p.accent,
            bar,
        );
        clear_btn = btn;
        right = btn.x - 10.0;

        let summary = t!("preview-table-filter-summary", shown = shown, total = total);
        let sw = frame.measure(Font::ui(size), &summary);
        right -= sw;
        let baseline = ui_baseline(app, bar, size);
        frame.text(
            Font::ui(size),
            (right, baseline),
            &summary,
            p.text_muted,
            bar,
        );
        right -= 16.0;
    }
    if table.sheets.get(current).is_some_and(|s| s.truncated) {
        let note = t!("preview-table-truncated");
        let w = frame.measure(Font::ui(size), note);
        right -= w;
        let baseline = ui_baseline(app, bar, size);
        frame.text(Font::ui(size), (right, baseline), note, p.text_dim, bar);
        right -= 16.0;
    }
    let strip = Rect::new(bar.x + 8.0, bar.y, (right - bar.x - 8.0).max(0.0), bar.h);

    // 仅有多张工作表时绘制工作表标签；单表（如 CSV/TSV）只展示右侧的筛选摘要或截断提示。
    if table.sheets.len() <= 1 {
        let layout = &mut app.preview.table_layout;
        layout.sheets.clear();
        layout.bar = Rect::default();
        layout.bar_max = 0.0;
        layout.clear_filters_btn = clear_btn;
        return;
    }

    // 各标签的名字、宽度和相对第一个标签的偏移。
    let names: Vec<(String, f32)> = (table.sheets.iter().enumerate())
        .map(|(i, sheet)| {
            let base = if sheet.name.is_empty() {
                t!("preview-table-sheet", number = i + 1)
            } else {
                sheet.name.clone()
            };
            let label = match diff.as_deref().and_then(|d| d.sheets.get(i)) {
                Some(meta) if meta.changes() > 0 => {
                    t!("preview-table-diff-sheet", name = base, count = meta.changes())
                }
                _ => base,
            };
            let name = fit(frame, &label, size, 200.0, false).into_owned();
            let w = frame.measure(Font::ui(size), &name) + 2.0 * 10.0;
            (name, w)
        })
        .collect();
    let offsets: Vec<f32> = (names.iter())
        .scan(0.0, |x, (_, w)| {
            let left = *x;
            *x += w + 4.0;
            Some(left)
        })
        .collect();
    let content = offsets
        .last()
        .zip(names.last())
        .map_or(0.0, |(x, (_, w))| x + w);
    let max = (content - strip.w).max(0.0);

    // 当前的标签滚入可见范围，两侧留出渐隐的宽度。
    if !revealed && let (Some(&start), Some((_, w))) = (offsets.get(current), names.get(current)) {
        let margin = if max > 0.0 { TAB_FADE } else { 0.0 };
        if start - margin < bar_scroll {
            bar_scroll = start - margin;
        } else if start + w + margin > bar_scroll + strip.w {
            bar_scroll = start + w + margin - strip.w;
        }
    }
    let bar_scroll = bar_scroll.clamp(0.0, max);
    if let Some(view) = app.editor.documents[index].table.as_deref_mut() {
        (view.bar_scroll, view.bar_revealed) = (bar_scroll, true);
    }
    // 取整到物理像素：小数位移下文字逐帧按不同的亚像素位置光栅化，表现为闪烁。
    let scroll = (bar_scroll * frame.scale()).round() / frame.scale();

    let mut tabs = Vec::with_capacity(names.len());
    for (i, ((name, w), left)) in names.iter().zip(&offsets).enumerate() {
        let tab = Rect::new(strip.x - scroll + left, bar.y + 6.0, *w, bar.h - 12.0);
        let visible = tab.intersect(strip);
        if visible.w <= 0.0 {
            tabs.push(Rect::default());
            continue;
        }
        tabs.push(visible);
        let selected = i == current;
        if selected {
            frame.rect_clipped(tab, [RADIUS_ROW; 4], p.selected, strip);
        }
        let status = diff.as_deref().and_then(|d| d.sheets.get(i)).map(|s| s.status);
        let color = if selected {
            p.text
        } else {
            match status {
                Some(SheetStatus::Added) => p.git_added,
                Some(SheetStatus::Removed) => p.git_deleted,
                Some(SheetStatus::Modified) => p.accent,
                _ => p.text_muted,
            }
        };
        let baseline = ui_baseline(app, tab, size);
        frame.text(Font::ui(size), (tab.x + 10.0, baseline), name, color, strip);
    }

    // 渐隐强度在离两端 `TAB_FADE` 内线性变化，滚到两端时不突然出现或消失。
    let fade_h = bar.h - 1.0;
    let left = (scroll / TAB_FADE).min(1.0);
    if left > 0.0 {
        let rect = Rect::new(strip.x, bar.y + 1.0, TAB_FADE, fade_h);
        frame.with_opacity(left, |frame| fade(app, frame, rect, p.sidebar_bg, true));
    }
    let rest = ((max - scroll) / TAB_FADE).min(1.0);
    if rest > 0.0 {
        let rect = Rect::new(strip.right() - TAB_FADE, bar.y + 1.0, TAB_FADE, fade_h);
        frame.with_opacity(rest, |frame| fade(app, frame, rect, p.sidebar_bg, false));
    }

    let layout = &mut app.preview.table_layout;
    layout.sheets = tabs;
    layout.bar = strip;
    layout.bar_max = max;
    layout.clear_filters_btn = clear_btn;
}

/// 返回各列的宽度（逻辑像素），按前 [`MEASURED_ROWS`] 行中最宽的文字确定。
///
/// 宽度限制在 [`COLUMN_MIN`] 到 [`COLUMN_MAX`] 之间；横向合并的格不参与测量（标题常跨多列）。
/// 同一张表只测量一次，结果缓存在 `table_layout` 中。
fn column_widths(
    app: &mut App,
    frame: &mut Frame<'_>,
    key: (DocumentId, usize, usize),
    sheet: &Sheet,
    sheet_index: usize,
) -> Vec<f32> {
    let (id, _, _) = key;
    // 拖动过列边界的列按调整后的宽度显示，其余列按内容定宽。调整过的宽度记在文档的表格状态中，
    // 缓存里只放按内容量出的宽度。
    let manual: Vec<(usize, f32)> = (app.editor.documents.iter())
        .find(|d| d.id == id)
        .and_then(|d| d.table.as_deref())
        .map(|view| {
            (view.widths.iter())
                .filter(|((sheet, _), _)| *sheet == sheet_index)
                .map(|(&(_, column), &width)| (column, width))
                .collect()
        })
        .unwrap_or_default();
    let mut widths = match &app.preview.table_layout.widths {
        Some((cached, widths)) if *cached == key => widths.clone(),
        _ => {
            let size = app.fonts.ui;
            let mut widths = vec![COLUMN_MIN; sheet.columns];
            for r in 0..sheet.row_count().min(MEASURED_ROWS) {
                for (column, text) in sheet.row(r).enumerate() {
                    let first = text.lines().next().unwrap_or_default();
                    let spans = sheet.merge_at(r, column).is_some_and(|m| m.right > m.left);
                    if first.is_empty() || spans {
                        continue;
                    }
                    let w = frame.measure(Font::ui(size), first) + 2.0 * PAD;
                    widths[column] = widths[column].max(w.min(COLUMN_MAX).ceil());
                }
            }
            app.preview.table_layout.widths = Some((key, widths.clone()));
            widths
        }
    };
    for (column, width) in manual {
        if let Some(slot) = widths.get_mut(column) {
            *slot = width;
        }
    }
    widths
}
