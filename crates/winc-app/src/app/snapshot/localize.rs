//! 本地化提示的测试：表由项目扩展指出的文件读入、改了表按修改时间重读，提示按当前的文字算，
//! 「同步本地化注释」把译文写进行尾的注释。

use super::*;
use winc_config::{Json, SyncScope};
use winit::event::Ime;

/// 建一个工程：`.winc/ext.json` 开启 `localize`（表放在工程的上一层，`csv` 写 `../…`），并加上
/// 「同步本地化注释」的两条命令；工程里的 `a.lua` 有三行——函数调用的 ID、变量名的 ID，和一行
/// 注释里的 ID。返回界面、工程的目录和表。
fn project(name: &str) -> (App, PathBuf, PathBuf) {
    let dir = winc_config::files::canonicalize(sample_folder(name)).unwrap();
    std::fs::create_dir_all(dir.join(".winc")).unwrap();
    let table = dir.parent().unwrap().join(format!("{name}-loc.csv"));
    std::fs::write(&table, ",TextValue\r\n123456,体力不足\r\n654321,确认\r\n").unwrap();
    let csv = format!("../{}", table.file_name().unwrap().to_string_lossy());
    let string = |text: &str| Json::String(text.to_owned());
    let lua = Json::object([("languages", Json::Array(vec![string("lua")]))]);
    let ext = Json::object([
        ("localize", Json::object([("csv", string(&csv))])),
        (
            "commands",
            Json::Array(vec![
                Json::object([
                    ("name", string("同步行")),
                    ("when", lua.clone()),
                    ("sync", string("line")),
                ]),
                Json::object([
                    ("name", string("同步文件")),
                    ("when", lua),
                    ("sync", string("file")),
                ]),
            ]),
        ),
    ]);
    std::fs::write(winc_config::project_ext_path(&dir), ext.compact()).unwrap();
    std::fs::write(
        dir.join("a.lua"),
        "local a = GetLocalizeResStr(123456)\nself.txtTitle = 654321\nlocal b = 1 -- GetLocalizeResStr(123456)\n",
    )
    .unwrap();
    (app_with(&dir, false), dir, table)
}

/// 打开工程里的 `a.lua`。
fn open(app: &mut App, dir: &Path) {
    app.open_path(&dir.join("a.lua"));
}

/// 当前文档的全部文字。
fn text(app: &App) -> String {
    let doc = app.editor.active().unwrap();
    doc.text_range(0, doc.text().end_pos()).unwrap()
}

#[test]
fn hints_follow_the_table_and_the_document() {
    let (mut app, dir, table) = project("localize-hints");
    open(&mut app, &dir);
    app.localize_tick();
    let doc = app.editor.active().unwrap();
    assert_eq!(app.localize_hint(doc, 0).as_deref(), Some("体力不足"));
    assert_eq!(app.localize_hint(doc, 1).as_deref(), Some("确认"));
    assert_eq!(app.localize_hint(doc, 2), None, "注释里的 ID 不提示");
    // 绘制一遍：行尾写提示。
    paint(&mut app);

    // 表变了：下一帧按新的表（文件的修改时间和大小都变了）。
    std::fs::write(&table, ",TextValue\r\n123456,元气不足\r\n654321,确认\r\n").unwrap();
    app.localize_tick();
    assert_eq!(
        app.localize_hint(app.editor.active().unwrap(), 0)
            .as_deref(),
        Some("元气不足")
    );

    // 编辑之后按新的文字算：在文件末尾补一行用到第 2 条的命令。
    let end = app.editor.active().unwrap().text().end_pos();
    app.select(end, end);
    app.on_ime(Ime::Commit(
        "\nlocal c = GetLocalizeResStr(654321)".to_owned(),
    ));
    app.localize_tick();
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().line_count(), 5);
    assert_eq!(app.localize_hint(doc, 4).as_deref(), Some("确认"));
    paint(&mut app);
}

#[test]
fn hints_are_off_without_the_localize_section() {
    let (mut app, dir, _) = project("localize-off");
    // 把 `localize` 一节去掉：规则跟着项目扩展一起消失。
    std::fs::write(winc_config::project_ext_path(&dir), "{}").unwrap();
    open(&mut app, &dir);
    app.localize_tick();
    assert!(app.localize_hint(app.editor.active().unwrap(), 0).is_none());
}

#[test]
fn sync_writes_the_comments_and_counts_the_lines() {
    let (mut app, dir, _) = project("localize-sync");
    open(&mut app, &dir);
    // 第一行已有旧注释：整段换掉；第二行没有注释：行尾补上；第三行的 ID 在注释里、末尾的空行：
    // 跳过。
    assert_eq!(
        app.sync_localize_comments(SyncScope::File).unwrap(),
        (2, 0, 2)
    );
    assert_eq!(
        text(&app),
        "local a = GetLocalizeResStr(123456) -- 体力不足\nself.txtTitle = 654321 -- 确认\nlocal b = 1 -- GetLocalizeResStr(123456)\n"
    );
    assert!(app.editor.active().unwrap().is_dirty());
    // 再同步一次：都已是最新，不改动。
    assert_eq!(
        app.sync_localize_comments(SyncScope::File).unwrap(),
        (0, 2, 2)
    );
    // 注释和提示的译文一致时不再显示提示。
    assert!(app.localize_hint(app.editor.active().unwrap(), 0).is_none());
}

#[test]
fn sync_only_the_current_line() {
    let (mut app, dir, _) = project("localize-sync-line");
    open(&mut app, &dir);
    // 光标放在第 2 行（行号从 0 起）中间。
    let start = app.editor.active().unwrap().text().line_start(1);
    app.select(start + 4, start + 4);
    assert_eq!(
        app.sync_localize_comments(SyncScope::Line).unwrap(),
        (1, 0, 0)
    );
    assert_eq!(
        text(&app),
        "local a = GetLocalizeResStr(123456)\nself.txtTitle = 654321 -- 确认\nlocal b = 1 -- GetLocalizeResStr(123456)\n"
    );
}

#[test]
fn sync_runs_from_the_palette() {
    let (mut app, dir, _) = project("localize-sync-palette");
    open(&mut app, &dir);
    app.open_palette();
    app.overlays.picker.input.set_text(">同步文件");
    app.palette_refresh();
    let selected = (app.overlays.picker.hits.iter())
        .position(|&hit| app.project_palette_title(hit).is_some())
        .expect("面板里有同步命令");
    app.overlays.picker.selected = selected;
    app.palette_accept();
    assert_eq!(
        text(&app),
        "local a = GetLocalizeResStr(123456) -- 体力不足\nself.txtTitle = 654321 -- 确认\nlocal b = 1 -- GetLocalizeResStr(123456)\n"
    );
    assert!(app.notices.top().is_some(), "写完后角落里有提示");
}
