//! 项目扩展的命令（`.winc/ext.json` 的 `commands`）：命令面板（`Ctrl+Shift+P`）里作用于当前文件
//! 的菜单项，写了 `menus` 的还出现在这些右键菜单的末尾；选中的菜单项做的事——把文件拷贝到指定的
//! 目录，或对每个文件在终端中执行一行命令。
//!
//! 右键菜单里只列作用于菜单所指文件的命令（[`App::with_project_commands`]）。清空目标目录的
//! 「新建」模式和执行命令都会改动项目之外的东西，而规则文件来自项目：每个项目的每条命令第一次
//! 使用时先请用户确认，同意后命令的内容不变就不再询问（同运行配置）。

use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};

use winc_config::{CopyMode, Menu, Op, ProjectCommand, RunConfig, SyncScope};
use winc_editor::Document;

use super::*;
use crate::app::input::context_menu::{MenuEntry, MenuLabel, MenuTarget};
use crate::app::terminal::run::RunEntry;

/// 解析后的一条项目命令。
#[derive(Clone, Debug)]
pub(super) struct Command {
    /// 菜单项上的文字，也是命令面板里列出的名字。
    pub(super) name: String,
    /// 作用的文件的语言（语言的标识）；不写时不限语言，不作用在文件上的命令不看它。
    languages: Option<Vec<String>>,
    /// 出现在哪些右键菜单；为空时只在命令面板里列出。
    menus: Vec<Menu>,
    /// 是否作用在文件上：拷贝，或 `run` 里用到了文件的信息。不作用在文件上的命令在命令面板里
    /// 总是列出，运行时不要求打开文件，也不出现在右键菜单里。
    needs_file: bool,
    /// 选中的菜单项做什么。
    action: Action,
}

/// 选中的菜单项做什么。
#[derive(Clone, Debug)]
enum Action {
    /// 把文件拷贝到 `dir` 之下。
    Copy(Copying),
    /// 对每个文件在终端中执行的一行命令；占位符见 [`Command::line`]。
    Run(String),
    /// 把本地化 ID 的译文写进当前文档的注释（`sync`）。
    Sync(SyncScope),
}

/// 把文件拷贝到 `dir` 之下。
#[derive(Clone, Debug)]
struct Copying {
    /// 目标目录：`to`，或写了 `keep` 时的 `to/keep`。
    dir: PathBuf,
    /// 文件放在路径中最后一个同名的目录之后的位置；`None` 时按文件相对打开目录的路径。
    keep: Option<String>,
    mode: CopyMode,
    /// 拷贝完成后在文件管理器中显示目标目录。
    reveal: bool,
}

/// 确认框上同意了清空目标目录或执行命令：命令的序号、弹出确认框时命令的内容，以及作用的文件。
#[derive(Clone, Debug)]
pub(crate) struct Approved {
    index: usize,
    content: String,
    files: Vec<PathBuf>,
}

/// 按打开的目录 `root` 解析项目命令 `command`；写法有问题时返回原因。
pub(super) fn plan(command: &ProjectCommand, root: &Path) -> Result<Command, String> {
    let action = match &command.op {
        Op::Copy(copy) => Action::Copy(copying(copy, root)?),
        Op::Run(line) => {
            if let Some(unknown) = unknown_placeholder(line, PLACEHOLDERS) {
                return Err(format!("run 里有无法识别的占位符：{{{unknown}}}"));
            }
            Action::Run(line.clone())
        }
        Op::Sync(scope) => Action::Sync(*scope),
    };
    let needs_file = match &action {
        Action::Copy(_) => true,
        Action::Run(line) => needs_file(line),
        // 同步写当前文档的注释，要有打开的文档（面板里只在有文件时列出）。
        Action::Sync(_) => true,
    };
    Ok(Command {
        name: command.name.clone(),
        languages: command.languages.clone(),
        menus: command.menus.clone(),
        needs_file,
        action,
    })
}

