//! 项目扩展（`.winc/ext.json`）的测试：链接规则识别文字并跳到文件的指定行，命令按作用的文件出现
//! 在右键菜单里，拷贝的「新建」模式和执行命令先经确认。

use super::*;
use crate::app::input::context_menu::MenuEntry;
use winc_config::Json;
use winit::keyboard::{Key, NamedKey};

/// 把光标放在当前文档中 `text` 第一次出现处之后 `offset` 个字符的位置。
fn caret_at(app: &mut App, text: &str, offset: usize) {
    let all = app
        .editor
        .active()
        .unwrap()
        .text_range(0, usize::MAX)
        .unwrap();
    let at = all.find(text).unwrap();
    let pos = all[..at].chars().count() + offset;
    app.select(pos, pos);
}

/// 当前打开的右键菜单里的项目命令：各条命令在规则文件中的序号。
fn project_commands(app: &App) -> Vec<usize> {
    menu_commands(app)
        .into_iter()
        .filter_map(|(command, _)| match command {
            MenuCommand::Project(index) => Some(index),
            _ => None,
        })
        .collect()
}

/// 建一个项目并打开它：`.winc/ext.json` 的内容是 `ext`（参数是项目旁边的一个目录，可以往里面
/// 拷贝），`Lua/Module/A.lua` 是三行文字，`trace.log` 提到它和两个不存在的文件。返回界面、项目的
/// 目录和那个可以拷贝进去的目录。
fn project(name: &str, ext: impl FnOnce(&Path) -> Json) -> (App, PathBuf, PathBuf) {
    let dir = winc_config::files::canonicalize(sample_folder(name)).unwrap();
    std::fs::create_dir_all(dir.join(".winc")).unwrap();
    std::fs::create_dir_all(dir.join("Lua/Module")).unwrap();
    std::fs::write(
        dir.join("Lua/Module/A.lua"),
        "local a = 1\nlocal b = 2\nlocal c = 3\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("trace.log"),
        "stack Lua/Module/A.lua:2: in function\nstack Lua/Missing.lua:9: gone\n--story=13941086 修复登录\n",
    )
    .unwrap();
    let outside = dir.parent().unwrap().join(format!("{name}-outside"));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::write(winc_config::project_ext_path(&dir), ext(&outside).compact()).unwrap();
    (app_with(&dir, false), dir, outside)
}

/// 规则文件的内容：五条拷贝到 `outside/Lua` 的命令——只对 Lua 文件的「新建」（名字是 `first`，
/// 标签栏、文件树和编辑区的菜单里都有）、「合并」（标签栏和文件树）、只在文件树里的「合并」、只在
/// 命令面板里的「只在面板」，以及不作用在文件上（只用 `{root}`）的「拉取日志」。
fn commands(outside: &Path, first: &str) -> Json {
    let string = |text: &str| Json::String(text.to_owned());
    let copy = |mode: &str| {
        Json::object([
            ("to", string(&outside.to_string_lossy())),
            ("keep", string("Lua")),
            ("mode", string(mode)),
            ("reveal", Json::Bool(false)),
        ])
    };
    let menus = |names: &[&str]| Json::Array(names.iter().map(|name| string(name)).collect());
    Json::object([(
        "commands",
        Json::Array(vec![
            Json::object([
                ("name", string(first)),
                (
                    "when",
                    Json::object([("languages", Json::Array(vec![string("lua")]))]),
                ),
                ("menus", menus(&["tab", "tree", "editor"])),
                ("copy", copy("new")),
            ]),
            Json::object([
                ("name", string("合并")),
                ("menus", menus(&["tab", "tree"])),
                ("copy", copy("merge")),
            ]),
            Json::object([
                ("name", string("只在文件树")),
                ("menus", menus(&["tree"])),
                ("copy", copy("merge")),
            ]),
            Json::object([("name", string("只在面板")), ("copy", copy("merge"))]),
            // 写到标签栏的菜单里也不列：它不作用在文件上。
            Json::object([
                ("name", string("拉取日志")),
                ("menus", menus(&["tab"])),
                ("run", string("echo {root} 拉取日志")),
            ]),
        ]),
    )])
}

