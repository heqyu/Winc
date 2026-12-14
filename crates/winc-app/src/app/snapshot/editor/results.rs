//! 底部搜索结果视图：开关、只显示命中行、点击跳转、独立滚动与调整高度。

use winit::event::{MouseButton, MouseScrollDelta, TouchPhase};

use winc_editor::Document;

use super::*;
use crate::app::editor::results::RESULTS_VIEW;
use crate::keymap::Action;
use crate::layout::{
    RESULTS_DEFAULT_ROWS, ResultsHit, Scrollbar, SearchButton, SearchParts, results_max_rows,
};

/// 在 `at` 处双击：第二次按下紧接着第一次。`snapshot::double_click` 标了 `#[cfg(unix)]`，
/// 这里留一份不受限制的，Windows 上也跑这条测试。
fn double_click(app: &mut App, at: (f32, f32)) {
    click(app, at);
    if let Some(last) = &mut app.pointer.last_click {
        last.at = std::time::Instant::now();
    }
    click(app, at);
}

/// 生成一份 80 行的日志样本：第 7、27、47、67 行含 `ERROR`，返回临时目录和文件路径。
fn sample(name: &str) -> (PathBuf, PathBuf) {
    claim_folder(name);
    let dir = std::env::temp_dir().join(format!("winc-results-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.log");
    let mut text = String::new();
    for i in 0..80 {
        let level = if i % 20 == 7 { "ERROR" } else { "INFO" };
        text.push_str(&format!("{i:03} {level} message\n"));
    }
    std::fs::write(&file, &text).unwrap();
    (dir, file)
}

/// 换到结果视图读取状态，再换回前台窗格。
fn with_results<T>(app: &mut App, f: impl FnOnce(&Document) -> T) -> T {
    let source = app.editor.panes.focused;
    let doc = app.editor.active_mut().unwrap();
    doc.switch_view(RESULTS_VIEW);
    let out = f(doc);
    doc.switch_view(source);
    out
}

/// 结果视图的滚动行。
fn results_scroll(app: &mut App) -> f64 {
    with_results(app, |doc| doc.scroll_line)
}

#[test]
fn results_button_lists_matches_and_click_jumps_in_source() {
    let (dir, file) = sample("button");
    let mut app = app_with(&file, false);
    app.run_action(Action::Find);
    app.bars.find.input.set_text("ERROR");
    app.bars.search.query = "ERROR".into();
    app.search_changed();
    app.advance_search();
    paint(&mut app);

    // 查找条上的列表按钮打开底部的只读结果视图。
    let button = SearchParts::new(app.layout.search, app.layout.search_find_h).results;
    click(&mut app, (button.x + 12.0, button.y + 12.0));
    app.advance_search();
    paint(&mut app);
    shoot_if_asked(&mut app, "results-panel");
    assert!(app.bars.results.open);
    assert!(app.layout.results.h > 0.0);
    assert_eq!(app.bars.results.results.lines, [7, 27, 47, 67]);
    assert_eq!(app.bars.results.results.total, 4);
    assert_eq!(app.bars.results.results.groups.len(), 1);

    // 结果视图只显示命中行，上方源文件仍然是全文。
    let (filtered, first, row) = with_results(&mut app, |doc| {
        (
            doc.folds().is_filtered(),
            doc.folds().line_of_row(0),
            doc.folds().row_of(47),
        )
    });
    assert!(filtered);
    assert_eq!(first, 7);
    assert!(!app.editor.active().unwrap().folds().is_filtered());

    // 点击第 3 条：上方源文件跳到第 47 行并选中行内的匹配，焦点回到编辑区。
    let parts = app.results_parts();
    let scroll = results_scroll(&mut app) as f32;
    let y = parts.text.y + (row as f32 - scroll) * parts.row_h + parts.row_h / 2.0;
    click(&mut app, (parts.text.x + 80.0, y));
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().pos_to_line_col(doc.selection.from()), (47, 4));
    assert_eq!(doc.text().pos_to_line_col(doc.selection.to()), (47, 9));
    assert_eq!(app.focus, Focus::Editor);

    // 关掉查找条时结果视图一起收起；再打开查找条也不自动打开结果视图。
    app.close_search();
    paint(&mut app);
    assert!(!app.bars.results.open);
    assert_eq!(app.layout.results.h, 0.0);
    app.run_action(Action::Find);
    paint(&mut app);
    assert!(app.bars.find.open);
    assert!(!app.bars.results.open);
    app.close_search();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_view_scrolls_and_resizes_independently() {
    let (dir, file) = sample("scroll");
    let mut app = app_with(&file, false);
    app.run_action(Action::Find);
    app.bars.find.input.set_text("message");
    app.bars.search.query = "message".into();
    app.search_changed();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    assert!(app.bars.results.results.lines.len() > RESULTS_DEFAULT_ROWS as usize);

    // 滚轮只滚动结果视图。
    let text = app.results_parts().text;
    let before = app.editor.active().unwrap().scroll_line;
    app.on_mouse_move(text.x + 20.0, text.y + 10.0);
    app.on_wheel_event(MouseScrollDelta::LineDelta(0.0, -1.0), TouchPhase::Started);
    assert!(results_scroll(&mut app) > 0.0);
    assert_eq!(app.editor.active().unwrap().scroll_line, before);

    // 拖动上沿增加可见行数，双击恢复默认。
    let handle = app.results_parts().handle;
    let x = handle.x + handle.w / 2.0;
    let y = handle.y + handle.h / 2.0;
    let row_h = app.results_parts().row_h;
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(x, y - 3.0 * row_h);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.bars.results.rows > RESULTS_DEFAULT_ROWS);
    paint(&mut app);
    let handle_y = app.results_parts().handle.y + 2.0;
    double_click(&mut app, (x, handle_y));
    assert_eq!(app.bars.results.rows, RESULTS_DEFAULT_ROWS);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_panel_resizes_from_anywhere_on_the_top_edge() {
    let (dir, file) = sample("resize-anywhere");
    let mut app = app_with(&file, false);
    app.bars.search.query = "message".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);

    let parts = app.results_parts();
    assert_eq!(parts.handle.w, parts.card.w, "上沿整条边都可拖动");
    let x = parts.card.x + 12.0;
    let y = parts.handle.y + parts.handle.h / 2.0;
    let row_h = parts.row_h;
    let before = app.bars.results.rows;
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(x, y - 2.0 * row_h);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.bars.results.rows > before, "靠左的位置也应开始调整高度");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn taller_panel_tightens_scroll_and_repaints_without_gap() {
    let (dir, file) = sample("grow");
    let mut app = app_with(&file, false);
    app.bars.search.query = "message".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    assert!(app.bars.results.results.lines.len() > 20);

    // 短面板里滚到底。
    app.scroll_results(10_000.0);
    paint(&mut app);
    let short_scroll = results_scroll(&mut app);
    assert!(short_scroll > 0.0);

    // 把面板拉高：滚动量自动收紧，新露出的区域不能留白到用户再滚一次滚轮。
    app.clear_frame_dirty();
    app.resize_results(20.0);
    assert!(app.frame_dirty(), "几何变化必须请求重绘");
    paint(&mut app);
    let tall_scroll = results_scroll(&mut app);
    assert!(
        tall_scroll < short_scroll,
        "变高后滚动量应自动收紧：short={short_scroll} tall={tall_scroll} rows={}",
        app.bars.results.rows
    );
    assert!(tall_scroll >= 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn taller_window_repaints_results_panel() {
    let (dir, file) = sample("window");
    let mut app = app_with(&file, false);
    app.bars.search.query = "message".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    let before = app.bars.results.available;

    // 窗口拉高：即使面板行数不变，也要重绘并按新的可用高度重新布局。
    app.frame.renderer = Some(offscreen(&app, (SIZE.0, SIZE.1 + 300.0), SCALE));
    app.clear_frame_dirty();
    app.relayout();
    assert!(app.frame_dirty(), "窗口尺寸变化必须请求重绘");
    paint(&mut app);
    assert!(app.bars.results.available > before + 200.0);
    assert!(app.layout.results.h > 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_resize_has_no_fixed_cap_and_repaints_while_dragging() {
    let (dir, file) = sample("resize");
    let mut app = app_with(&file, false);
    app.bars.search.query = "message".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);

    let handle = app.results_parts().handle;
    let x = handle.x + handle.w / 2.0;
    let y = handle.y + handle.h / 2.0;
    let row_h = app.results_parts().row_h;
    let initial_h = app.layout.results.h;

    // 半行的拖动也要生效：行数连续变化，不再按整行跳变。
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    app.clear_frame_dirty();
    app.on_mouse_move(x, y - 0.5 * row_h);
    assert!((app.bars.results.rows - (RESULTS_DEFAULT_ROWS + 0.5)).abs() < 0.01);
    assert!(app.layout.results.h > initial_h);
    assert!(app.frame_dirty(), "拖动过程中必须请求重绘");

    // 远超旧的 20 行上限：只受窗口当前可用高度限制。
    app.on_mouse_move(x, y - 25.0 * row_h);
    assert!(app.bars.results.rows > 20.0);
    assert!(app.layout.results.h > initial_h + 20.0 * row_h);
    let max = results_max_rows(app.bars.results.available, row_h);
    app.on_mouse_move(x, y - 30.0 * row_h);
    assert!(app.bars.results.rows <= max + 0.01);
    assert!(app.bars.results.rows > 20.0);
    assert!(app.layout.results.h > 0.0);

    // 松开后同样重绘最终布局。
    app.clear_frame_dirty();
    app.on_mouse_up(MouseButton::Left);
    assert!(app.frame_dirty());
    shoot_if_asked(&mut app, "results-resized");
    assert_eq!(app.results_parts().card.h, app.layout.results.h);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_view_survives_switching_to_a_shorter_document() {
    let (dir, file) = sample("switch");
    let mut app = app_with(&file, false);
    app.bars.search.query = "ERROR".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);

    // 切换到只有一行的未命名文档：旧结果的行号超出新文档，点击和同步都不能越界。
    app.editor.new_untitled();
    app.sync_results();
    paint(&mut app);
    let parts = app.results_parts();
    if parts.text.h > 0.0 {
        click(&mut app, (parts.text.x + 20.0, parts.text.y + 5.0));
    }
    app.jump_to_line(9999);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().line_of(doc.selection.head), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 30 行日志，每行都有 `message`；第一行带一段很长的内容，用于水平滚动。
fn long_sample(name: &str) -> (PathBuf, PathBuf) {
    claim_folder(name);
    let dir = std::env::temp_dir().join(format!("winc-results-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("long.log");
    let mut text = format!("000 INFO {} message\n", "x".repeat(600));
    for i in 1..30 {
        text.push_str(&format!("{i:03} INFO message\n"));
    }
    std::fs::write(&file, &text).unwrap();
    (dir, file)
}

#[test]
fn results_view_has_vertical_and_horizontal_scrollbars() {
    let (dir, file) = long_sample("scrollbars");
    let mut app = app_with(&file, false);
    app.bars.search.query = "message".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    let parts = app.results_parts();
    assert!(app.bars.results.content_rows > 6);
    assert!(app.bars.results.max_x > 0.0);
    shoot_if_asked(&mut app, "results-scrollbars");

    // 水平滑块：拖到右边，结果视图的 scroll_x 跟着变。
    let hy = parts.text.bottom() - 6.0;
    let hx = parts.text.x + 30.0;
    assert_eq!(
        app.results_scrollbar_hit(hx, hy).map(|(bar, _)| bar),
        Some(Scrollbar::ResultsHorizontal)
    );
    app.on_mouse_move(hx, hy);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(parts.text.right() - 40.0, hy);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.bars.results.scroll_x > 0.0);
    assert!(with_results(&mut app, |doc| doc.scroll_x) > 0.0);

    // 竖直滑块：拖到底，结果视图的 scroll_line 跟着变。
    let vx = parts.text.right() - 6.0;
    let vy = parts.text.y + 10.0;
    assert_eq!(
        app.results_scrollbar_hit(vx, vy).map(|(bar, _)| bar),
        Some(Scrollbar::Results)
    );
    app.on_mouse_move(vx, vy);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(vx, parts.text.bottom() - 40.0);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.bars.results.scroll > 0.0);
    assert!(with_results(&mut app, |doc| doc.scroll_line) > 0.0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_hits_include_only_the_handle_and_text() {
    let (dir, file) = sample("hits");
    let mut app = app_with(&file, false);
    app.bars.search.query = "ERROR".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    let parts = app.results_parts();
    assert_eq!(
        app.results_hit_at(parts.text.x + 30.0, parts.text.y + 5.0),
        Some(ResultsHit::Text)
    );
    assert_eq!(
        app.results_hit_at(parts.handle.x + 5.0, parts.handle.y + 2.0),
        Some(ResultsHit::Handle)
    );
    assert_eq!(app.results_hit_at(parts.card.x - 10.0, parts.card.y), None);
    let _ = std::fs::remove_dir_all(&dir);
}