/// 按打开的目录 `root` 检查 `copy` 的写法并算出目标目录；写法有问题时返回原因。
fn copying(copy: &winc_config::Copy, root: &Path) -> Result<Copying, String> {
    let to = Path::new(&copy.to);
    if !to.is_absolute() {
        return Err(format!("copy.to 必须是绝对路径：{}", copy.to));
    }
    if copy
        .keep
        .as_deref()
        .is_some_and(|keep| !is_directory_name(keep))
    {
        return Err("copy.keep 必须是一个目录名".to_owned());
    }
    // 「新建」会清空目标目录：没有 keep 时清空的就是 to 本身，可能是桌面这样的大目录。
    if copy.keep.is_none() && copy.mode == CopyMode::New {
        return Err("mode 为 new 时必须写 copy.keep".to_owned());
    }
    let dir = match &copy.keep {
        Some(keep) => to.join(keep),
        None => to.to_path_buf(),
    };
    // 清空或写入打开的目录（或它的上级目录）会破坏项目本身。
    let real =
        |path: &Path| winc_config::files::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if overlaps(&real(&dir), &real(root)) {
        return Err(format!(
            "目标目录不能是打开的目录或其上、下的目录：{}",
            dir.display()
        ));
    }
    Ok(Copying {
        dir,
        keep: copy.keep.clone(),
        mode: copy.mode,
        reveal: copy.reveal,
    })
}

/// `name` 能否作为路径中的一段目录名：不为空，不含路径分隔符、冒号和 NUL，也不是 `.` 或 `..`。
fn is_directory_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':', '\0']) && !matches!(name, "." | "..")
}

/// 两个目录 `a`、`b` 是否是同一个目录，或其中一个在另一个之下。逐段比较路径（Windows 上不区分
/// ASCII 大小写），不经过符号链接。
pub(super) fn overlaps(a: &Path, b: &Path) -> bool {
    under(a, b) || under(b, a)
}

/// 目录 `path` 是否就是 `dir` 或在它之下。
fn under(path: &Path, dir: &Path) -> bool {
    let mut path = path.components().map(Component::as_os_str);
    dir.components()
        .map(Component::as_os_str)
        .all(|part| path.next().is_some_and(|piece| same_text(piece, part)))
}

/// 路径的两段是否相同：Windows 上不区分 ASCII 大小写，其他平台区分。
fn same_text(a: &OsStr, b: &OsStr) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

/// 返回文件在目标目录 `dir` 中的相对路径：`keep` 是文件路径中最后一个同名的目录之后的路径；
/// 没有 `keep`，或路径中没有这个目录时，是文件相对打开的目录 `root` 的路径，不在其中时只有
/// 文件名。
pub(super) fn relative(file: &Path, keep: Option<&str>, root: Option<&Path>) -> PathBuf {
    if let Some(keep) = keep
        && let Some(at) = (file.components().enumerate())
            .filter(|(_, component)| same_text(component.as_os_str(), keep.as_ref()))
            .map(|(at, _)| at)
            .last()
    {
        return file.components().skip(at + 1).collect();
    }
    root.and_then(|root| winc_backend::relative_lossy(file, root))
        .map_or_else(
            || PathBuf::from(file.file_name().unwrap_or_default()),
            PathBuf::from,
        )
}

/// 把 `files` 拷贝到 `dir` 之下（各文件的相对路径见 [`relative`]），返回拷贝的文件数。「新建」
/// 模式先删除 `dir` 中已有的全部内容。
///
/// # Errors
///
/// 删除或拷贝失败时返回对应的 `std::io::Error`；「新建」模式下此前已删除的不恢复。
pub(super) fn copy_files(
    dir: &Path,
    keep: Option<&str>,
    mode: CopyMode,
    root: Option<&Path>,
    files: &[PathBuf],
) -> io::Result<usize> {
    if mode == CopyMode::New
        && let Err(e) = winc_backend::fs::remove_all(dir)
        && !winc_backend::fs::is_absent(&e)
    {
        return Err(e);
    }
    for file in files {
        let target = dir.join(relative(file, keep, root));
        if let Some(parent) = target.parent() {
            winc_backend::fs::create_dir_all(parent)?;
        }
        winc_backend::fs::copy(file, target)?;
    }
    Ok(files.len())
}

impl Command {
    /// 命令是否作用在文件上（见 [`Command::needs_file`] 的说明）。
    pub(super) fn needs_file(&self) -> bool {
        self.needs_file
    }