/// 规则文件的内容：一条执行命令的「推送命令」，用到全部占位符。
fn run_command() -> Json {
    Json::object([(
        "commands",
        Json::Array(vec![Json::object([
            ("name", Json::String("推送命令".to_owned())),
            ("menus", Json::Array(vec![Json::String("tab".to_owned())])),
            (
                "run",
                Json::String(
                    "echo \"{file}\" {relativeDir} {relative} {name} {line}:{column} [{selected}] {root}"
                        .to_owned(),
                ),
            ),
        ])]),
    )])
}

/// 读回 `path` 的内容。
fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// 在标签 `id` 的右键菜单里执行第 `index` 条项目命令。
fn run(app: &mut App, id: DocumentId, index: usize) {
    app.open_context_menu(MenuTarget::Tab(id), (0.0, 0.0));
    app.run_menu_command(MenuCommand::Project(index));
}

/// 返回刚打开 `path` 的标签的标识。
fn open(app: &mut App, path: &Path) -> DocumentId {
    app.open_path(path);
    app.editor.active().unwrap().id
}

#[test]
fn project_link_rules_open_the_file_at_the_line() {
    let ext = Json::parse(
        r#"{
            "links": [
                { "pattern": "(\\S+\\.lua):(\\d+):", "file": "{1}", "line": "{2}" },
                { "pattern": "--(story|bug)=(\\d+)", "url": "https://tapd.woa.com/r/t?id={2}&type={1}" }
            ]
        }"#,
    )
    .unwrap();
    let (mut app, dir, _) = project("project-ext-links", |_| ext);
    let log = dir.join("trace.log");
    let lua = dir.join("Lua/Module/A.lua");
    let lua_text = lua.to_string_lossy().into_owned();
    let log_id = open(&mut app, &log);

    // 打开目录后的第一次操作就是右键：菜单的第一项已经是「打开链接」。
    caret_at(&mut app, "A.lua:2:", 2);
    app.open_context_menu(MenuTarget::Editor(log_id), (0.0, 0.0));
    assert_eq!(menu_commands(&app)[0].0, MenuCommand::OpenLink);
    app.overlays.context_menu = None;

    // 指向存在的文件：地址是这个文件，并带着行号；打开后跳到那一行。
    let link = app.link_at_caret().unwrap();
    assert_eq!(link.url.as_deref(), Some(lua_text.as_str()));
    assert_eq!(link.line, Some(2));
    assert!(app.open_link_at_caret());
    let active = app.editor.active().unwrap();
    assert_eq!(active.path.as_deref(), Some(lua.as_path()));
    assert_eq!(active.text().line_of(active.selection.head), 1);

    // 指向网址的规则：地址里填入了捕获组，没有行号。
    open(&mut app, &log);
    caret_at(&mut app, "--story=13941086", 4);
    let link = app.link_at_caret().unwrap();
    assert_eq!(
        link.url.as_deref(),
        Some("https://tapd.woa.com/r/t?id=13941086&type=story")
    );
    assert_eq!(link.line, None);

    // 文件不存在、文字不在匹配上：都不是链接。
    caret_at(&mut app, "Missing.lua:9:", 3);
    assert!(app.link_at_caret().is_none());
    caret_at(&mut app, "stack", 1);
    assert!(app.link_at_caret().is_none());

    // 规则文件改了以后按新的内容识别。
    std::fs::write(winc_config::project_ext_path(&dir), "{}").unwrap();
    app.load_project_ext();
    open(&mut app, &log);
    caret_at(&mut app, "A.lua:2:", 2);
    assert!(app.link_at_caret().is_none());
}

