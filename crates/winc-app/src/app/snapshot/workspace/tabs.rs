//! 标签栏的测试：按序号与最近使用切换、拖动调整顺序、把未命名文档拖到文件树上另存、多选与关闭、
//! 双击关闭、窗口变窄时留住当前标签，以及图片和 SVG 的预览标签。

use super::*;

/// 返回第 `index` 个标签（从 0 起）内的一点：距标签左边缘 20 逻辑像素，垂直居中。
fn tab_point(app: &App, index: usize) -> (f32, f32) {
    let rect = app.hits.tabs.iter().find(|h| h.index == index).unwrap().tab;
    (rect.x + 20.0, rect.y + rect.h / 2.0)
}

/// 未命名文档的标签拖到文件树中的目录上松开：在该目录中插入填好名字的输入行，确认后文档保存为
/// 该目录中的新文件，仍是原来的标签。
#[test]
fn dropping_an_untitled_tab_on_a_folder_saves_it_there() {
    let dir = search_folder("tabs-save-drop");
    let mut app = app_with(&dir, false);
    app.new_file();
    app.run(winc_editor::Command::Insert("draft".into()));
    let id = app.editor.active().unwrap().id;
    paint(&mut app);
    let (x, y) = tab_point(&app, 0);
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    let (x, y) = tree_row_center(&app, 0);
    app.on_mouse_move(x, y);
    app.on_mouse_up(MouseButton::Left);
    let src = dir.join("src");
    let input = app.panels.name_input.as_ref().unwrap();
    assert_eq!((&input.dir, input.field.text()), (&src, "untitled.txt"));

    app.submit_name_input();
    let path = src.join("untitled.txt");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "draft");
    let doc = app.editor.document(id).unwrap();
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    assert!(!doc.is_dirty());
    assert_eq!(app.editor.tab_count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn emptied_drafts_close_without_a_save_prompt() {
    use crate::keymap::Action;

    for action in [
        Action::CloseTab,
        Action::CloseAllTabs,
        Action::CloseWindow,
        Action::Quit,
    ] {
        let mut app = blank_app(false);
        app.config.hot_exit = Some(false);
        app.new_file();
        app.run(Command::Insert("草稿".into()));
        assert!(app.editor.active().unwrap().is_dirty());
        app.run(Command::SelectAll);
        app.run(Command::Backspace { word: false });
        assert!(!app.editor.active().unwrap().is_dirty());
        assert!(app.run_action(action));
        assert!(app.closing.prompt.is_none(), "{action:?}");
        assert!(app.editor.documents.is_empty() || app.closing.quit_requested);
    }
}

/// 开启「关闭标签页时放弃修改」后关闭标签不询问、不写盘，退出仍然询问。
#[test]
fn closing_a_tab_discards_edits_only_when_enabled() {
    let dir = sample_folder("close-discard");
    let file = dir.join("a.txt");
    std::fs::write(&file, "a\n").unwrap();
    let mut app = app_with(&file, false);
    app.config.close_without_saving = Some(true);
    app.config.hot_exit = Some(false);
    app.run(winc_editor::Command::Insert("x".into()));
    app.close_tab(app.editor.active.unwrap());
    assert!(app.closing.prompt.is_none() && app.editor.documents.is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "a\n");

    app.open_path(&file);
    app.run(winc_editor::Command::Insert("x".into()));
    app.request_close(crate::app::lifecycle::closing::CloseRequest::Quit);
    assert!(app.closing.prompt.is_some() && !app.closing.quit_requested);
    let _ = std::fs::remove_dir_all(&dir);
}

fn names(app: &App) -> Vec<String> {
    app.editor
        .documents
        .iter()
        .map(|d| d.name().into_owned())
        .collect()
}

/// 固定标签：移到最前面，仍是当前标签；「关闭全部」保留固定的标签，关闭命令也不能关掉它。
#[test]
fn pinning_a_tab_keeps_it_first_and_out_of_bulk_close() {
    use crate::keymap::Action;

    let dir = search_folder("tabs-pin");
    let mut app = app_with(&dir, false);
    for name in ["src/main.rs", "src/config.rs", "Cargo.toml"] {
        app.open_path(&dir.join(name));
    }
    paint(&mut app);
    assert_eq!(names(&app), ["main.rs", "config.rs", "Cargo.toml"]);

    // 当前是最后打开的 Cargo.toml：固定后移到最前面，仍是当前标签。
    app.run_action(Action::PinTab);
    assert_eq!(names(&app), ["Cargo.toml", "main.rs", "config.rs"]);
    assert_eq!(app.editor.active().unwrap().name(), "Cargo.toml");
    assert!(app.editor.documents[0].pinned);
    // 命令面板只列出当前状态下可用的那一个。
    assert!(!app.action_available(Action::PinTab));
    assert!(app.action_available(Action::UnpinTab));

    // 再固定 main.rs：排在已有固定标签之后。
    app.activate_tab(1);
    app.run_action(Action::PinTab);
    assert_eq!(names(&app), ["Cargo.toml", "main.rs", "config.rs"]);

    // 关闭全部：未固定的 config.rs 关掉，固定的两个保留。
    app.run_action(Action::CloseAllTabs);
    assert_eq!(names(&app), ["Cargo.toml", "main.rs"]);
    // 快捷键、中键、双击关闭同样关不掉固定的标签。
    app.close_tab(0);
    assert_eq!(names(&app), ["Cargo.toml", "main.rs"]);

    // 取消固定后落到未固定区的开头，可以正常关闭。
    app.run_action(Action::UnpinTab);
    assert_eq!(app.editor.active().unwrap().name(), "main.rs");
    assert!(!app.editor.documents[1].pinned);
    assert_eq!(names(&app), ["Cargo.toml", "main.rs"]);
    app.run_action(Action::CloseTab);
    assert_eq!(names(&app), ["Cargo.toml"]);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 标签放不下时固定标签留在左端，不随横向滚动移出视野；右端是图钉，点击取消固定。
#[test]
fn pinned_tabs_stay_at_the_left_when_the_bar_scrolls() {
    use crate::app::TabPart;
    use crate::keymap::Action;

    let dir = sample_folder("tabs-pin-scroll");
    let files: Vec<PathBuf> = (0..14)
        .map(|i| dir.join(format!("a_fairly_long_file_name_{i}.txt")))
        .collect();
    for file in &files {
        std::fs::write(file, "x\n").unwrap();
    }
    let mut app = app_with(&files[0], false);
    // 固定第一个文件，再打开其余的标签；当前标签是最后打开的。
    app.run_action(Action::PinTab);
    for file in &files[1..] {
        app.open_path(file);
    }
    paint(&mut app);
    app.frame.renderer = Some(offscreen(&app, (700.0, 820.0), SCALE));
    paint(&mut app);

    // 当前标签在右端，标签栏已滚动；固定的标签仍在最左边、完整可见。
    assert!(app.tabs.scroll > 0.0);
    let pinned = app.hits.tabs.iter().find(|h| h.index == 0).unwrap();
    assert_eq!(pinned.tab.x, app.tabs.view.x);
    assert!(pinned.tab.right() <= app.tabs.view.right());
    let body = (pinned.tab.x + 20.0, pinned.tab.y + pinned.tab.h / 2.0);
    assert_eq!(app.tab_at(body.0, body.1), Some((0, TabPart::Body)));
    let control = pinned.control;
    let pin = (control.x + control.w / 2.0, control.y + control.h / 2.0);
    assert_eq!(app.tab_at(pin.0, pin.1), Some((0, TabPart::Pin)));

    // 点击图钉取消固定。
    click(&mut app, pin);
    assert!(!app.editor.documents[0].pinned);
    assert_eq!(
        names(&app)[0],
        files[0].file_name().unwrap().to_string_lossy()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归：标签放不下时窗口变窄，当前标签仍在可见范围内，不被右端让出空间的按钮挤出去。
#[test]
fn narrowing_the_window_keeps_the_active_tab_in_view() {
    let dir = sample_folder("tab-narrow");
    let files: Vec<PathBuf> = (0..14)
        .map(|i| dir.join(format!("a_fairly_long_file_name_{i}.txt")))
        .collect();
    for file in &files {
        std::fs::write(file, "x\n").unwrap();
    }
    let mut app = app_with(&files[0], false);
    for file in &files[1..] {
        app.open_path(file);
    }
    paint(&mut app);
    let in_view = |app: &App| {
        let active = app.editor.active.unwrap();
        let hit = app.hits.tabs.iter().find(|h| h.index == active);
        hit.is_some_and(|h| h.tab.x >= app.tabs.view.x && h.tab.right() <= app.tabs.view.right())
    };
    assert!(in_view(&app));

    app.frame.renderer = Some(offscreen(&app, (700.0, 820.0), SCALE));
    paint(&mut app);
    assert!(in_view(&app));
    let _ = std::fs::remove_dir_all(&dir);
}
