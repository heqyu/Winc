//! 项目扩展的单元测试：规则里的捕获组、命令的写法、拷贝时文件的位置和目标目录的变化。

use std::path::Path;

use regex::Regex;
use winc_config::{Copy, CopyMode, Menu, Op, ProjectCommand};

use super::commands::{copy_files, overlaps, plan, relative};
use super::{
    columns, expand, group, project_palette_command, project_palette_hit, unknown_placeholder,
};

#[test]
fn palette_rows_follow_the_builtin_commands_and_plugins() {
    let builtin = crate::app::palette().len();
    // 插件条目多少随查询与已装插件变化，项目命令一律排在它们后面。
    let base = builtin + 4;
    assert_eq!(project_palette_hit(base, 0), base);
    assert_eq!(project_palette_command(base, base), Some(0));
    assert_eq!(project_palette_command(base, base + 3), Some(3));
    assert_eq!(project_palette_command(base, 0), None);
    assert_eq!(project_palette_command(base, builtin), None);
    assert_eq!(project_palette_command(base, base - 1), None);
}

#[test]
fn commands_without_file_placeholders_do_not_need_a_file() {
    let opened = absolute("work/game");
    let root = Path::new(&opened);
    let running = |line: &str| ProjectCommand {
        name: "拉取日志".to_owned(),
        languages: None,
        menus: vec![],
        op: Op::Run(line.to_owned()),
    };
    let needs_file = |line: &str| plan(&running(line), root).unwrap().needs_file();
    // 不用占位符、只用 {root} 的命令不作用在文件上。
    assert!(!needs_file("echo hello"));
    assert!(!needs_file(
        "adb pull /sdcard/a.log \"$USERPROFILE/Desktop/a.log\""
    ));
    assert!(!needs_file("python3 tools/x.py \"{root}\""));
    // 用了文件的信息的命令作用在文件上。
    assert!(needs_file("adb push \"{file}\" /sdcard/a"));
    assert!(needs_file("echo {relative}"));
    assert!(needs_file("echo {selected}"));
    // 拷贝总是作用在文件上。
    let copy = plan(
        &copying(&absolute("deploy"), Some("Lua"), CopyMode::Merge),
        root,
    )
    .unwrap();
    assert!(copy.needs_file());
}

/// 用 `to`、`keep` 和 `mode` 写成的一条拷贝命令。
fn copying(to: &str, keep: Option<&str>, mode: CopyMode) -> ProjectCommand {
    ProjectCommand {
        name: "拷贝".to_owned(),
        languages: None,
        menus: vec![Menu::Tab],
        op: Op::Copy(Copy {
            to: to.to_owned(),
            keep: keep.map(str::to_owned),
            mode,
            reveal: false,
        }),
    }
}

/// 测试用的绝对路径：`D:\…` 或 `/…`。
fn absolute(rest: &str) -> String {
    if cfg!(windows) {
        format!("D:\\{}", rest.replace('/', "\\"))
    } else {
        format!("/{rest}")
    }
}

#[test]
fn capture_groups_fill_the_template() {
    let regex = Regex::new(r"(\S+\.lua):(\d+):").unwrap();
    let caps = regex.captures("Module/A.lua:12: in function").unwrap();
    let groups = |template| expand(template, |name| group(name, &caps));
    assert_eq!(groups("{1}").as_deref(), Some("Module/A.lua"));
    assert_eq!(groups("{0}").as_deref(), Some("Module/A.lua:12:"));
    assert_eq!(groups("{2}").as_deref(), Some("12"));
    assert_eq!(
        groups("https://example.com/{2}&t={1}").as_deref(),
        Some("https://example.com/12&t=Module/A.lua")
    );
    // 没有花括号的文字原样返回；花括号里不是捕获组的序号时也原样保留。
    assert_eq!(groups("plain").as_deref(), Some("plain"));
    assert_eq!(groups("{id}/{2}").as_deref(), Some("{id}/12"));
    assert_eq!(groups("{2}}").as_deref(), Some("12}"));
    // 没有这个捕获组时这一处匹配不算链接。
    assert_eq!(groups("{9}"), None);
    let optional = Regex::new("(a)(b)?").unwrap();
    let caps = optional.captures("a").unwrap();
    let groups = |template| expand(template, |name| group(name, &caps));
    assert_eq!(groups("{1}").as_deref(), Some("a"));
    assert_eq!(groups("{2}"), None);
}

#[test]
fn placeholders_are_checked_against_the_known_names() {
    let known = ["file", "relativeDir"];
    assert_eq!(
        unknown_placeholder("adb push \"{file}\" {relativeDir}", &known),
        None
    );
    assert_eq!(unknown_placeholder("echo 没有占位符", &known), None);
    assert_eq!(
        unknown_placeholder("echo {file} {fiile} {other}", &known).as_deref(),
        Some("other")
    );
    // 没有右花括号的文字不算占位符。
    assert_eq!(unknown_placeholder("echo {file", &known), None);
}

#[test]
fn run_commands_may_only_use_known_placeholders() {
    let opened = absolute("work/game");
    let root = Path::new(&opened);
    let running = |line: &str| ProjectCommand {
        name: "推送".to_owned(),
        languages: None,
        menus: vec![Menu::Tab],
        op: Op::Run(line.to_owned()),
    };
    assert!(plan(&running("adb push \"{file}\" /sdcard/Lua/{relative}"), root).is_ok());
    let problem = plan(&running("echo {fiile}"), root).unwrap_err();
    assert!(problem.contains("{fiile}"), "{problem}");
}

