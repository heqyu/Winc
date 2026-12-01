//! 遍历规则的测试：名字的自然排序，查看变化了的路径。

use super::*;

#[test]
fn natural_order() {
    let mut names = vec!["file10", "File2", "file1", "a", "B"];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(names, vec!["a", "B", "file1", "File2", "file10"]);

    // 只差大小写或前导零的名字也有确定的先后，相同的名字才相等。
    let mut names = vec!["file01", "a.rs", "file1", "A.rs", "file001"];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(names, vec!["A.rs", "a.rs", "file1", "file01", "file001"]);
    assert_eq!(natural_cmp("x01y2", "x1y02"), Ordering::Greater);
    assert_eq!(natural_cmp("a.rs", "a.rs"), Ordering::Equal);
}

/// 查看变化了的路径：按所在目录的忽略规则判断是否收录，目录连同其下的内容收录到限定的层数，
/// 刚收录过的目录之下的路径不再查看。
#[test]
fn changed_paths_are_probed_like_the_walk_sees_them() {
    let root = std::env::temp_dir().join(format!("winc-search-probe-{}", std::process::id()));
    for file in [
        "a.rs",
        "debug.log",
        "dir/x.rs",
        "dir/deep/y.rs",
        "dir/deep/deeper/z.rs",
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    let paths: Vec<String> = [
        "",
        ".git",
        "a.rs",
        "debug.log",
        "dir",
        "dir/x.rs",
        "gone.rs",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut sorted = paths.clone();
    sorted.sort_by(|a, b| Path::new(a).cmp(Path::new(b)));
    assert_eq!(sorted, paths);

    let found = probe(&root, &paths[1..], Some(3), &AtomicBool::new(false));
    assert_eq!(found[0], Probe::Unlisted);
    assert_eq!(found[1], Probe::File);
    assert_eq!(found[2], Probe::Unlisted);
    // 目录下的顺序随文件系统而定，调用方自己排序。
    let Probe::Dir {
        mut files,
        mut dirs,
    } = found[3].clone()
    else {
        panic!("{found:?}");
    };
    files.sort();
    dirs.sort();
    assert_eq!(files, ["dir/deep/y.rs", "dir/x.rs"]);
    assert_eq!(dirs, ["dir", "dir/deep"]);
    assert_eq!(found[4], Probe::Covered);
    assert_eq!(found[5], Probe::Missing);

    // 根目录本身：全部收录的文件。
    let whole = probe(&root, &paths[..1], None, &AtomicBool::new(false));
    let Probe::Dir { mut files, .. } = whole[0].clone() else {
        panic!("{whole:?}");
    };
    files.sort();
    assert_eq!(
        files,
        [
            ".gitignore",
            "a.rs",
            "dir/deep/deeper/z.rs",
            "dir/deep/y.rs",
            "dir/x.rs"
        ]
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 被上级版本库整个忽略、自身又是版本库的目录是嵌套版本库；被忽略的普通目录（及其中的版本库）、
/// 没被忽略的版本库都不算，嵌套版本库里再被忽略的版本库一并找出。
#[test]
fn ignored_repositories_below_a_folder_are_found() {
    let root = std::env::temp_dir().join(format!("winc-search-nested-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for dir in [
        ".git",
        "sub/.git",
        "sub/lib/.git",
        "sub/vendor/x/.git",
        "other",
        "kept/.git",
    ] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    std::fs::write(root.join(".gitignore"), "/sub/\n/other/\n").unwrap();
    std::fs::write(root.join("sub/.gitignore"), "vendor/\n/lib/\n").unwrap();

    let found = nested_repositories(&root, &AtomicBool::new(false));
    assert_eq!(found, [root.join("sub"), root.join("sub/lib")]);

    // 内容搜索遍历这些版本库，各按自己的规则。
    std::fs::write(root.join("sub/pom.xml"), "x").unwrap();
    std::fs::write(root.join("sub/vendor/skip.txt"), "x").unwrap();
    std::fs::write(root.join("other/x.txt"), "x").unwrap();
    let filter = crate::Filter::new(&root, "", "").unwrap();
    let scope = crate::Scope::Tree {
        dirs: vec![root.clone()],
        filter,
        ignored: false,
    };
    let mut paths: Vec<PathBuf> = scope.paths(&AtomicBool::new(false)).collect();
    paths.sort();
    assert!(paths.contains(&root.join("sub/pom.xml")), "{paths:?}");
    assert!(
        !paths.contains(&root.join("sub/vendor/skip.txt")),
        "{paths:?}"
    );
    assert!(!paths.contains(&root.join("other/x.txt")), "{paths:?}");

    std::fs::remove_dir_all(&root).unwrap();
}

/// SVN 工作副本不适用 Git 的忽略规则：检出的目录（各级上级中有 `.svn`）即使上层有 `.git` 和
/// `.gitignore`，也不按它们过滤；同样的目录没有 `.svn` 时仍按 `.gitignore` 过滤。
#[test]
fn svn_working_copies_do_not_apply_gitignore() {
    let root = std::env::temp_dir().join(format!("winc-search-svn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for file in ["data/表.xlsx", "data/表.py"] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    // 与 SVN 检出上层混杂的 Git 镜像：白名单式的 `.gitignore` 只放行 `*.py`。
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "*\n!*/\n!*.py\n").unwrap();

    let listed = |dir: &Path| {
        let mut names: Vec<String> = walker(dir)
            .build()
            .flatten()
            .filter(|entry| entry.depth() > 0)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };

    // 上层是 Git 版本库：白名单之外的 `*.xlsx` 不收录。
    assert_eq!(listed(&root.join("data")), ["表.py"]);
    assert!(!in_svn_working_copy(&root));

    // 检出根有 `.svn` 时 Git 的规则整个失效，文件全部收录。
    std::fs::create_dir_all(root.join(".svn")).unwrap();
    assert_eq!(listed(&root.join("data")), ["表.py", "表.xlsx"]);
    assert!(in_svn_working_copy(&root.join("data")));

    std::fs::remove_dir_all(&root).unwrap();
}
