//! 表格预览的绘制：xlsx 工作簿和 csv、tsv 显示成只读的表格。
//!
//! 表格的读取（xlsx 包、数字格式、单元格文字）在 `winc_preview::table`，这一层只负责排版、
//! 绘制和命中测试。列名和行号滚动时固定；单元格只显示第一行，放不下时截短，数字靠右；
//! 合并的单元格画成一格，选中的区域有底色和边框，单选一格时浮出卡片显示完整文字；
//! 多张工作表或表格被截断时，底部一栏列出各张工作表，超出宽度时可以横向滚动。
//! 过滤（列头的漏斗按钮、顶部的全局搜索条）和冻结首行的控件见 [`filter`]。

mod filter;

use std::borrow::Cow;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use cpui_render::{Font, Frame, Rect};
use winc_editor::DocumentId;
use winc_i18n::t;
use winc_preview::table::{Area, Sheet, Table, column_name};

use crate::app::preview::tables::{display_range, source_row};
use crate::app::App;
use crate::icons;
use crate::layout::drawn_scroll;
use crate::theme::RADIUS_ROW;
use crate::view::workspace::top_bar::TAB_FADE;
use crate::view::{ScrollArea, fade, fit, ui_baseline};

use filter::SEARCH_H;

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
/// 文档没有读好的表格时不绘制。过滤后的行按显示行绘制：行号仍是源行号，隐藏的行不占位置；
/// 冻结首行时第一个显示的行钉在列名一行的下面。
///
/// # Panics
///
/// `index` 超出 `app.editor.documents` 的范围时 panic。
pub(in crate::view) fn draw(app: &mut App, frame: &mut Frame<'_>, index: usize, area: Rect) {
    let doc = &app.editor.documents[index];
    let Some(view) = doc.table.as_deref() else {
        return;
    };
    let (id, sheet_index, scroll) = (doc.id, view.sheet, view.scroll);
    let (selection, card_scroll, card_closed) =
        (view.selection, view.card_scroll, view.card_closed);
    let frozen = view.frozen;
    let filter = view.filter(sheet_index).cloned().unwrap_or_default();
    let filter_rows = filter.rows.clone();
    let Some(table) = view.table().map(Arc::clone) else {
        return;
    };
    let Some(sheet) = table.sheets.get(sheet_index) else {
        return;
    };
    // 过滤下拉和搜索条属于打开时的（文档，工作表）：换到别的标签或工作表时收掉。
    if app
        .preview
        .table_layout
        .popup
        .as_ref()
        .is_some_and(|popup| (popup.at.0, popup.at.1) != (id, sheet_index))
    {
        app.preview.table_layout.popup = None;
    }
    if app
        .preview
        .table_layout
        .search_bar
        .as_ref()
        .is_some_and(|bar| bar.at != (id, sheet_index))
    {
        app.preview.table_layout.search_bar = None;
    }
    let searching = app.preview.table_layout.search_bar.is_some();

    let palette = std::sync::Arc::clone(&app.palette);

    let p = &*palette;
    app.preview.table_layout.area = area;
    app.preview.table_layout.frozen = frozen;
    frame.surface(area, p.editor_bg);
    let bar = (table.sheets.len() > 1 || sheet.truncated)
        .then(|| Rect::new(area.x, area.bottom() - BAR, area.w, BAR));

    let head = selection.1;
    // 全局搜索条打开时占掉顶部一条，列名一行和单元格从它下面开始。
    let search_h = if searching { SEARCH_H } else { 0.0 };
    let grid = Rect::new(
        area.x,
        area.y + search_h,
        area.w,
        (area.h - search_h - bar.map_or(0.0, |b| b.h)).max(0.0),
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
    // 过滤后显示的行数；行号和单元格文字仍按源行取。
    let rows_slice = filter_rows.as_deref();
    let source = |display: usize| source_row(rows_slice, display);
    let count = filter_rows.as_ref().map_or(sheet.row_count(), |r| r.len());
    let content = (
        edges.last().copied().unwrap_or(0.0),
        count as f32 * row_h,
    );
    let tall = count as f64 * f64::from(row_h);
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
    layout.size = (count, sheet.columns);
    // 第 `display` 个显示行上边缘的纵坐标（窗口坐标）：先用 `f64` 求出相对视口的位置，行数很多时
    // 不失精度。冻结首行时第 0 个显示行钉在表体的顶上，其余行从钉住的一行下面起算。
    let drawn_sy = sy.round();
    let row_y = |display: usize| -> f32 {
        if frozen && display == 0 {
            body.y
        } else {
            body.y + (display as f64 * f64::from(row_h) - drawn_sy) as f32
        }
    };
    // 区域在窗口中的矩形（逻辑像素）：左上角的横纵坐标由列边界和显示行换算。列号超出表格时取
    // 最右的边界，区域的宽度为 0；`top`、`bottom` 是显示行。
    let edge = |column: usize| edges.get(column).or(edges.last()).copied().unwrap_or(0.0);
    let area_rect = |top: usize, bottom: usize, left: usize, right: usize| {
        let x = body.x + edge(left) - sx;
        let y = row_y(top);
        Rect::new(
            x,
            y,
            edge(right + 1) - edge(left),
            (bottom.saturating_sub(top) + 1) as f32 * row_h,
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
    // 可见的显示行范围：冻结首行时第 0 行钉在顶上（单独画），滚动的从第 1 行起。
    let (top, row) = (sy, f64::from(row_h));
    let first = match frozen {
        true => ((top / row).floor() as usize + 1).min(count),
        false => (top / row).floor() as usize,
    };
    let last = (((top + f64::from(body.h)) / row).ceil() as usize).min(count);
    // 与可见范围（含钉住的行）有交集的合并区域（源行号）；绘制时再换算成显示行，全部隐藏的
    // 不画。
    let merges: Vec<Area> = if count == 0 {
        Vec::new()
    } else {
        let mut lo = source(first.min(count.saturating_sub(1)));
        let mut hi = if first < last { source(last - 1) } else { lo };
        if frozen {
            let pinned = source(0);
            lo = lo.min(pinned);
            hi = hi.max(pinned);
        }
        (sheet.merges().iter())
            .filter(|m| m.top <= hi && m.bottom >= lo)
            .copied()
            .collect()
    };

    // 选中的区域：底色（当前格除外）先铺上，文字画在上面。区域的行换算成显示行；整段被过滤
    // 隐藏时不画。冻结时滚动的内容裁剪在钉住的行下面：钉住的行最后整个画，遮住滚到它下面的
    // 单元格，跨两段的区域分两段画。
    let scroll_clip = if frozen {
        Rect::new(body.x, body.y + row_h, body.w, (body.h - row_h).max(0.0))
    } else {
        body
    };
    let selected = sheet.cover_merges(Area::spanning(selection.0, selection.1));
    let current = sheet
        .merge_at(head.0, head.1)
        .unwrap_or(Area::spanning(head, head));
    let has_cells = sheet.columns > 0 && count > 0;
    let clamp_columns = |left: usize, right: usize| (left, right.min(sheet.columns.saturating_sub(1)));
    let paint_range = |frame: &mut Frame<'_>,
                       top: usize,
                       bottom: usize,
                       left: usize,
                       right: usize,
                       color: cpui_render::Color,
                       surface: bool| {
        let (left, right) = clamp_columns(left, right);
        let piece = |frame: &mut Frame<'_>, rect: Rect, clip: Rect| {
            if surface {
                frame.surface_clipped(rect, 0.0, color, clip);
            } else {
                frame.rect_clipped(rect, 0.0, color, clip);
            }
        };
        if !frozen {
            piece(frame, area_rect(top, bottom, left, right), body);
        } else {
            if top == 0 {
                piece(frame, area_rect(0, 0, left, right), body);
            }
            if bottom >= 1 {
                piece(frame, area_rect(top.max(1), bottom, left, right), scroll_clip);
            }
        }
    };
    let selected_shown = has_cells
        .then(|| display_range(rows_slice, &selected))
        .flatten();
    let current_shown = has_cells
        .then(|| display_range(rows_slice, &current))
        .flatten();
    if selected != current {
        if let Some((top, bottom)) = selected_shown {
            paint_range(frame, top, bottom, selected.left, selected.right, p.selection, false);
        }
        // 当前格的底色：钉住行里是冻结行的色带色，其余是编辑区底色。
        if let Some((top, bottom)) = current_shown {
            let bg = if frozen && top == 0 {
                p.frozen_row
            } else {
                p.editor_bg
            };
            paint_range(frame, top, bottom, current.left, current.right, bg, true);
        }
    }
    // 选区的边框：滚动区的一段在这里画，伸进钉住行的一段由钉住的那一遍画。
    let selected_rect = selected_shown.and_then(|(top, bottom)| {
        let (left, right) = clamp_columns(selected.left, selected.right);
        if frozen {
            (bottom >= 1).then(|| area_rect(top.max(1), bottom, left, right))
        } else {
            Some(area_rect(top, bottom, left, right))
        }
    });

    // 单元格和格线；合并区域中的格之后整个画。
    for display in first..last {
        let at = source(display);
        let y = row_y(display);
        for &(column, x, w) in &columns {
            let text = sheet.cell(at, column);
            if text.is_empty() || merges.iter().any(|m| m.contains(at, column)) {
                continue;
            }
            let cell = Rect::new(x, y, w, row_h);
            draw_cell(app, frame, cell, text, cell.intersect(scroll_clip));
        }
        frame.rect_clipped(
            Rect::new(body.x, y + row_h - 1.0, body.w, 1.0),
            0.0,
            p.separator,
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
    // 合并区域：遮住内部的格线（在选区中的用选区的底色），文字放在整个区域中。伸进钉住行
    // 的合并区域在这里只画滚动区的一段，文字由钉住的那一遍画。
    for merge in &merges {
        let Some((top, bottom)) = display_range(rows_slice, merge) else {
            continue;
        };
        let pinned = frozen && top == 0;
        if pinned && bottom == 0 {
            continue;
        }
        let rect = if pinned {
            area_rect(1, bottom, merge.left, merge.right)
        } else {
            area_rect(top, bottom, merge.left, merge.right)
        };
        let inner = Rect::new(rect.x, rect.y, rect.w - 1.0, rect.h - 1.0);
        let picked = selected != current && *merge != current && selected.overlaps(merge);
        if picked {
            frame.rect_clipped(inner, 0.0, p.selection, scroll_clip);
        } else {
            frame.surface_clipped(inner, 0.0, p.editor_bg, scroll_clip);
        }
        if !pinned {
            let text = sheet.cell(merge.top, merge.left);
            if !text.is_empty() {
                draw_cell(app, frame, rect, text, rect.intersect(scroll_clip));
            }
        }
    }

    // 冻结的首行：钉在滚动区上面。先铺冻结行的底色遮住滚到下面的内容，再画格线、这一行的
    // 合并区域和单元格，最后补上选区边框在钉住行内的一段。
    if frozen && count > 0 {
        let strip = Rect::new(body.x, body.y, body.w, row_h);
        frame.rect_clipped(
            Rect::new(strip.x, strip.y, strip.w, strip.h - 1.0),
            0.0,
            p.frozen_row,
            body,
        );
        for &(_, x, w) in &columns {
            frame.rect_clipped(
                Rect::new(x + w - 1.0, strip.y, 1.0, strip.h),
                0.0,
                p.separator,
                strip,
            );
        }
        if selected != current {
            if selected_shown.is_some_and(|(top, _)| top == 0) {
                paint_range(frame, 0, 0, selected.left, selected.right, p.selection, false);
            }
            if current_shown.is_some_and(|(top, _)| top == 0) {
                paint_range(frame, 0, 0, current.left, current.right, p.frozen_row, true);
            }
        }
        for merge in &merges {
            let Some((top, _)) = display_range(rows_slice, merge) else {
                continue;
            };
            if top != 0 {
                continue;
            }
            let (left, right) = clamp_columns(merge.left, merge.right);
            let rect = area_rect(0, 0, left, right);
            let picked = selected != current && *merge != current && selected.overlaps(merge);
            if picked {
                frame.rect_clipped(rect, 0.0, p.selection, strip);
            } else {
                frame.surface_clipped(
                    Rect::new(rect.x, rect.y, rect.w - 1.0, rect.h - 1.0),
                    0.0,
                    p.frozen_row,
                    strip,
                );
            }
            let text = sheet.cell(merge.top, merge.left);
            if !text.is_empty() {
                draw_cell(app, frame, rect, text, rect.intersect(strip));
            }
        }
        let at = source(0);
        for &(column, x, w) in &columns {
            let text = sheet.cell(at, column);
            if text.is_empty() || merges.iter().any(|m| m.contains(at, column)) {
                continue;
            }
            let cell = Rect::new(x, strip.y, w, row_h);
            draw_cell(app, frame, cell, text, cell.intersect(strip));
        }
        if selected != current && selected_shown.is_some_and(|(top, _)| top == 0) {
            let (left, right) = clamp_columns(selected.left, selected.right);
            let rect = area_rect(0, 0, left, right);
            let edge = 2.0;
            for side in [
                Rect::new(rect.x - 1.0, rect.y - 1.0, rect.w + 1.0, edge),
                Rect::new(rect.x - 1.0, rect.bottom() - 1.0, rect.w + 1.0, edge),
                Rect::new(rect.x - 1.0, rect.y - 1.0, edge, rect.h + 1.0),
                Rect::new(rect.right() - 1.0, rect.y - 1.0, edge, rect.h + 2.0),
            ] {
                frame.rect_clipped(side, 0.0, p.accent, strip);
            }
        }
        frame.rect_clipped(
            Rect::new(body.x, strip.bottom() - 1.0, body.w, 1.0),
            0.0,
            p.separator,
            body,
        );
    }

    // 选中的区域外面一圈边框（滚动区的一段）。
    if let Some(rect) = selected_rect {
        let edge = 2.0;
        for side in [
            Rect::new(rect.x - 1.0, rect.y - 1.0, rect.w + 1.0, edge),
            Rect::new(rect.x - 1.0, rect.bottom() - 1.0, rect.w + 1.0, edge),
            Rect::new(rect.x - 1.0, rect.y - 1.0, edge, rect.h + 1.0),
            Rect::new(rect.right() - 1.0, rect.y - 1.0, edge, rect.h + 2.0),
        ] {
            frame.rect_clipped(side, 0.0, p.accent, scroll_clip);
        }
    }

    // 列名一行和行号一列：底色遮住滚到下面的单元格，选中的列、行加底色；列名右端是过滤
    // 按钮，角格是冻结首行的图钉。
    frame.surface(header, p.sidebar_bg);
    app.preview.table_layout.filter_buttons.clear();
    let (mouse_x, mouse_y) = app.mouse_position();
    let hovered = !app.pointer_dragging();
    for &(column, x, w) in &columns {
        let cell = Rect::new(x, header.y, w, row_h);
        let picked = (selected.left..=selected.right).contains(&column);
        draw_label(app, frame, cell, header, &column_name(column), picked, true);
        let button = Rect::new(
            cell.right() - filter::BUTTON_W - 3.0,
            header.y + (row_h - filter::BUTTON_W) / 2.0,
            filter::BUTTON_W,
            filter::BUTTON_W,
        );
        let active = filter.columns.contains_key(&column) || filter.values.contains_key(&column);
        let hot = hovered && button.contains(mouse_x, mouse_y);
        filter::draw_filter_button(app, frame, button, active, hot, header);
        app.preview.table_layout.filter_buttons.push((column, button));
    }
    frame.surface(numbers, p.sidebar_bg);
    // 冻结时滚动的行号裁剪在钉住的行下面。
    let numbers_clip = if frozen {
        Rect::new(
            numbers.x,
            numbers.y + row_h,
            numbers.w,
            (numbers.h - row_h).max(0.0),
        )
    } else {
        numbers
    };
    for display in first..last {
        let y = row_y(display);
        let cell = Rect::new(grid.x, y, numbers_w, row_h);
        let picked = {
            let at = source(display);
            (selected.top..=selected.bottom).contains(&at)
        };
        draw_label(
            app,
            frame,
            cell,
            numbers_clip,
            &(source(display) + 1).to_string(),
            picked,
            false,
        );
    }
    // 钉住的行的行号：先铺冻结行的底色，与右边的色带连成一条。
    if frozen && count > 0 {
        let cell = Rect::new(grid.x, body.y, numbers_w, row_h);
        frame.rect_clipped(
            Rect::new(cell.x, cell.y, cell.w, cell.h - 1.0),
            0.0,
            p.frozen_row,
            numbers,
        );
        let picked = (selected.top..=selected.bottom).contains(&source(0));
        draw_label(
            app,
            frame,
            cell,
            numbers,
            &(source(0) + 1).to_string(),
            picked,
            false,
        );
    }
    frame.surface(Rect::new(grid.x, grid.y, numbers_w, row_h), p.sidebar_bg);
    if has_cells {
        let button = Rect::new(
            grid.x + numbers_w - filter::BUTTON_W - 3.0,
            grid.y + (row_h - filter::BUTTON_W) / 2.0,
            filter::BUTTON_W,
            filter::BUTTON_W,
        );
        let hot = hovered && button.contains(mouse_x, mouse_y);
        filter::draw_freeze_button(app, frame, button, frozen, hot, grid);
        app.preview.table_layout.freeze_button = Some(button);
    } else {
        app.preview.table_layout.freeze_button = None;
    }
    frame.rect(Rect::new(grid.x, body.y - 1.0, grid.w, 1.0), p.border);
    frame.rect(Rect::new(body.x - 1.0, grid.y, 1.0, grid.h), p.border);

    if sheet.columns == 0 {
        let message = t!("preview-table-empty");
        let text_w = frame.measure(Font::ui(size), message);
        let row = Rect::new(body.x, body.y + 24.0, body.w, row_h);
        let left = (body.x + (body.w - text_w) / 2.0).round();
        let baseline = ui_baseline(app, row, size);
        frame.text(Font::ui(size), (left, baseline), message, p.text_dim, body);
    }

    // 当前格的卡片：只选了一格（或一个合并区域）、文字没有显示全时浮在格子旁边；拖着选的
    // 时候、按 Esc 收起以后不显示。当前格被过滤隐藏时不显示。
    app.preview.table_layout.card = Rect::default();
    let text = if has_cells {
        sheet.cell(current.top, current.left)
    } else {
        ""
    };
    let current_rect = has_cells
        .then(|| display_range(rows_slice, &current))
        .flatten()
        .map(|(top, bottom)| {
            let (left, right) = clamp_columns(current.left, current.right);
            area_rect(top, bottom, left, right)
        });
    let show_card = has_cells
        && selected == current
        && !card_closed
        && !text.is_empty()
        && !app.table_dragging()
        && current_rect.as_ref().is_some_and(|cell| {
            cell.intersect(body).w > 0.0 && cell.intersect(body).h > 0.0
        })
        && cut_off(frame, text, size, current_rect.expect("上面检查过"));
    if let (true, Some(cell)) = (show_card, current_rect) {
        let key = (
            Arc::as_ptr(&table) as usize,
            sheet_index,
            (current.top, current.left),
        );
        draw_cell_card(app, frame, (body, cell), (id, key), text, card_scroll);
    }

    let content = (body.w + max_scroll.0, body.h + max_scroll.1 as f32);
    let vertical = ScrollArea::Table;
    crate::view::draw_scrollbar(app, frame, vertical, id.0, body, sy as f32, content.1);
    let thumb = crate::layout::hscrollbar_thumb(body, sx, content.0);
    let horizontal = ScrollArea::TableHorizontal;
    let look = app.scrollbar_look(horizontal, id.0, sx, thumb.map(|_| body));
    if let Some(thumb) = thumb {
        crate::view::draw_thumb(frame, &app.palette, thumb, look);
    }

    // 顶部的全局搜索条和打开的过滤下拉浮在最上面。
    if searching {
        let bar = Rect::new(area.x, area.y, area.w, SEARCH_H);
        filter::draw_search_bar(app, frame, bar, (count, sheet.row_count()));
    }
    let anchor = app
        .preview
        .table_layout
        .popup
        .as_ref()
        .and_then(|popup| {
            let column = popup.at.2;
            app.preview
                .table_layout
                .filter_buttons
                .iter()
                .find(|(c, _)| *c == column)
                .map(|(_, rect)| *rect)
        });
    if let Some(anchor) = anchor {
        filter::draw_filter_popup(app, frame, anchor, grid);
    }

    let layout = &mut app.preview.table_layout;
    layout.edges = edges;
    layout.sheets.clear();
    (layout.bar, layout.bar_max) = (Rect::default(), 0.0);
    layout.bar_arrows = None;
    layout.bar_thumb = None;
    if let Some(bar) = bar {
        draw_bar(app, frame, bar, index, &table);
    }
}

/// 绘制列名或行号的一格：`picked` 时加底色；`centered` 时居中（列名），否则靠右（行号）。
fn draw_label(
    app: &App,
    frame: &mut Frame<'_>,
    cell: Rect,
    clip: Rect,
    label: &str,
    picked: bool,
    centered: bool,
) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let clip = cell.intersect(clip);
    if picked {
        frame.rect_clipped(cell, 0.0, p.selected, clip);
    }
    let text_w = frame.measure(Font::ui(size), label);
    let left = if centered {
        (cell.x + (cell.w - text_w) / 2.0).round()
    } else {
        cell.right() - PAD - text_w
    };
    let baseline = ui_baseline(app, cell, size);
    let color = if picked { p.text } else { p.text_muted };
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
    let left = if !over && is_numeric(first) {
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
/// 是否被截断。标签超出宽度时横向滚动：滚轮、左端两个箭头按钮和下沿的指示条；滚出的一侧渐隐。
fn draw_bar(app: &mut App, frame: &mut Frame<'_>, bar: Rect, index: usize, table: &Table) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    frame.surface(bar, p.sidebar_bg);
    frame.rect(Rect::new(bar.x, bar.y, bar.w, 1.0), p.border);
    let Some(view) = app.editor.documents[index].table.as_deref() else {
        return;
    };
    let (current, mut bar_scroll, revealed) = (view.sheet, view.bar_scroll, view.bar_revealed);

    let mut right = bar.right() - 12.0;
    if table.sheets.get(current).is_some_and(|s| s.truncated) {
        let note = t!("preview-table-truncated");
        let w = frame.measure(Font::ui(size), note);
        right -= w;
        let baseline = ui_baseline(app, bar, size);
        frame.text(Font::ui(size), (right, baseline), note, p.text_dim, bar);
        right -= 16.0;
    }

    // 各标签的名字、宽度和相对第一个标签的偏移。
    let names: Vec<(String, f32)> = (table.sheets.iter().enumerate())
        .map(|(i, sheet)| {
            let name = if sheet.name.is_empty() {
                t!("preview-table-sheet", number = i + 1)
            } else {
                sheet.name.clone()
            };
            let name = fit(frame, &name, size, 200.0, false).into_owned();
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
    // 标签放不下时，左端留出两个滚动箭头按钮。
    let room = (right - bar.x - 8.0).max(0.0);
    let lead = if content > room { filter::ARROWS_LEAD } else { 0.0 };
    let strip_w = (room - lead).max(0.0);
    let strip = Rect::new(bar.x + 8.0 + lead, bar.y, strip_w, bar.h);
    let max = (content - strip_w).max(0.0);

    // 当前的标签滚入可见范围，两侧留出渐隐的宽度。
    if !revealed && let (Some(&start), Some((_, w))) = (offsets.get(current), names.get(current)) {
        let margin = if max > 0.0 { TAB_FADE } else { 0.0 };
        if start - margin < bar_scroll {
            bar_scroll = start - margin;
        } else if start + w + margin > bar_scroll + strip_w {
            bar_scroll = start + w + margin - strip_w;
        }
    }
    let bar_scroll = bar_scroll.clamp(0.0, max);
    if let Some(view) = app.editor.documents[index].table.as_deref_mut() {
        (view.bar_scroll, view.bar_revealed) = (bar_scroll, true);
    }
    // 取整到物理像素：小数位移下文字逐帧按不同的亚像素位置光栅化，表现为闪烁。
    let scroll = (bar_scroll * frame.scale()).round() / frame.scale();

    // 滚动箭头：标签放不下时画在左端；滚到两端时对应的箭头更淡，悬停时铺浅色。
    let arrows = if max > 0.0 {
        let h = (bar.h - 8.0).min(24.0);
        let left = Rect::new(bar.x + 4.0, bar.y + (bar.h - h) / 2.0, filter::ARROW_W, h);
        let right = Rect::new(left.right() + 2.0, left.y, filter::ARROW_W, h);
        let hot = !app.pointer_dragging();
        let (mouse_x, mouse_y) = app.mouse_position();
        let mut draw_arrow = |rect: Rect, at_start: bool, direction| {
            if hot && rect.contains(mouse_x, mouse_y) {
                frame.rect_corners(rect, [RADIUS_ROW; 4], p.hover, bar);
            }
            let spent = if at_start {
                bar_scroll <= 0.5
            } else {
                bar_scroll >= max - 0.5
            };
            let color = if spent { p.text_dim } else { p.text_muted };
            icons::chevron(
                frame,
                (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
                8.0,
                direction,
                color,
                bar,
            );
        };
        draw_arrow(left, true, icons::Direction::Left);
        draw_arrow(right, false, icons::Direction::Right);
        Some((left, right))
    } else {
        None
    };

    let mut tabs = Vec::with_capacity(names.len());
    for (i, ((name, w), left)) in names.iter().zip(&offsets).enumerate() {
        let tab = Rect::new(strip.x - scroll + left, bar.y + 4.0, *w, bar.h - 10.0);
        let visible = tab.intersect(strip);
        if visible.w <= 0.0 {
            tabs.push(Rect::default());
            continue;
        }
        tabs.push(visible);
        let selected = i == current;
        if selected {
            frame.rect_corners(tab, [RADIUS_ROW; 4], p.selected, strip);
        }
        let color = if selected { p.text } else { p.text_muted };
        let baseline = ui_baseline(app, tab, size);
        frame.text(Font::ui(size), (tab.x + 10.0, baseline), name, color, strip);
    }

    // 渐隐强度在离两端 `TAB_FADE` 内线性变化，滚到两端时不突然出现或消失。
    let fade_h = bar.h - 4.0;
    let left = (scroll / TAB_FADE).min(1.0);
    if left > 0.0 {
        let rect = Rect::new(strip.x, bar.y + 1.0, TAB_FADE, fade_h);
        frame.with_opacity(left, |frame| fade(frame, rect, p.sidebar_bg, true));
    }
    let rest = ((max - scroll) / TAB_FADE).min(1.0);
    if rest > 0.0 {
        let rect = Rect::new(strip.right() - TAB_FADE, bar.y + 1.0, TAB_FADE, fade_h);
        frame.with_opacity(rest, |frame| fade(frame, rect, p.sidebar_bg, false));
    }

    // 下沿一条细的指示条：标签还能滚、滚到了哪里；拖动它滚动标签。
    let thumb = (max > 0.0).then(|| {
        let track = strip_w - 8.0;
        let w = (track * strip_w / (strip_w + max)).max(24.0);
        let x = strip.x + 4.0 + (track - w) * scroll / max;
        Rect::new(x, bar.bottom() - 3.0, w, 3.0)
    });
    if let Some(thumb) = thumb {
        frame.rect_clipped(thumb, 1.5, p.scrollbar, bar);
    }

    let layout = &mut app.preview.table_layout;
    layout.sheets = tabs;
    layout.bar = strip;
    layout.bar_max = max;
    layout.bar_arrows = arrows;
    layout.bar_thumb = thumb;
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
) -> Vec<f32> {
    if let Some((cached, widths)) = &app.preview.table_layout.widths
        && *cached == key
    {
        return widths.clone();
    }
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

/// 文字看起来是不是数字（整数、小数、百分比、带千分位），这样的单元格靠右。
fn is_numeric(text: &str) -> bool {
    let text = text.trim();
    let digits = text.strip_suffix('%').unwrap_or(text).replace(',', "");
    !digits.is_empty() && digits.parse::<f64>().is_ok_and(f64::is_finite)
}