/// 按住修饰键时鼠标下命中的文字记下来（绘制下划线）；规则文件是打开目录之后才写的，随鼠标
/// 移动读到，不用重开目录。
#[test]
fn rules_written_while_the_folder_is_open_show_on_hover() {
    use winit::keyboard::ModifiersState;
    let (mut app, dir, _) = project("project-ext-hover", |_| Json::parse("{}").unwrap());
    app.pointer.modifiers = if cfg!(target_os = "macos") {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    // 鼠标停在第一行第 `cell` 格中间时记下的链接：它的文字和行号。
    let pointed = |app: &mut App, cell: usize| {
        paint(app);
        let x = app.layout.text.x + app.text_pad() + (cell as f32 + 0.5) * app.metrics.cell;
        let y = app.layout.text.y + 0.5 * app.fonts.line_height;
        app.on_mouse_move(x, y);
        let doc = app.editor.active().unwrap();
        app.pointer
            .link
            .as_ref()
            .map(|link| (doc.text_range(link.from, link.to), link.line))
    };
    app.open_path(&dir.join("trace.log"));
    assert_eq!(pointed(&mut app, 12), None);

    std::fs::write(
        winc_config::project_ext_path(&dir),
        r#"{ "links": [ { "pattern": "(\\S+\\.lua):(\\d+):", "file": "{1}", "line": "{2}" } ] }"#,
    )
    .unwrap();
    assert_eq!(
        pointed(&mut app, 12),
        Some(("Lua/Module/A.lua:2:".to_owned().into(), Some(2)))
    );
    // 不在匹配上：没有链接。
    assert_eq!(pointed(&mut app, 2), None);
}

#[test]
fn project_commands_are_listed_for_the_files_they_apply_to() {
    let (mut app, dir, _) = project("project-ext-menus", |outside| commands(outside, "新建"));
    let lua = dir.join("Lua/Module/A.lua");
    let lua_id = open(&mut app, &lua);

    // 标签栏：Lua 文件有「新建」和「合并」，「只在文件树」「只在面板」不在；它们跟在一条分隔线之后。
    app.open_context_menu(MenuTarget::Tab(lua_id), (0.0, 0.0));
    assert_eq!(project_commands(&app), [0, 1]);
    let entries = &app.overlays.context_menu.as_ref().unwrap().entries;
    assert!(matches!(entries[entries.len() - 3], MenuEntry::Separator));
    let label = app.menu_label(MenuCommand::Project(0));
    assert_eq!(label.title, "新建");

    // 编辑区：只有写了 editor 的「新建」；其余没有写 editor 的不在。
    app.open_context_menu(MenuTarget::Editor(lua_id), (0.0, 0.0));
    assert_eq!(project_commands(&app), [0]);

    // 文件树：写了 tree 的「新建」「合并」和「只在文件树」。
    app.open_context_menu(MenuTarget::Tree(Some(lua.clone())), (0.0, 0.0));
    assert_eq!(project_commands(&app), [0, 1, 2]);

    // 其他语言的文件：只有不限语言、又写了标签栏的「合并」。
    let txt_id = open(&mut app, &dir.join("a.txt"));
    app.open_context_menu(MenuTarget::Tab(txt_id), (0.0, 0.0));
    assert_eq!(project_commands(&app), [1]);

    // 目录不是命令的作用对象。
    app.open_context_menu(MenuTarget::Tree(Some(dir.join("src"))), (0.0, 0.0));
    assert!(project_commands(&app).is_empty());
}

#[test]
fn project_commands_are_listed_in_the_command_palette() {
    let (mut app, dir, outside) =
        project("project-ext-palette", |outside| commands(outside, "新建"));
    // 还没有打开文件：只列出不作用在文件上的命令。
    app.open_palette();
    assert_eq!(palette_titles(&app), ["拉取日志"]);

    // Lua 文件：全部五条，按规则文件中的顺序接在面板自带的命令之后。
    let lua = dir.join("Lua/Module/A.lua");
    open(&mut app, &lua);
    app.open_palette();
    assert_eq!(
        palette_titles(&app),
        ["新建", "合并", "只在文件树", "只在面板", "拉取日志"]
    );
    // 查询按名字筛选。
    app.overlays.picker.input.set_text(">合并");
    app.palette_refresh();
    assert_eq!(palette_titles(&app), ["合并"]);

    // 从面板执行：作用于当前文件，和目标目录里已有的文件合并。
    std::fs::create_dir_all(outside.join("Lua/Module")).unwrap();
    std::fs::write(outside.join("Lua/Module/A.lua"), "old").unwrap();
    app.overlays.picker.input.set_text(">合并");
    app.palette_refresh();
    accept_first_project(&mut app);
    assert!(!app.overlays.picker.open);
    assert_eq!(read(&outside.join("Lua/Module/A.lua")), read(&lua));

    // 「只在面板」同样从面板执行，合并不需要确认。
    app.open_palette();
    app.overlays.picker.input.set_text(">只在面板");
    app.palette_refresh();
    accept_first_project(&mut app);
    assert!(app.overlays.alert.is_none());

    // 从面板执行「新建」同样先确认。
    app.open_palette();
    app.overlays.picker.input.set_text(">新建");
    app.palette_refresh();
    accept_first_project(&mut app);
    assert!(app.overlays.alert.is_some(), "「新建」第一次使用先确认");

    // 其他语言的文件：Lua 文件专属的「新建」不在，其余四条都在（菜单里的位置不影响面板）。
    open(&mut app, &dir.join("a.txt"));
    app.open_palette();
    assert_eq!(
        palette_titles(&app),
        ["合并", "只在文件树", "只在面板", "拉取日志"]
    );
}

/// 不作用在文件上的命令：没有打开文件时也从面板执行，命令行里只有工程根目录。
#[test]
fn global_commands_run_without_a_file() {
    let (mut app, dir, _) = project("project-ext-global", |outside| commands(outside, "新建"));
    // 还没打开任何文件：命令行里只有工程根目录。
    app.load_project_ext();
    assert_eq!(
        app.project_command_line(4, None),
        Some(format!("echo {} 拉取日志", dir.display()))
    );
    // 命令写到标签栏的菜单里也不列（它不作用在文件上）。
    open(&mut app, &dir.join("Lua/Module/A.lua"));
    let id = app.editor.active().unwrap().id;
    app.open_context_menu(MenuTarget::Tab(id), (0.0, 0.0));
    assert_eq!(project_commands(&app), [0, 1]);

    // 从面板执行：第一次先确认，同意后执行（测试里终端模块关着，只提示）。
    app.open_palette();
    app.overlays.picker.input.set_text(">拉取日志");
    app.palette_refresh();
    assert_eq!(palette_titles(&app), ["拉取日志"]);
    accept_first_project(&mut app);
    assert!(app.overlays.alert.is_some());
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_none());
    assert!(app.status.message.is_some());
}