#[test]
fn match_columns_are_counted_in_characters() {
    let regex = Regex::new(r"\d+:").unwrap();
    let line = "调用 A.lua：12: 出错";
    let caps = regex.captures(line).unwrap();
    let from = line[..line.find("12").unwrap()].chars().count();
    assert_eq!(columns(&caps, line), Some(from..from + 3));
    // 空的匹配不算。
    let empty = Regex::new("x*").unwrap();
    let caps = empty.captures("ab").unwrap();
    assert_eq!(columns(&caps, "ab"), None);
}

#[test]
fn commands_need_an_absolute_target_outside_the_opened_directory() {
    let opened = absolute("work/game");
    let root = Path::new(&opened);
    assert!(plan_ok(
        &absolute("deploy"),
        Some("Lua"),
        CopyMode::New,
        root
    ));
    assert!(plan_ok(&absolute("deploy"), None, CopyMode::Merge, root));
    // 目标必须是绝对路径。
    assert!(!plan_ok("deploy", Some("Lua"), CopyMode::Merge, root));
    // 「新建」清空的是目标目录，必须用 keep 与 to 本身隔开。
    assert!(!plan_ok(&absolute("deploy"), None, CopyMode::New, root));
    // keep 必须是一个目录名。
    assert!(!plan_ok(
        &absolute("deploy"),
        Some("a/b"),
        CopyMode::Merge,
        root
    ));
    assert!(!plan_ok(
        &absolute("deploy"),
        Some(".."),
        CopyMode::Merge,
        root
    ));
    assert!(!plan_ok(
        &absolute("deploy"),
        Some(""),
        CopyMode::Merge,
        root
    ));
    // 目标目录不能是打开的目录、它的上级或下级。
    assert!(!plan_ok(
        &absolute("work"),
        Some("game"),
        CopyMode::New,
        root
    ));
    assert!(!plan_ok(
        &absolute("work/game"),
        Some("Lua"),
        CopyMode::Merge,
        root
    ));
    assert!(!plan_ok(
        &absolute("work/game/Lua"),
        None,
        CopyMode::Merge,
        root
    ));
    assert!(!plan_ok(&absolute(""), Some("work"), CopyMode::New, root));
}

/// 按打开的目录 `root` 解析这条命令，返回写法是否可用。
fn plan_ok(to: &str, keep: Option<&str>, mode: CopyMode, root: &Path) -> bool {
    plan(&copying(to, keep, mode), root).is_ok()
}

#[test]
fn files_keep_their_place_below_the_kept_directory() {
    let (opened, placed) = (
        absolute("work/game"),
        absolute("work/game/Lua/Module/A.lua"),
    );
    let (root, file) = (Path::new(&opened), Path::new(&placed));
    // 最后一个 Lua 目录之后的部分。
    assert_eq!(
        relative(file, Some("Lua"), Some(root)),
        Path::new("Module/A.lua")
    );
    // 没有 keep，或路径中没有这个目录：相对打开的目录的路径。
    assert_eq!(
        relative(file, None, Some(root)),
        Path::new("Lua/Module/A.lua")
    );
    assert_eq!(
        relative(file, Some("Other"), Some(root)),
        Path::new("Lua/Module/A.lua")
    );
    // 不在打开的目录中时只有文件名。
    assert_eq!(relative(file, None, None), Path::new("A.lua"));
    let elsewhere = absolute("elsewhere/B.lua");
    let outside = Path::new(&elsewhere);
    assert_eq!(
        relative(outside, Some("Lua"), Some(root)),
        Path::new("B.lua")
    );
}

#[test]
fn copying_merges_or_rebuilds_the_target_directory() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("deploy/Lua");
    std::fs::create_dir_all(dir.join("Old")).unwrap();
    std::fs::write(dir.join("Old/stale.lua"), "old").unwrap();
    let file = temp.path().join("game/Lua/Module/A.lua");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "new").unwrap();
    let files = [file];

    // 合并：只加入或覆盖，已有的文件不动。
    copy_files(&dir, Some("Lua"), CopyMode::Merge, None, &files).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("Module/A.lua")).unwrap(),
        "new"
    );
    assert!(dir.join("Old/stale.lua").is_file());

    // 新建：目标目录中只留下这次拷入的文件。
    copy_files(&dir, Some("Lua"), CopyMode::New, None, &files).unwrap();
    assert!(!dir.join("Old").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("Module/A.lua")).unwrap(),
        "new"
    );

    // 目标目录还不存在时「新建」同样可用。
    let fresh = temp.path().join("fresh/Lua");
    copy_files(&fresh, Some("Lua"), CopyMode::New, None, &files).unwrap();
    assert!(fresh.join("Module/A.lua").is_file());

    // 要拷贝的文件已经不在了：报错。
    let missing = temp.path().join("gone.lua");
    assert!(copy_files(&dir, None, CopyMode::Merge, None, &[missing]).is_err());
}

#[test]
fn directories_are_compared_piece_by_piece() {
    let opened = absolute("work/game");
    let root = Path::new(&opened);
    assert!(overlaps(root, root));
    assert!(overlaps(&root.join("Lua/x.lua"), root));
    assert!(overlaps(root, &root.join("Lua/x.lua")));
    // 只是名字的前缀相同，不在其下。
    assert!(!overlaps(Path::new(&absolute("work/games")), root));
    if cfg!(windows) {
        assert!(overlaps(Path::new("d:\\WORK\\GAME"), root));
    }
}
