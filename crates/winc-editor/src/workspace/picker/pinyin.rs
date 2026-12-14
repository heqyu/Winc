//! 汉字的拼音首字母：在快速打开里用拼音首字母筛选中文文件名（`项目笔记.md` 可以输入 `xm` 找到）。
//!
//! 首字母表见 `pinyin_generated.rs`：只收 CJK 统一表意文字（U+4E00 至 U+9FFF）中有拼音读音的
//! 字，多音字的各读音的首字母都算。第一次用到时把整张表解码成每字一个掩码，之后只查表。

use std::cell::RefCell;

use super::pinyin_generated::{FIRST, INITIALS, LAST};

/// 解码好的首字母表：每个字一个 26 位的掩码，第 0 位是 `a`，第 25 位是 `z`。
struct Table {
    /// 各字的掩码，下标是码位减去 [`FIRST`]。
    masks: Vec<u32>,
    /// 解码的次序：同时有多份表时（测试中会临时换成别的表）以最新的一份为准。
    serial: usize,
}

thread_local! {
    /// 当前线程解码好的表；快速打开的打分在几个线程上同时进行，各线程各解一次（约 20 万个字，
    /// 只解一次）。
    static TABLE: RefCell<Option<Table>> = const { RefCell::new(None) };
}

/// 每次解码都加一，取代旧表用。
static NEXT_SERIAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

/// 返回 `code` 的首字母掩码：第 0 位是 `a`，第 25 位是 `z`。没有读音的字、表范围以外的字为 0。
fn mask(code: u32) -> u32 {
    if !(FIRST..=LAST).contains(&code) {
        return 0;
    }
    let (at, current) = ((code - FIRST) as usize, current());
    TABLE.with(|cell| {
        let mut cell = cell.borrow_mut();
        let table = cell.get_or_insert_with(|| Table {
            masks: decode(INITIALS.as_bytes()),
            serial: 0,
        });
        if table.serial != current {
            table.masks = decode(INITIALS.as_bytes());
            table.serial = current;
        }
        table.masks.get(at).copied().unwrap_or(0)
    })
}

/// 返回此刻应当解码的是第几份表。
fn current() -> usize {
    NEXT_SERIAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// 返回 `c` 能否按首字母（或本身）匹配查询字符 `want`（已转小写）。
///
/// `want` 是 `c` 本身，或者 `c` 是汉字且某个读音的首字母是 `want`。
pub(super) fn hits(c: char, want: char) -> bool {
    super::fold(c) == want || initial_is(c, want)
}

/// 返回汉字 `c` 的某个读音的首字母是否是 `letter`；`letter` 不是小写的拉丁字母时总是假。
pub(super) fn initial_is(c: char, letter: char) -> bool {
    if !letter.is_ascii_lowercase() || !(FIRST..=LAST).contains(&(c as u32)) {
        return false;
    }
    let bit = 1u32 << (letter as u32 - 'a' as u32);
    mask(c as u32) & bit != 0
}

/// 把 Base64 解码成每个字 26 位的掩码表，见 `pinyin_generated.rs`。
fn decode(text: &[u8]) -> Vec<u32> {
    let bytes = base64_bytes(text);
    let mut masks = vec![0; (LAST - FIRST + 1) as usize];
    for (at, mask) in masks.iter_mut().enumerate() {
        let bit = at * 26;
        let mut value = 0;
        for i in 0..26 {
            let at = bit + i;
            let byte = bytes.get(at / 8).copied().unwrap_or(0);
            if byte & (1 << (at % 8)) != 0 {
                value |= 1 << i;
            }
        }
        *mask = value;
    }
    masks
}

/// 把 Base64 解码成字节。
fn base64_bytes(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut value = 0u32;
    let mut bits = 0;
    for &c in text {
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        value = value << 6 | u32::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((value >> bits) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests;