    /// 命令是否作用于文件 `path`：写了 `when.languages` 时，文件的名字要对应其中的一种语言。
    pub(super) fn applies_to(&self, path: &Path) -> bool {
        let Some(languages) = &self.languages else {
            return true;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        languages
            .iter()
            .any(|language| winc_syntax::detect(&name).id == language.as_str())
    }

    /// 菜单项的悬停提示：拷贝的目标目录，或要执行的命令。
    fn hint(&self) -> String {
        match &self.action {
            Action::Copy(copying) => winc_editor::display_path(&copying.dir, None),
            Action::Run(line) => line.clone(),
            Action::Sync(_) => String::new(),
        }
    }

    /// 第一次使用时要不要先请用户确认：会清空目标目录的「新建」，以及执行命令。
    fn asks(&self) -> bool {
        matches!(
            self.action,
            Action::Copy(Copying {
                mode: CopyMode::New,
                ..
            }) | Action::Run(_)
        )
    }

    /// 命令的内容：用户同意时记下的就是它，内容变了需要重新同意。
    fn content(&self) -> String {
        match &self.action {
            Action::Copy(copying) => {
                let mode = if copying.mode == CopyMode::New {
                    "new"
                } else {
                    "merge"
                };
                format!(
                    "{}\u{1f}copy\u{1f}{}\u{1f}{}\u{1f}{mode}",
                    self.name,
                    copying.dir.display(),
                    copying.keep.as_deref().unwrap_or_default(),
                )
            }
            Action::Run(line) => format!("{}\u{1f}run\u{1f}{line}", self.name),
            Action::Sync(scope) => format!(
                "{}\u{1f}sync\u{1f}{}",
                self.name,
                match scope {
                    SyncScope::Line => "line",
                    SyncScope::File => "file",
                }
            ),
        }
    }

    /// 对文件 `file` 执行的那一行命令：占位符换成这个文件的信息。`root` 是打开的目录；`doc` 是
    /// 这个文件在编辑区中开着的文档，没有时 `{selected}` 为空、`{line}` 和 `{column}` 为 1。选中的
    /// 文字带换行时命令不止一行。不是执行命令的命令时返回 `None`。
    ///
    /// 不作用在文件上的命令（[`Command::needs_file`] 为假）不需要文件，`file` 为 `None`。
    fn line(
        &self,
        file: Option<&Path>,
        root: Option<&Path>,
        doc: Option<&Document>,
    ) -> Option<String> {
        let Action::Run(line) = &self.action else {
            return None;
        };
        if self.needs_file && file.is_none() {
            return None;
        }
        // 不作用在文件上的命令的写法里没有文件的信息（读取时已确认），这里的空路径用不到。
        let file = file.unwrap_or(Path::new(""));
        let slashes = |path: &Path| path.to_string_lossy().replace('\\', "/");
        // 不在打开的目录中时相对路径就是它自己的路径。
        let relative = root
            .and_then(|root| winc_backend::relative_lossy(file, root))
            .map_or_else(|| slashes(file), |relative| relative.replace('\\', "/"));
        let relative_dir = Path::new(&relative)
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map_or_else(String::new, slashes);
        let (selected, at) = doc.map_or((String::new(), (1, 1)), |doc| {
            let text = doc.text();
            let (line, column) = text.pos_to_line_col(doc.selection.head);
            let selected = doc
                .text_range(doc.selection.from(), doc.selection.to())
                .unwrap_or_default();
            (selected, (line + 1, column + 1))
        });
        expand(line, |name| {
            Some(match name {
                "file" => file.to_string_lossy().into_owned(),
                "name" => file
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                "dir" => file
                    .parent()
                    .unwrap_or(Path::new(""))
                    .to_string_lossy()
                    .into_owned(),
                "relative" => relative.clone(),
                "relativeDir" => relative_dir.clone(),
                "root" => root.map_or_else(String::new, |root| root.to_string_lossy().into_owned()),
                "selected" => selected.clone(),
                "line" => at.0.to_string(),
                "column" => at.1.to_string(),
                // 读取规则时已拒绝不认识的占位符。
                _ => return None,
            })
        })
    }
}

impl App {
    /// 把项目命令加到为 `target` 弹出的右键菜单 `entries` 的末尾：只列作用于菜单所指文件的命令
    /// （见 [`App::project_command_files`]）。没有适用的命令时原样返回。
    pub(in crate::app) fn with_project_commands(
        &self,
        target: &MenuTarget,
        mut entries: Vec<MenuEntry>,
    ) -> Vec<MenuEntry> {
        let offered = (0..self.project_ext.commands.len())
            .filter(|&index| self.project_command_applies(index, target))
            .collect::<Vec<_>>();
        if offered.is_empty() {
            return entries;
        }
        if !entries
            .last()
            .is_some_and(|entry| matches!(entry, MenuEntry::Separator))
        {
            entries.push(MenuEntry::Separator);
        }
        entries.extend(
            offered
                .into_iter()
                .map(|index| MenuEntry::Item(MenuCommand::Project(index), true)),
        );
        entries
    }

    /// 第 `index` 条项目命令是否可以作用于右键菜单 `target`：它作用在文件上、出现在这个菜单里，
    /// 且所指的各个文件都是它的作用对象。
    fn project_command_applies(&self, index: usize, target: &MenuTarget) -> bool {
        let Some(command) = self.project_ext.commands.get(index) else {
            return false;
        };
        if !command.needs_file() {
            return false;
        }
        let Some((menu, files)) = self.project_command_files(target) else {
            return false;
        };
        command.menus.contains(&menu) && files.iter().all(|file| command.applies_to(file))
    }

