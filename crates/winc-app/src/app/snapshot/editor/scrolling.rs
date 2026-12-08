//! 编辑区滚动与焦点的测试：跳转直接到达、平滑滚动的插值（保持可见的滚动）与途中点击的落点、
//! 鼠标滚轮的过渡和每格的距离、查找把远处的匹配滚到正中、拖选停在编辑区外时的持续滚动，
//! 有无焦点时选区与当前行的绘制，以及窗口未获得焦点时按键恢复光标。

use std::time::Duration;

use super::*;
use crate::app::Clock;
use crate::app::animation::SCROLL_GLIDE;
use crate::app::scroll::ScrollGlide;

/// 打开一个 480 行的文件并绘制一帧，返回界面与目录。
///
/// 文件内容是同构的：60 个 8 行的小函数，第 `i` 个从第 `i * 8` 行开始，每行都短于一屏的宽度。
/// 期望的行号可由序号直接算出；480 行远超一屏高度，跳转需要滚过若干屏才能到达。
fn long_file(name: &str) -> (App, PathBuf) {
    let dir = search_folder(name);
    let mut src = String::new();
    for i in 0..60 {
        src.push_str(&format!(
            "fn item_{i}(config: &Config) -> usize {{\n    if config.enabled {{\n        config.value + {i}\n    }} else {{\n        0\n    }}\n}}\n\n"
        ));
    }
    std::fs::write(dir.join("src/long.rs"), src).unwrap();
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("src/long.rs"));
    paint(&mut app);
    (app, dir)
}

fn scroll(app: &App) -> f64 {
    app.editor.active().unwrap().scroll_line
}

