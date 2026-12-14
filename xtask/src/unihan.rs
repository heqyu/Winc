//! 由 Unihan 数据库生成汉字拼音首字母表：`winc-editor/src/workspace/picker/pinyin_generated.rs`。
//!
//! 用法：`cargo xtask unihan <Unihan_Readings.txt>`。文件来自
//! <https://www.unicode.org/Public/UCD/latest/ucd/Unihan.zip> 中的 `Unihan_Readings.txt`，不随仓库
//! 保存：只在需要更新读音时下载，生成结果提交进仓库，CI 不必联网。
//!
//! 取 `kHanyuPinyin` 中每个字各节的读音（每节是一个用法下的读音），并以 `kMandarin` 补上没有
//! `kHanyuPinyin` 的字；多音字把各读音的首字母都记下来（`行` 同时是 `h` 和 `x`），按首字母筛选
//! 时不至于漏掉。结果按码位升序，只列有读音的字。

use std::fmt::Write as _;
use std::path::Path;

/// 首字母表的范围：CJK 统一表意文字的起点与终点（U+4E00 至 U+9FFF）。
pub const FIRST: u32 = 0x4E00;
/// 见 [`FIRST`]。
pub const LAST: u32 = 0x9FFF;

/// 生成首字母表，写到 `out`（仓库根目录下的 `winc-editor/src/workspace/picker/pinyin_generated.rs`）。
///
/// # Errors
///
/// 读不了 `readings`，或读不出任何读音时返回原因。
pub fn generate(readings: &Path, out: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(readings)
        .map_err(|e| format!("读不了 {}：{e}", readings.display()))?;
    let table = parse(&text);
    if table.is_empty() {
        return Err(format!("{} 里没有汉字读音", readings.display()));
    }
    let code = render(&table);
    std::fs::write(out, code).map_err(|e| format!("写不了 {}：{e}", out.display()))?;
    println!(
        "{} 个字，{} 字节",
        table.len(),
        std::fs::metadata(out).map_or(0, |m| m.len())
    );
    Ok(())
}

/// 返回（码位，首字母的位掩码），按码位升序；掩码的第 0 位是 `a`，第 25 位是 `z`。
///
/// 只看 [`FIRST`] 到 [`LAST`] 的字。`kHanyuPinyin` 的值为 `节:读音,读音 …`，各节之间用空格
/// 分开；`kMandarin` 的值为一个带声调的拼音。
pub fn parse(text: &str) -> Vec<(u32, u32)> {
    let mut masks: std::collections::BTreeMap<u32, u32> = Default::default();
    let mut add = |code: u32, syllable: &str| {
        if let Some(bit) = initial_bit(syllable) {
            *masks.entry(code).or_default() |= bit;
        }
    };
    for line in text.lines() {
        let mut fields = line.split('\t');
        let (Some(code), Some(field), Some(value)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(code) = code
            .strip_prefix("U+")
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        else {
            continue;
        };
        if !(FIRST..=LAST).contains(&code) {
            continue;
        }
        match field {
            "kHanyuPinyin" => {
                for section in value.split_whitespace() {
                    let readings = section.split_once(':').map_or("", |(_, r)| r);
                    for syllable in readings.split(',') {
                        add(code, syllable);
                    }
                }
            }
            "kMandarin" => add(code, value.trim()),
            _ => {}
        }
    }
    masks.into_iter().collect()
}

/// 返回拼音 `syllable` 的首字母对应的位；不是拼音或首字母不是英文字母时为 `None`。
///
/// 声调标在元音上（`zhǎng` 的 `ǎ`），也有末尾标数字的写法（`zhang3`）。先把声调还原成基础
/// 元音、去掉末尾的数字，再看开头的字母。
fn initial_bit(syllable: &str) -> Option<u32> {
    let base: String = syllable
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || ('\u{00c0}'..='\u{01ff}').contains(c))
        .map(|c| match c {
            'ā' | 'á' | 'ǎ' | 'à' | 'a' => 'a',
            'ē' | 'é' | 'ě' | 'è' | 'e' => 'e',
            'ī' | 'í' | 'ǐ' | 'ì' | 'i' => 'i',
            'ō' | 'ó' | 'ǒ' | 'ò' | 'o' => 'o',
            'ū' | 'ú' | 'ǔ' | 'ù' | 'ü' | 'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' => 'u',
            'ń' | 'ň' | 'ǹ' => 'n',
            'ḿ' => 'm',
            c => c,
        })
        .collect();
    let first = base.chars().next()?.to_ascii_lowercase();
    first
        .is_ascii_lowercase()
        .then(|| 1u32 << (first as u32 - 'a' as u32))
}