    /// 右键菜单 `target` 所指的文件，以及它是哪个菜单；所指的不是磁盘上的文件时返回 `None`。
    fn project_command_files(&self, target: &MenuTarget) -> Option<(Menu, Vec<PathBuf>)> {
        match target {
            MenuTarget::Tab(id) => self
                .document_file_target(*id)
                .map(|path| (Menu::Tab, vec![path.to_path_buf()])),
            MenuTarget::Editor(id) => self
                .document_file_target(*id)
                .map(|path| (Menu::Editor, vec![path.to_path_buf()])),
            // 文件树里选中了多项时作用于选中的各个文件，否则是右键点中的那一个文件。
            MenuTarget::Tree(path) => {
                let files = if self
                    .editor
                    .workspace
                    .as_ref()
                    .is_some_and(|workspace| workspace.multi_selected())
                {
                    self.tree_selected_files()
                } else {
                    path.clone()
                        .filter(|path| winc_backend::fs::is_file(path))
                        .into_iter()
                        .collect()
                };
                (!files.is_empty()).then_some((Menu::Tree, files))
            }
            _ => None,
        }
    }

    /// 打开着文件 `path` 的文档；当前标签就是它时取当前标签。
    fn document_for_file(&self, path: &Path) -> Option<&Document> {
        let is_file = |doc: &Document| doc.path.as_deref() == Some(path);
        self.editor
            .active()
            .filter(|doc| is_file(doc))
            .or_else(|| self.editor.documents.iter().find(|doc| is_file(doc)))
    }

    /// 返回第 `index` 条项目命令的菜单项文字：标题是命令的名字，悬停提示见 [`Command::hint`]。
    pub(crate) fn project_command_label(&self, index: usize) -> MenuLabel {
        let Some(command) = self.project_ext.commands.get(index) else {
            return MenuLabel::plain("");
        };
        MenuLabel {
            title: command.name.clone(),
            subtitle: None,
            tooltip: Some(command.hint()),
        }
    }

    /// 返回第 `index` 条项目命令对文件 `file`（不作用在文件上的命令传 `None`）将在终端中执行的
    /// 命令行（占位符已替换，见 [`Command::line`]）；它不是执行命令的命令时返回 `None`。测试据此
    /// 检查占位符换成了什么。
    #[cfg(test)]
    pub(in crate::app) fn project_command_line(
        &self,
        index: usize,
        file: Option<&Path>,
    ) -> Option<String> {
        self.project_ext.commands.get(index)?.line(
            file,
            self.editor.root(),
            file.and_then(|file| self.document_for_file(file)),
        )
    }

    /// 执行右键菜单里选中的第 `index` 条项目命令（[`MenuCommand::Project`]），作用于弹出菜单时
    /// 记下的目标。命令不再适用于这个目标（菜单打开期间规则文件变了）时不动。
    pub(in crate::app) fn run_project_command(&mut self, index: usize) {
        let Some(menu) = self.overlays.context_menu.take() else {
            return;
        };
        self.overlays.menu_button = None;
        if !self.project_command_applies(index, &menu.target) {
            return;
        }
        let Some((_, files)) = self.project_command_files(&menu.target) else {
            return;
        };
        self.start_project_command(index, files);
    }

    /// 对 `files` 执行第 `index` 条项目命令。需要先确认而这条命令还没有得到同意时弹确认框，同意
    /// 后由 [`App::approved_project_command`] 继续。右键菜单和命令面板都经由这里。
    pub(super) fn start_project_command(&mut self, index: usize, files: Vec<PathBuf>) {
        let Some(command) = self.project_ext.commands.get(index).cloned() else {
            return;
        };
        if command.asks()
            && !self
                .state
                .command_approved(&self.project_ext.key(&command.name), &command.content())
        {
            self.ask_project_command(index, &command, files);
            return;
        }
        match &command.action {
            Action::Copy(_) => self.copy_project_files(&command, &files),
            Action::Run(_) => self.run_project_lines(&command, &files),
            Action::Sync(scope) => self.sync_project_comments(*scope),
        }
    }

