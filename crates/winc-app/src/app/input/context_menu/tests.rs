//! 右键菜单的测试：远端文件的菜单项取舍，以及忙碌时仍可用的菜单项。

use super::*;

const SAVED_FILE: TabFileActions = TabFileActions {
    save: true,
    save_as: true,
    opened: true,
    copy: true,
    relative: true,
    rename: true,
    reveal: true,
};

/// 远端主机上的文件：各菜单不列出「用默认应用打开」和「在文件管理器中显示」，终端模块关闭时也
/// 不列出「在终端中打开」，其余的项和顺序不变，不留下多余的分隔线。
#[test]
fn local_only_items_are_left_out_for_remote_files() {
    use MenuCommand::*;

    let items = |menu: &[MenuEntry]| -> Vec<MenuCommand> {
        (menu.iter())
            .filter_map(|entry| match entry {
                MenuEntry::Item(command, _) => Some(*command),
                _ => None,
            })
            .collect()
    };
    let tidy = |menu: &[MenuEntry]| {
        let separator = |entry: &MenuEntry| matches!(entry, MenuEntry::Separator);
        !menu.first().is_some_and(separator)
            && !menu.last().is_some_and(separator)
            && !menu
                .windows(2)
                .any(|pair| separator(&pair[0]) && separator(&pair[1]))
    };
    let menus = [
        tree_menu(Some(EntryKind::File), true, true, false),
        tree_selection_menu(2, true),
        tree_menu(None, true, false, false),
        tab_menu(
            &[
                winc_editor::Document::empty(winc_editor::DocumentId(1)),
                winc_editor::Document::empty(winc_editor::DocumentId(2)),
                winc_editor::Document::empty(winc_editor::DocumentId(3)),
            ],
            &[1],
            SAVED_FILE,
            true,
            false,
        ),
        commit_file_menu(true, true, true, &[]),
        log_file_menu(true, true, true, true),
    ];
    for menu in menus {
        let before = items(&menu);
        for terminal in [false, true] {
            let kept = without_local_only(menu.clone(), terminal, false);
            let after = items(&kept);
            assert!(!after.contains(&Reveal) && !after.contains(&OpenWithDefaultApp));
            assert_eq!(
                after.contains(&OpenInTerminal),
                terminal && before.contains(&OpenInTerminal)
            );
            let expected: Vec<_> = (before.iter())
                .filter(|c| !matches!(c, Reveal | OpenWithDefaultApp))
                .filter(|c| terminal || **c != OpenInTerminal)
                .cloned()
                .collect();
            assert_eq!(after, expected);
            assert!(tidy(&kept), "{kept:?}");
        }
        // 挂载在本机的目录（`remote.localFolders`）之内：两项都保留。
        let mounted = items(&without_local_only(menu.clone(), true, true));
        for command in [Reveal, OpenWithDefaultApp] {
            assert_eq!(mounted.contains(&command), before.contains(&command));
        }
        // 应用内的定位不受影响。
        if before.contains(&RevealInTree) {
            assert!(items(&without_local_only(menu, false, false)).contains(&RevealInTree));
        }
    }
}

#[test]
fn a_tag_on_a_commit_can_still_copy_its_name_while_git_is_busy() {
    use crate::app::git::branch::TagOp;
    let actions = CommitActions {
        enabled: false,
        undo: false,
        push: false,
        on_head: None,
        child: false,
        parent: false,
        changes: false,
        in_log: true,
        web: false,
    };
    let menu = log_commit_menu(actions, "main", Vec::new(), &["v1"], &[]);
    let tag = menu.iter().find_map(|entry| match entry {
        MenuEntry::Submenu(_, items)
            if matches!(
                items.first(),
                Some(MenuEntry::Item(MenuCommand::LogTag(..), _))
            ) =>
        {
            Some(items)
        }
        _ => None,
    });
    let enabled: Vec<_> = (tag.unwrap().iter())
        .filter(|entry| matches!(entry, MenuEntry::Item(_, true)))
        .collect();
    let copy = MenuEntry::Item(MenuCommand::LogTag(TagOp::CopyName, 0), true);
    assert_eq!(enabled, [&copy]);
}

#[test]
fn a_commit_matching_a_link_rule_opens_its_web_page() {
    let actions = CommitActions {
        enabled: true,
        undo: false,
        push: false,
        on_head: None,
        child: false,
        parent: false,
        changes: false,
        in_log: true,
        web: false,
    };
    // 说明匹配到提交链接规则时：菜单的第一项是「打开对应的网页」，其后是分隔线。
    let menu = log_commit_menu(actions, "main", Vec::new(), &[], &[2]);
    assert_eq!(
        menu.first(),
        Some(&MenuEntry::Item(MenuCommand::CommitLink(2), true))
    );
    assert!(matches!(menu.get(1), Some(MenuEntry::Separator)));
    // 没有匹配的规则时（普通提交）：没有这一项，菜单其余内容照旧从签出开始。
    let menu = log_commit_menu(actions, "main", Vec::new(), &[], &[]);
    assert!(!menu
        .iter()
        .any(|entry| matches!(entry, MenuEntry::Item(MenuCommand::CommitLink(_), _))));
    assert!(matches!(
        menu.first(),
        Some(MenuEntry::Item(MenuCommand::LogCheckout, _))
    ));
}