/// 在命令面板里选中第一条项目命令并执行（面板自带的命令可能也匹配查询）。
fn accept_first_project(app: &mut App) {
    let selected = (app.overlays.picker.hits.iter())
        .position(|&hit| app.project_palette_title(hit).is_some())
        .expect("命令面板里有项目命令");
    app.overlays.picker.selected = selected;
    app.palette_accept();
}

/// 命令面板里的项目命令：返回 `(行号, 名字)`。
fn project_palette_rows(app: &App) -> Vec<(usize, String)> {
    (app.overlays.picker.hits.iter().copied())
        .filter_map(|hit| Some((hit, app.project_palette_title(hit)?)))
        .collect()
}

/// 命令面板里的项目命令的名字。
fn palette_titles(app: &App) -> Vec<String> {
    (project_palette_rows(app))
        .into_iter()
        .map(|(_, name)| name)
        .collect()
}

#[test]
fn copying_merges_and_the_new_mode_asks_once() {
    let (mut app, dir, outside) = project("project-ext-copy", |outside| commands(outside, "新建"));
    // 目标目录里已有的文件。
    std::fs::create_dir_all(outside.join("Lua/Module")).unwrap();
    std::fs::write(outside.join("Lua/Module/A.lua"), "old").unwrap();
    std::fs::write(outside.join("Lua/Stale.lua"), "stale").unwrap();
    let copied = read(&dir.join("Lua/Module/A.lua"));
    let lua_id = open(&mut app, &dir.join("Lua/Module/A.lua"));
    let target = outside.join("Lua/Module/A.lua");

    // 合并：直接拷贝，目标目录中的其他文件不动。
    run(&mut app, lua_id, 1);
    assert!(app.overlays.alert.is_none());
    assert_eq!(read(&target), copied);
    assert!(outside.join("Lua/Stale.lua").is_file());

    // 新建：这个项目还没有同意过，先弹确认框，目标目录不变。
    run(&mut app, lua_id, 0);
    assert!(app.overlays.alert.is_some());
    assert_eq!(read(&target), copied);
    // 取消：不动。
    assert!(app.alert_key(&Key::Named(NamedKey::Escape), false));
    assert!(app.overlays.alert.is_none());
    assert!(outside.join("Lua/Stale.lua").is_file());

    // 同意：目标目录清空后只留下这次拷入的文件。
    run(&mut app, lua_id, 0);
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_none());
    assert!(!outside.join("Lua/Stale.lua").exists());
    assert_eq!(read(&target), copied);

    // 命令的内容没变：不再询问。
    run(&mut app, lua_id, 0);
    assert!(app.overlays.alert.is_none());

    // 命令改了名字：重新询问。
    std::fs::write(
        winc_config::project_ext_path(&dir),
        commands(&outside, "新建（改）").compact(),
    )
    .unwrap();
    run(&mut app, lua_id, 0);
    assert!(app.overlays.alert.is_some());
}