/// 切换标签的跳转直接到达目标：跳转时开始的平滑滚动被取消；留在同一标签时保留。
#[test]
fn opening_another_tab_does_not_glide() {
    fn jump(app: &mut App) {
        app.scroll.glide = Some(ScrollGlide {
            doc: app.editor.active().unwrap().id,
            from: 0.0,
            clock: Clock::frozen(SCROLL_GLIDE / 2, SCROLL_GLIDE),
        });
    }
    let (mut app, dir) = long_file("scroll-glide-tab");
    std::fs::write(dir.join("src/other.rs"), "fn other() {}\n").unwrap();

    app.open_path_then(&dir.join("src/long.rs"), jump);
    assert!(app.scroll.glide.is_some());

    app.open_path_then(&dir.join("src/other.rs"), jump);
    assert_eq!(app.editor.active().unwrap().name(), "other.rs");
    paint(&mut app);
    assert!(app.scroll.glide.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn far_jumps_glide_and_near_ones_do_not() {
    let (mut app, dir) = long_file("scroll-glide");

    // 跳转到第 200 行（居中）：跳转不再播放动画，滚动位置直接等于目标。
    // 平滑滚动只保留在保持可见的滚动中（方向键跨屏、查找下一处）；这里手工构造一次，
    // 验证绘制帧位于中间位置、绘制后恢复为目标，计算始终按目标进行。
    app.scroll_to_line(200, 0.5, false);
    assert!(app.scroll.glide.is_none());
    let target = scroll(&app);

    // 平滑滚动进行到一半：绘制的帧位于中间位置，绘制后恢复为目标，计算始终按目标进行。
    app.scroll.glide = Some(ScrollGlide {
        doc: app.editor.active().unwrap().id,
        from: 0.0,
        clock: Clock::frozen(SCROLL_GLIDE / 2, SCROLL_GLIDE),
    });
    let frame = app.begin_scroll_frame();
    let drawn = scroll(&app);
    assert!(drawn > 0.0 && drawn < target, "{drawn} / {target}");
    app.end_scroll_frame(frame);
    assert_eq!(scroll(&app), target);
    assert!(app.animating());

    // 滚轮事件中止平滑滚动：滚动位置停在屏幕上显示的位置，再加上这一格的距离，不跳到目标。
    let shown = app.scroll.glide.as_ref().unwrap().shown(target);
    let text = app.layout.text;
    app.on_mouse_move(text.x + 40.0, text.y + 40.0);
    let notch = f64::from(app.wheel_step().1 / app.fonts.line_height);
    app.on_wheel(winit::event::MouseScrollDelta::LineDelta(0.0, -1.0));
    assert!(app.scroll.glide.is_none());
    assert!(
        (scroll(&app) - (shown + notch)).abs() < 1e-6,
        "{} / {shown}",
        scroll(&app)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_centres_far_matches_and_keeps_near_ones_still() {
    let (mut app, dir) = long_file("find-centre");
    app.open_search(false);
    app.edit_field(|f| f.insert("item_40"));
    paint(&mut app);
    let visible = app.visible_lines() as f64;

    // 远处的匹配（`item_40` 在第 320 行）滚到编辑区正中，而不是刚刚露出的下边缘：按 0.4 到 0.6
    // 的屏内位置断言，留出预览留白与行高的余量。
    app.find_next(false);
    let line = 40 * 8;
    let row = scroll(&app);
    let at = (line as f64 - row) / visible;
    assert!((0.4..0.6).contains(&at), "匹配在 {at} 高处");

    // 匹配已可见时不滚动：`item_41` 在第 328 行，紧接上一处，仍在同一屏内。
    app.edit_field(|f| {
        f.select_all();
        f.insert("item_41")
    });
    let before = scroll(&app);
    app.find_next(false);
    assert_eq!(scroll(&app), before);

    // 首个可见位置设成第 328 行：下一处 `-> usize`（在 `item_41` 的开头）正好贴到编辑区顶部、
    // 被查找条遮住，视为不可见，编辑区向下滚一行使其露出。光标放在上一块（`item_40`）内，
    // 命中位置因此与光标分开。
    let doc = app.editor.active_mut().unwrap();
    doc.scroll_line = (41 * 8) as f64;
    doc.scroll_x = 0.0;
    app.edit_field(|f| {
        f.select_all();
        f.insert("-> usize")
    });
    let doc = app.editor.active_mut().unwrap();
    doc.selection = winc_core::Selection::point(doc.text().line_start(40 * 8 + 4));
    app.find_next(false);
    let doc = app.editor.active().unwrap();
    let (found, _) = doc.text().pos_to_line_col(doc.selection.from());
    assert_eq!(found, 41 * 8);
    assert!(scroll(&app) < found as f64 - 1.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn drag_select_keeps_scrolling_while_the_mouse_rests_outside() {
    let (mut app, dir) = long_file("drag-autoscroll");
    // 从第一行开始按住向下拖，鼠标停在编辑区下缘外 60 逻辑像素：开始持续滚动。
    let t = app.layout.text;
    app.on_mouse_move(t.x + 40.0, t.y + 40.0);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(t.x + 40.0, t.bottom() + 60.0);
    assert!(app.drag_autoscrolling());
    let first = scroll(&app);
    assert!(first > 0.0);

    // 鼠标不动但时间推移（距上次滚动 50 毫秒）：编辑区继续滚动，选区随之向下扩展。
    app.pointer.drag_scrolled_at = Some(std::time::Instant::now() - Duration::from_millis(50));
    app.continue_drag_scroll();
    let second = scroll(&app);
    assert!(second > first, "{first} → {second}");
    let head = app.editor.active().unwrap().selection.head;
    let (line, _) = app.editor.active().unwrap().text().pos_to_line_col(head);
    assert!(line as f64 >= second);

    // 鼠标回到编辑区内时停止滚动。
    app.on_mouse_move(t.x + 40.0, t.y + 100.0);
    assert!(!app.drag_autoscrolling());
    assert!(app.pointer.drag_scrolled_at.is_none());
    app.on_mouse_up(MouseButton::Left);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归：从外部打开文件后窗口持有焦点，但最后收到的焦点事件是失去焦点，按键时不显示光标。
#[test]
fn input_to_an_unfocused_window_brings_back_the_caret() {
    let dir = sample_folder("focus-from-input");
    let path = dir.join("a.txt");
    std::fs::write(&path, "one\ntwo\n").unwrap();
    let mut app = app_with(&path, false);
    // 焦点在别处或窗口不在前台时，编辑区按无焦点绘制（选区变淡、当前行不高亮）。
    app.focus = Focus::Tree;
    app.window.focused = true;
    assert!(!app.editor_focused());
    app.focus = Focus::Editor;
    app.window.focused = false;
    assert!(!app.editor_focused());
    app.notice_focus_from_input();
    assert!(app.window.focused && app.editor_focused());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归：跳转的平滑滚动进行中点击编辑区，光标落在屏幕上指针下的行，而不是滚动结束后在该处的行。
#[test]
fn a_click_during_a_glide_lands_on_the_line_under_the_pointer() {
    let (mut app, dir) = long_file("glide-click");
    let target = 300.0;
    app.set_active_scroll(target);
    let glide = ScrollGlide {
        doc: app.editor.active().unwrap().id,
        from: 0.0,
        clock: Clock::frozen(SCROLL_GLIDE / 2, SCROLL_GLIDE),
    };
    let shown = glide.shown(target);
    app.scroll.glide = Some(glide);

    // 点在文本区第 3 个显示行的中间。
    let text = app.layout.text;
    let lh = app.fonts.line_height;
    app.on_mouse_move(text.x + 40.0, text.y + 2.5 * lh);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_up(MouseButton::Left);

    assert!(app.scroll.glide.is_none());
    assert_eq!(scroll(&app), shown);
    let doc = app.editor.active().unwrap();
    let (line, _) = doc.text().pos_to_line_col(doc.selection.head);
    assert_eq!(line, (shown + 2.5).floor() as usize);
    let _ = std::fs::remove_dir_all(&dir);
}
