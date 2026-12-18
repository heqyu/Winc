//! 工程只读（`.winc/config.json` 的 `files.readOnly`）：默认关闭，开启后打开工程内的已有文件
//! 默认只读；Ctrl+N 新建的未命名文件仍可写。

use std::time::{Duration, Instant};

use winc_editor::Document;
use winc_i18n::t;

use super::*;

/// 收下后台读取的结果，直到当前标签读好。
fn wait_loaded(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.editor.active().is_some_and(Document::is_pending) {
        assert!(Instant::now() < deadline, "读取没有完成");
        std::thread::sleep(Duration::from_millis(5));
        app.poll_loads();
    }
}

/// 在 `dir` 下写工程配置，并重新读取工程只读设置。
fn write_project_config(dir: &Path, body: &str) {
    let path = winc_config::project_config_path(dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
}

/// 默认关闭：没有配置或有配置但未写 `files.readOnly` 时，打开工程内的文件可以编辑。
#[test]
fn project_read_only_is_off_by_default() {
    let dir = sample_folder("project-read-only-default");
    let existing = dir.join("src/main.rs");
    write_project_config(&dir, r#"{"format":{"onSave":false}}"#);
    let mut app = app_with(&dir, false);
    app.refresh_project_read_only();
    app.open_path(&existing);
    wait_loaded(&mut app);
    let doc = app.editor.active().unwrap();
    assert!(doc.readonly_reason().is_none());
    assert!(!doc.is_locked());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 开启 `files.readOnly` 后，工程内已有的文件打开默认只读；Ctrl+N 的新建未命名文件仍可编辑。
#[test]
fn project_read_only_locks_existing_files_but_new_untitled_stays_writable() {
    let dir = sample_folder("project-read-only-on");
    let existing = dir.join("src/main.rs");
    write_project_config(&dir, r#"{"files":{"readOnly":true}}"#);
    let mut app = app_with(&dir, false);
    app.refresh_project_read_only();
    assert!(app.editor.project_read_only());

    app.open_path(&existing);
    wait_loaded(&mut app);
    let doc = app.editor.active().unwrap();
    assert!(doc.is_locked());
    assert!(doc.is_project_locked());
    assert_eq!(
        doc.readonly_reason(),
        Some(t!("editor-readonly-project"))
    );

    // Ctrl+N 新建未命名文件：可编辑，输入后仍为可写状态。
    app.new_file();
    let untitled = app.editor.active().unwrap();
    assert!(!untitled.is_locked());
    assert!(!untitled.is_project_locked());
    assert!(untitled.readonly_reason().is_none());
    app.run(Command::Insert("新内容".into()));
    assert!(app.editor.active().unwrap().is_dirty());
    assert!(!app.editor.active().unwrap().is_locked());

    // 工程内已有文件只读时拒绝编辑命令，内容不变。
    app.activate_tab(0);
    let before = app.editor.active().unwrap().text().rope().unwrap().to_string();
    app.run(Command::Insert("不应写入".into()));
    assert_eq!(
        app.editor.active().unwrap().text().rope().unwrap().to_string(),
        before
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 关闭 `files.readOnly` 后新打开的文件可以编辑；已打开的只读文件解除工程只读。
#[test]
fn turning_project_read_only_off_releases_files() {
    let dir = sample_folder("project-read-only-off");
    let existing = dir.join("src/main.rs");
    write_project_config(&dir, r#"{"files":{"readOnly":true}}"#);
    let mut app = app_with(&dir, false);
    app.refresh_project_read_only();
    app.open_path(&existing);
    wait_loaded(&mut app);
    assert!(app.editor.active().unwrap().is_locked());

    write_project_config(&dir, r#"{"files":{"readOnly":false}}"#);
    app.refresh_project_read_only();
    assert!(!app.editor.project_read_only());
    let doc = app.editor.active().unwrap();
    assert!(!doc.is_locked());
    assert!(doc.readonly_reason().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
