//! 底部搜索结果面板：开关、只列出命中行、点击跳转、独立滚动与调整高度。

use winit::event::{MouseButton, MouseScrollDelta, TouchPhase};

use super::*;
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

    // 查找条上「只显示匹配的行」旁边的列表按钮打开独立面板。
    let button = SearchParts::new(app.layout.search, app.layout.search_find_h).results;
    click(&mut app, (button.x + 12.0, button.y + 12.0));
    app.advance_search();
    shoot_if_asked(&mut app, "results-panel");
    assert!(app.bars.results.open);
    assert!(app.layout.results.h > 0.0);
    // 打开时从第一条开始，不能因为面板收起期间推算过滚动而漏掉第一条。
    assert_eq!(app.bars.results.scroll, 0.0);
    assert_eq!(app.bars.results.results.lines, [7, 27, 47, 67]);
    assert_eq!(app.bars.results.results.total, 4);
    assert_eq!(app.bars.results.results.groups.len(), 1);

    // 点击第 3 条：上方源文件跳到第 47 行，焦点回到编辑区。
    let row = app.results_parts().row(2, app.bars.results.scroll);
    click(&mut app, (row.x + row.w / 2.0, row.y + row.h / 2.0));
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().line_of(doc.selection.head), 47);
    assert_eq!(app.focus, Focus::Editor);

    // 关掉查找条不影响结果面板；面板自己的 ✕ 只收起面板。
    app.close_search();
    app.advance_search();
    paint(&mut app);
    assert!(app.bars.results.open);
    let close = app.results_parts().close;
    click(&mut app, (close.x + close.w / 2.0, close.y + close.h / 2.0));
    assert!(!app.bars.results.open);
    assert_eq!(app.layout.results.h, 0.0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_panel_scrolls_and_resizes_independently() {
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

    // 滚轮只滚动结果列表。
    let list = app.results_parts().list;
    let before = app.editor.active().unwrap().scroll_line;
    app.on_mouse_move(list.x + 20.0, list.y + 10.0);
    app.on_wheel_event(MouseScrollDelta::LineDelta(0.0, -1.0), TouchPhase::Started);
    assert!(app.bars.results.scroll > 0.0);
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
fn taller_panel_tightens_scroll_and_repaints_without_gap() {
    let (dir, file) = sample("grow");
    let mut app = app_with(&file, false);
    app.bars.search.query = "message".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    let count = app.bars.results.results.lines.len();
    assert!(count > 20);

    // 短面板里滚到底：只显示最后几行，最后一行贴着列表底部。
    app.scroll_results(10_000.0);
    paint(&mut app);
    let short_scroll = app.bars.results.scroll;
    assert!(short_scroll > 0.0);
    let short = app.results_parts();
    assert!(
        (short.list.bottom() - short.row(count - 1, short_scroll).bottom()).abs()
            < short.row_h + 0.5
    );

    // 把面板拉高：必须主动重绘，滚动量自动收紧，新露出的区域不能留白到用户再滚一次滚轮。
    app.clear_frame_dirty();
    app.resize_results(20.0);
    assert!(app.frame_dirty(), "几何变化必须请求重绘");
    shoot_if_asked(&mut app, "results-tall-after-scroll");
    let parts = app.results_parts();
    let scroll = app.bars.results.scroll;
    assert!(scroll < short_scroll, "变高后滚动量应自动收紧");
    assert!(
        (parts.list.bottom() - parts.row(count - 1, scroll).bottom()).abs() < parts.row_h + 0.5,
        "变高后列表底部不能留下整片空白"
    );
    assert_eq!(parts.visible(scroll, count).end, count);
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
fn results_panel_has_its_own_vertical_scrollbar() {
    let (dir, file) = sample("scrollbar");
    let mut app = app_with(&file, false);
    app.bars.search.query = "message".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    let parts = app.results_parts();
    let row_h = parts.row_h;
    let count = app.bars.results.results.lines.len();
    let max = (count as f32 * row_h - parts.list.h).max(0.0);
    assert!(max > 0.0);

    // 列表右端命中结果面板自己的滚动条；按下拖到底、再拖回顶。
    let x = parts.list.right() - 3.0;
    app.on_mouse_move(x, parts.list.y + 10.0);
    assert_eq!(app.pointer.hover, Hover::Scrollbar(Scrollbar::Results));
    shoot_if_asked(&mut app, "results-scrollbar");
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(x, parts.list.bottom() + 40.0);
    assert!((app.bars.results.scroll - max).abs() < 0.5);
    app.on_mouse_move(x, parts.list.y - 40.0);
    assert_eq!(app.bars.results.scroll, 0.0);
    app.on_mouse_up(MouseButton::Left);

    // 有滚动条之后，滚轮仍然只滚结果列表，不滚上方源文件。
    let before = app.editor.active().unwrap().scroll_line;
    app.on_mouse_move(parts.list.x + 20.0, parts.list.y + 10.0);
    app.on_wheel_event(MouseScrollDelta::LineDelta(0.0, -1.0), TouchPhase::Started);
    assert!(app.bars.results.scroll > 0.0);
    assert_eq!(app.editor.active().unwrap().scroll_line, before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_hits_include_only_cards_rows() {
    let (dir, file) = sample("hits");
    let mut app = app_with(&file, false);
    app.bars.search.query = "ERROR".into();
    app.press_search_button(SearchButton::Results);
    app.advance_search();
    paint(&mut app);
    let parts = app.results_parts();
    let row = parts.row(0, 0.0);
    assert_eq!(
        app.results_hit_at(row.x + 30.0, row.y + row.h / 2.0),
        Some(ResultsHit::Row(0))
    );
    assert_eq!(
        app.results_hit_at(parts.close.x + 5.0, parts.close.y + 5.0),
        Some(ResultsHit::Close)
    );
    assert_eq!(app.results_hit_at(parts.card.x - 10.0, parts.card.y), None);
    let _ = std::fs::remove_dir_all(&dir);
}
