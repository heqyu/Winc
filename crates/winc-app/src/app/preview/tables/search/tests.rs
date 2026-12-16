//! `TableSearch` 的测试：按单元格计数、上一处/下一处与绕回、排序后的显示行、正则错误。

use std::collections::HashMap;
use std::time::Duration;

use super::*;
use winc_editor::TableState;
use winc_preview::table::{SheetFilter, SortOrder, read_delimited};

fn table(text: &str) -> Table {
    Table {
        sheets: vec![read_delimited(text, false)],
    }
}

fn view(filters: HashMap<usize, SheetFilter>) -> TableView {
    TableView {
        state: TableState::Loading,
        revision: 1,
        sheet: 0,
        scroll: (0.0, 0.0),
        selection: ((0, 0), (0, 0)),
        card_scroll: 0.0,
        card_closed: false,
        bar_scroll: 0.0,
        bar_revealed: false,
        filters,
        visible_rows: None,
        generation: 0,
        search_rows: None,
        frozen: true,
        widths: Default::default(),
        diff_only: false,
        diff_rows: Vec::new(),
    }
}

fn key(query: &str) -> TableSearchKey {
    TableSearchKey {
        doc: DocumentId(1),
        revision: 1,
        table: 0,
        generation: 0,
        query: query.to_owned(),
        case_sensitive: false,
        whole_word: false,
        regex: false,
    }
}

/// 在样例表上查找 `query`，一次扫描完。
fn search_with(query: &str, filters: HashMap<usize, SheetFilter>) -> TableSearch {
    let table = table("Name,City\nAlice,Paris\nBob,Paris\nCarol,Berlin\n");
    let mut search = TableSearch::default();
    search.update(key(query), &table, &view(filters), Duration::from_secs(1));
    search
}

fn search(query: &str) -> TableSearch {
    search_with(query, HashMap::new())
}

#[test]
fn matches_count_cells_and_wrap_in_both_directions() {
    let mut search = search("paris");
    assert!(search.is_complete());
    assert_eq!(search.matches(), &[(0, 1, 1), (0, 2, 1)]);
    assert_eq!(search.total(), 2);

    // 从表头开始：第一处；同一格再按「下一处」离开这一格。
    assert_eq!(search.next_from((0, 0, 0), false), Some(0));
    assert_eq!(search.current_match(), Some((0, 1, 1)));
    assert_eq!(search.next_from((0, 1, 1), false), Some(1));
    assert_eq!(search.next_from((0, 2, 1), false), Some(0));

    // 反向：选区之前的最后一处，到开头时绕回末尾。
    assert_eq!(search.next_from((0, 2, 1), true), Some(0));
    assert_eq!(search.next_from((0, 0, 0), true), Some(1));
}

#[test]
fn display_rows_follow_the_sort_order() {
    // 按第一列降序：显示行依次是表头、Carol、Bob、Alice。
    let filters = HashMap::from([(
        0usize,
        SheetFilter {
            sort: Some((0, SortOrder::Descending)),
            columns: HashMap::new(),
        },
    )]);
    let search = search_with("paris", filters);
    assert_eq!(search.total(), 2);
    assert_eq!(search.matches(), &[(0, 2, 1), (0, 3, 1)]);
    assert_eq!(search.matches_for(0), &[(0, 2, 1), (0, 3, 1)]);
    assert!(search.matches_for(1).is_empty());
}

#[test]
fn bad_regex_reports_an_error_and_finds_nothing() {
    let table = table("A\n1\n");
    let mut search = TableSearch::default();
    let mut bad = key("(");
    bad.regex = true;
    search.update(bad, &table, &view(HashMap::new()), Duration::from_secs(1));
    assert!(search.error().is_some());
    assert!(search.matches().is_empty());
    assert!(search.is_complete());
}
