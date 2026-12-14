//! 仓库管理的测试：克隆的校验与取消。

use super::*;

/// 克隆完成前关闭对话框即取消克隆：终止 `git`，结束时只提示已取消，不按失败处理。
#[test]
fn closing_the_dialog_cancels_a_running_clone() {
    let mut app = blank_app(false);
    app.open_clone_dialog();
    let cancel = winc_editor::format::Cancel::default();
    app.git.branch.started += 1;
    app.git.branch.running = Some("克隆".into());
    app.git.branch.cancel = Some((app.git.branch.started, cancel.clone()));
    app.overlays.form_dialog.as_mut().unwrap().running = Some(app.git.branch.started);

    app.close_form_dialog();
    assert!(cancel.is_cancelled());
    assert!(app.git.branch.declined);
    assert!(app.git.branch.cancel.is_none());
}

fn output_of(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(dir).args(args).output();
    String::from_utf8(output.unwrap().stdout).unwrap()
}

#[test]
fn tags_can_be_pushed_and_deleted_locally_and_remotely() {
    let dir = search_folder("git-tags");
    let Some(work) = repo_with_remote(&dir) else {
        return;
    };
    git_in(&work, &["tag", "v1"]);
    let Some(mut app) = git_app(&work) else {
        return;
    };
    let bare = dir.join("bare.git");
    let tags = |at: &Path| output_of(at, &["tag", "--list"]);

    app.run_tag_op(TagOp::Push, "v1".into());
    assert_eq!(tags(&bare).trim(), "v1");

    // 从远程删除后本地保留，反之同样。没有窗口时确认直接通过。
    app.run_tag_op(TagOp::DeleteRemote, "v1".into());
    assert_eq!(tags(&bare).trim(), "");
    assert_eq!(tags(&work).trim(), "v1");

    app.run_tag_op(TagOp::Delete, "v1".into());
    assert_eq!(tags(&work).trim(), "");
}

/// 「分支」「标签」一个子菜单。
#[test]
fn a_commit_menu_lists_its_branches_and_tags() {
    use crate::app::input::context_menu::{CommitActions, MenuEntry, log_commit_menu};
    let all = CommitActions {
        enabled: true,
        undo: true,
        push: true,
        on_head: None,
        child: false,
        parent: true,
        changes: true,
        in_log: true,
        web: false,
    };
    let titles = |menu: &[MenuEntry]| -> Vec<String> {
        (menu.iter())
            .filter_map(|entry| match entry {
                MenuEntry::Submenu(title, _) => Some(title.clone()),
                _ => None,
            })
            .filter(|title| title.contains("分支") || title.contains("标签"))
            .collect()
    };
    let refs = |names: &[&str]| -> Vec<(String, Vec<MenuEntry>)> {
        names
            .iter()
            .map(|n| ((*n).to_owned(), Vec::new()))
            .collect()
    };
    let menu = log_commit_menu(all, "main", refs(&["main", "dev"]), &["v1"], &[]);
    assert_eq!(titles(&menu), ["分支「main」", "分支「dev」", "标签「v1」"]);
    let menu = log_commit_menu(all, "main", refs(&["a", "b", "c"]), &["v1", "v2"], &[]);
    assert_eq!(titles(&menu), ["分支", "标签"]);
    let grouped = menu.iter().find_map(|entry| match entry {
        MenuEntry::Submenu(title, items) if title == "分支" => Some(items),
        _ => None,
    });
    assert_eq!(titles(grouped.unwrap()).len(), 0);
    assert_eq!(grouped.unwrap().len(), 3);

    // 分组顺序：复制与拣选在最前，新建分支、标签在分支子菜单之后，转到在最后。
    let items: Vec<MenuCommand> = (menu.iter())
        .filter_map(|entry| match entry {
            MenuEntry::Item(command, _) => Some(*command),
            _ => None,
        })
        .collect();
    assert_eq!(items.first(), Some(&MenuCommand::LogCopyOid));
    assert_eq!(items.last(), Some(&MenuCommand::LogGoToParent));
    let at = |c: MenuCommand| items.iter().position(|&i| i == c).unwrap();
    assert!(at(MenuCommand::LogCherryPick) < at(MenuCommand::LogCheckout));
    assert!(at(MenuCommand::LogRevert) < at(MenuCommand::LogUndoCommit));
    assert!(at(MenuCommand::LogUndoCommit) < at(MenuCommand::LogReword));
    assert!(at(MenuCommand::LogReword) < at(MenuCommand::LogDropCommit));
    assert!(at(MenuCommand::LogDropCommit) < at(MenuCommand::LogInteractiveRebase));
    assert!(at(MenuCommand::LogInteractiveRebase) < at(MenuCommand::LogPushUpTo));
    assert!(at(MenuCommand::LogPushUpTo) < at(MenuCommand::LogNewBranch));
    // 复制提交号旁显示日志中复制的快捷键。
    let copy = MenuCommand::LogCopyOid.shortcut(crate::keymap::Context::Editor);
    assert_eq!(
        copy,
        crate::keymap::single_stroke(Action::Copy, crate::keymap::Context::Editor)
    );
    assert!(copy.is_some());
}