/// 执行命令的命令：占位符换成文件和编辑区的信息，第一次使用先确认。测试里终端模块关着，命令
/// 不会真的执行。
#[test]
fn run_commands_fill_in_the_file_and_ask_first() {
    let (mut app, dir, _) = project("project-ext-run", |_| run_command());
    let lua = dir.join("Lua/Module/A.lua");
    let lua_id = open(&mut app, &lua);
    // 选中第一行的 `a = 1`，光标在选区末尾。
    app.select(6, 11);

    // 悬停提示就是这条命令。
    app.open_context_menu(MenuTarget::Tab(lua_id), (0.0, 0.0));
    assert_eq!(project_commands(&app), [0]);
    let label = app.menu_label(MenuCommand::Project(0));
    assert!(
        label
            .tooltip
            .as_deref()
            .is_some_and(|tip| tip.starts_with("echo "))
    );
    app.overlays.context_menu = None;

    // 占位符换成文件的信息、以 / 分隔的相对路径、选中的文字和光标的行号与列号。
    let line = app.project_command_line(0, Some(&lua)).unwrap();
    assert_eq!(
        line,
        format!(
            "echo \"{}\" Lua/Module Lua/Module/A.lua A.lua 1:12 [a = 1] {}",
            lua.display(),
            dir.display()
        )
    );
    // 文件没有在编辑区中开着：没有选中的文字，行号和列号是 1；在打开目录根下的文件没有相对目录。
    let txt = dir.join("a.txt");
    let line = app.project_command_line(0, Some(&txt)).unwrap();
    assert_eq!(
        line,
        format!(
            "echo \"{}\"  a.txt a.txt 1:1 [] {}",
            txt.display(),
            dir.display()
        )
    );

    // 第一次使用先弹确认框，上面写着命令；同意后执行。
    run(&mut app, lua_id, 0);
    let alert = app.overlays.alert.as_ref().unwrap();
    assert!(alert.message.contains("推送命令"));
    assert!(alert.detail.contains("echo \"{file}\""));
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_none());
    assert!(app.status.message.is_some(), "终端模块关着，命令没有执行");

    // 命令的内容没变：不再询问。
    app.status.message = None;
    run(&mut app, lua_id, 0);
    assert!(app.overlays.alert.is_none());
    assert!(app.status.message.is_some());
}

#[test]
fn commands_that_cannot_be_used_are_skipped() {
    let dir = winc_config::files::canonicalize(sample_folder("project-ext-skipped")).unwrap();
    let outside = dir.parent().unwrap().join("project-ext-outside");
    std::fs::create_dir_all(dir.join(".winc")).unwrap();
    let ext = Json::parse(&format!(
        r#"{{
            "links": [{{ "pattern": "(", "file": "a.txt" }}],
            "commands": [
                {{ "name": "相对路径", "copy": {{ "to": "outside", "keep": "Lua" }} }},
                {{ "name": "没有 keep 的新建", "copy": {{ "to": "D:/outside", "mode": "new" }} }},
                {{ "name": "占位符写错", "run": "echo {{fiile}}" }},
                {{ "name": "可用", "copy": {{ "to": {}, "keep": "Lua", "reveal": false }} }}
            ]
        }}"#,
        Json::String(outside.to_string_lossy().into_owned()).compact()
    ))
    .unwrap();
    std::fs::write(winc_config::project_ext_path(&dir), ext.compact()).unwrap();
    let mut app = app_with(&dir, false);

    // 写法有问题的四项跳过，可用的那一条排在命令面板里项目命令的第一位。
    open(&mut app, &dir.join("a.txt"));
    app.open_palette();
    assert_eq!(palette_titles(&app), ["可用"]);
    // 跳过了四项，角落里有提示。
    assert!(app.notices.top().is_some());
}