/// 返回生成的首字母表的源代码。
///
/// 掩码按 [`FIRST`] 到 [`LAST`] 逐字排列，每个 13 位（字母表的前半、后半各一片，没读音时为 0），
/// 低字节在前，再以 Base64 写成一段字符串：20000 多个字共约 19 KB。不逐个写成字面量：那样约
/// 700 KB，读表时也不必查找。
fn render(table: &[(u32, u32)]) -> String {
    const CHUNK: usize = 96;
    let count = (LAST - FIRST + 1) as usize;
    let mut bits = vec![0u8; count * 26 / 8];
    for (code, mask) in table {
        let at = (*code - FIRST) as usize;
        let (low, high) = (mask & 0x1fff, mask >> 13);
        let mut bit = at * 26;
        for value in [low, high] {
            for i in 0..13 {
                if value & (1 << i) != 0 {
                    bits[bit / 8] |= 1 << (bit % 8);
                }
                bit += 1;
            }
        }
    }
    let encoded = base64(&bits);
    let header =
        "//! 汉字拼音首字母表：由 `cargo xtask unihan <Unihan_Readings.txt>` 根据 Unicode 的
//! Unihan 数据库生成，不要手动修改。
//!
//! 每个字 26 位，第 0 位到第 12 位是首字母 a 到 m，第 13 位到第 25 位是 n 到 z，多音字的各读音
//! 的首字母都置位；位按码位从 FIRST 起依次排列，8 位一字节，低字节在前，再以 Base64 写成下面的
//! 一段字符串。

pub(super) const FIRST: u32 = 0x4e00;
/// 见 [`FIRST`]。
pub(super) const LAST: u32 = 0x9fff;

/// 各字的拼音首字母，见模块文档。
pub(super) static INITIALS: &str = concat!(
";
    let mut out = String::from(header);
    for chunk in encoded.as_bytes().chunks(CHUNK) {
        let _ = writeln!(
            out,
            "    \"{}\",",
            std::str::from_utf8(chunk).unwrap_or_default()
        );
    }
    out.push_str(
        ");
",
    );
    out
}

/// 返回 `bytes` 的 Base64。
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut n = 0u32;
        for (i, &b) in chunk.iter().enumerate() {
            n |= u32::from(b) << (16 - 8 * i);
        }
        for i in 0..chunk.len() + 1 {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 0x3f) as usize] as char);
        }
        for _ in chunk.len() + 1..4 {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_encoding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
    }

    #[test]
    fn readings_give_the_initial_bits_of_each_character() {
        let text = "\
#\tkMandarin\n\
U+4E00\tkMandarin\tyī\n\
#\tkHanyuPinyin\n\
U+884C\tkHanyuPinyin\t20811.060:háng,xìng,xíng,hàng,héng\n\
U+9F99\tkHanyuPinyin\t0001.010:lóng\n\
U+3400\tkHanyuPinyin\t0001.010:qiū\n\
U+9F4A\tkMandarin\tqí\n";
        assert_eq!(
            parse(text),
            [
                (0x4e00, 1 << 24),
                (0x884c, (1 << 7) | (1 << 23)),
                (0x9f4a, 1 << 16),
                (0x9f99, 1 << 11)
            ]
        );
    }

    #[test]
    fn syllables_with_tones_kept_in_front_explain_their_initial() {
        assert_eq!(initial_bit("zhǎng"), Some(1 << 25));
        assert_eq!(initial_bit("àng"), Some(1));
        assert_eq!(initial_bit("nǚ"), Some(1 << 13));
        assert_eq!(initial_bit("zhang3"), Some(1 << 25));
        assert_eq!(initial_bit(""), None);
        assert_eq!(initial_bit("∅"), None);
    }
}