    /// 弹确认框：同意后清空目标目录或执行命令。
    fn ask_project_command(&mut self, index: usize, command: &Command, files: Vec<PathBuf>) {
        let approved = Box::new(Approved {
            index,
            content: command.content(),
            files,
        });
        match &command.action {
            // 同步只改当前文档，可以撤销，不询问。
            Action::Sync(_) => {}
            Action::Copy(copying) => {
                let name = command.name.clone();
                let path = winc_editor::display_path(&copying.dir, None);
                self.show_confirm(
                    &t!(
                        "workspace-project-confirm-copy",
                        name = name.as_str(),
                        path = path.as_str()
                    ),
                    t!("workspace-project-confirm-copy-detail"),
                    t!("workspace-project-allow"),
                    move |ok| ok.then(|| UserEvent::ProjectCommandApproved(approved.clone())),
                );
            }
            Action::Run(line) => {
                let message = t!(
                    "workspace-project-confirm-run",
                    name = command.name.as_str()
                );
                let mut detail = t!("workspace-project-confirm-run-detail").to_owned();
                detail.push_str("\n\n");
                detail.push_str(&t!("terminal-run-confirm-command", command = line.as_str()));
                let buttons = vec![
                    AlertButton::new(t!("terminal-run-confirm-action")),
                    AlertButton::cancel(t!("common-cancel")),
                ];
                self.show_alert(&message, &detail, buttons, None, move |index, _| {
                    (index == 0).then(|| UserEvent::ProjectCommandApproved(approved.clone()))
                });
            }
        }
    }

    /// 在终端中执行 `command` 的那一行命令（[`Command::line`]）：作用在文件上的命令对 `files` 的
    /// 每一个执行一次，不作用在文件上的只执行一次。同运行配置：由设置的 `terminal.shell` 在打开的
    /// 目录中执行，输出在以命令的名字命名的终端标签里，可以重新运行和停止。终端模块关着时只提示。
    fn run_project_lines(&mut self, command: &Command, files: &[PathBuf]) {
        if !self.terminal_enabled() {
            self.flash(t!("terminal-module-disabled"));
            return;
        }
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let lines = match command.needs_file() {
            true => (files.iter())
                .map(|file| command.line(Some(file), Some(&root), self.document_for_file(file)))
                .collect::<Option<Vec<_>>>(),
            false => command.line(None, Some(&root), None).map(|line| vec![line]),
        };
        let Some(lines) = lines else {
            return;
        };
        self.start_run(RunEntry {
            folder: root,
            config: RunConfig {
                name: command.name.clone(),
                command: lines.join("\n"),
                args: Vec::new(),
                cwd: None,
                env: Vec::new(),
            },
            detected: false,
            install: None,
            plugin: None,
        });
    }

    /// 「同步本地化注释」命令：写完之后提示更新、已是最新、没有本地化 ID 的行数。
    fn sync_project_comments(&mut self, scope: SyncScope) {
        match self.sync_localize_comments(scope) {
            Ok((updated, unchanged, skipped)) => self.notify(
                NoticeKind::Done,
                t!(
                    "editor-localize-synced",
                    updated = updated,
                    unchanged = unchanged,
                    skipped = skipped
                ),
            ),
            Err(reason) => self.notify(NoticeKind::Error, reason),
        }
    }

    /// 把 `files` 按 `command` 拷贝到目标目录，完成后提示。
    fn copy_project_files(&mut self, command: &Command, files: &[PathBuf]) {
        let Action::Copy(copying) = &command.action else {
            return;
        };
        let copied = copy_files(
            &copying.dir,
            copying.keep.as_deref(),
            copying.mode,
            self.editor.root(),
            files,
        );
        let dir = winc_editor::display_path(&copying.dir, None);
        match copied {
            Ok(count) => {
                if copying.reveal {
                    self.reveal_in_file_manager(&copying.dir);
                }
                self.notify(
                    NoticeKind::Done,
                    t!(
                        "workspace-project-copy-done",
                        count = count,
                        path = dir.as_str()
                    ),
                );
            }
            Err(e) => self.notify(
                NoticeKind::Error,
                t!("workspace-project-copy-failed", error = e.to_string()),
            ),
        }
    }

    /// 确认框上同意了第 `index` 条项目命令清空目标目录或执行命令：记下同意（命令的内容不变就不再
    /// 询问），然后执行。确认框打开期间规则文件变了、命令已不是确认时的内容时不动。
    pub(in crate::app) fn approved_project_command(&mut self, approved: Approved) {
        let Some(command) = self.project_ext.commands.get(approved.index).cloned() else {
            return;
        };
        if command.content() != approved.content {
            return;
        }
        let key = self.project_ext.key(&command.name);
        let content = command.content();
        self.update_state(move |state| state.approve_command(&key, &content));
        self.start_project_command(approved.index, approved.files);
    }
}
