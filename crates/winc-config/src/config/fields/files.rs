//! `files` 一节的读写规则：用户配置和项目配置共用排除与保存整理，项目配置另可设置工程内的
//! 文件默认只读。

use super::*;

const TRIM_TRAILING_WHITESPACE: Field =
    bool_field!("trimTrailingWhitespace", files_trim_trailing_whitespace);
const INSERT_FINAL_NEWLINE: Field = bool_field!("insertFinalNewline", files_insert_final_newline);
const EXCLUDE: Field = Field {
    key: "exclude",
    hint: Hint::Array,
    read: |config, value, name, problems| {
        let Some(items) = value.as_array() else {
            problems.push(t!("config-not-array", name = name));
            return;
        };
        let strings = items.iter().enumerate().filter_map(|(index, item)| {
            let problems = &mut problems.index(index);
            let text = item.as_str();
            if text.is_none() {
                problems.push(t!("config-item-not-string", name = name));
            }
            text.map(str::to_owned)
        });
        config.files_exclude = Some(strings.collect());
    },
    write: |config| {
        let patterns = config.files_exclude.as_ref()?;
        Some(Json::Array(
            patterns.iter().cloned().map(Json::String).collect(),
        ))
    },
};
const READ_ONLY: Field = bool_field!("readOnly", files_read_only);

/// `files` 一节，用户配置和项目配置共用。
pub(super) const FILES: &[Field] = &[TRIM_TRAILING_WHITESPACE, INSERT_FINAL_NEWLINE, EXCLUDE];

/// `files` 一节的项目配置：在共用的项之外，多出工程只读。
pub(super) const PROJECT_FILES: &[Field] = &[
    TRIM_TRAILING_WHITESPACE,
    INSERT_FINAL_NEWLINE,
    EXCLUDE,
    READ_ONLY,
];
