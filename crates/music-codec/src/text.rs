//! One decoding policy for tag text that predates UTF-8.
//!
//! Chinese taggers wrote GBK bytes into ID3v2.3 frames that declare ISO-8859-1, and into
//! WAV `LIST/INFO` values that have no declared encoding at all. Decoding those by the
//! declared latin-1 or by UTF-8 lossy turns every Chinese title into mojibake
//! (`ÎÒ¾ÍÔÚÄãÉí±ß`) or replacement characters (`����`), and the lossy route destroys the
//! bytes so no later stage can recover them.
//!
//! Both readers therefore hand raw bytes here: valid UTF-8 wins (modern writers), then a
//! strict GB18030 decode when the bytes really look like GBK, then a lossy UTF-8 fallback
//! for WAV. The ID3 crate has already decoded Latin-1 frames by the time we see them, so
//! [`repair_latin1`] rebuilds the original bytes (latin-1 is byte-preserving) and runs the
//! same GBK test.

use std::borrow::Cow;

/// Decodes one tag value from its raw bytes.
///
/// Returns `None` for an empty value. Invalid UTF-8 that is not plausible GB18030 falls back
/// to lossy UTF-8 so a damaged but readable value still shows up (with `U+FFFD`).
pub fn decode(raw: &[u8]) -> Option<String> {
    let raw = trim_nuls(raw);
    if raw.is_empty() {
        return None;
    }
    let text = match std::str::from_utf8(raw) {
        Ok(text) => text.to_owned(),
        Err(_) => gb18030_text(raw).unwrap_or_else(|| String::from_utf8_lossy(raw).into_owned()),
    };
    (!is_damage_only(&text)).then_some(text)
}

/// A value made only of `U+FFFD` (or blanks) carries no text. Some WAV files were written
/// with already-destroyed values; returning `None` lets the scanner fall back to the file
/// name instead of showing a row of replacement boxes.
pub fn is_damage_only(text: &str) -> bool {
    !text
        .chars()
        .any(|ch| ch != '\u{FFFD}' && !ch.is_whitespace())
}

/// Repairs a string the ID3 crate decoded as ISO-8859-1 whose bytes are really GB18030.
///
/// Returns `None` when the string is not Latin-1-only, is plain ASCII, or the GB18030
/// reading does not look like real GBK text. Genuine Western titles such as `Kokowääh 2`
/// and `Cécile Corbel` must survive untouched: their accented letters form a GBK pair only
/// by accident, and the result is a lone Han character glued to the rest of the Latin word.
pub fn repair_latin1(text: &str) -> Option<String> {
    if text.is_empty() || text.is_ascii() {
        return None;
    }
    if !text.chars().all(|c| u32::from(c) <= 0xFF) {
        return None;
    }
    let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
    if !has_multibyte_run(&bytes) {
        return None;
    }
    let repaired = gb18030_strict(&bytes)?;
    let looks_like_gbk = looks_chinese(&repaired) || has_non_latin_script(&repaired);
    (looks_like_gbk && repaired != text).then_some(repaired)
}

/// Strict GB18030 decode of untagged bytes (WAV), accepted when the input could be GBK.
///
/// A Chinese character is at least two high bytes in GBK, and a GBK pair may end in an
/// ASCII letter, so real GBK text virtually always contains a run of adjacent non-ASCII
/// bytes. A Latin-1 word with one accented letter (`Cécile`, `Mötley Crüe`) has only
/// isolated high bytes; rejecting those keeps Western values out of the fallback path.
fn gb18030_text(bytes: &[u8]) -> Option<String> {
    if !has_multibyte_run(bytes) {
        return None;
    }
    let text = gb18030_strict(bytes)?;
    (!has_broken_characters(&text)).then_some(text)
}

/// Strict decode: `None` as soon as one byte sequence is malformed.
fn gb18030_strict(bytes: &[u8]) -> Option<String> {
    let decoded =
        encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes)?;
    // `Cow` borrows for ASCII-only input; owned text comes from the decoder.
    Some(match decoded {
        Cow::Borrowed(text) => text.to_owned(),
        Cow::Owned(text) => text,
    })
}

/// True when two or more bytes >= 0x80 are adjacent.
fn has_multibyte_run(bytes: &[u8]) -> bool {
    let mut run = 0u32;
    for &byte in bytes {
        if byte >= 0x80 {
            run += 1;
            if run >= 2 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

/// Reject decodes that landed on controls, private-use code points or replacement chars;
/// those mean the bytes were not GBK after all.
fn has_broken_characters(text: &str) -> bool {
    text.chars().any(|ch| {
        ch == '\u{FFFD}'
            || (ch.is_control() && !ch.is_whitespace())
            || matches!(ch, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}')
    })
}

/// At least one Han ideograph or CJK punctuation mark, and no lone Han followed by a
/// Latin letter.
///
/// The second rule catches `Kokowääh`, where the two adjacent umlauts form one GBK pair and
/// the Han character is immediately followed by the rest of the word. A Han character that
/// continues a run (`周杰伦Jay`) or ends the value (`A片`, `她 (Live)`) is real text.
fn looks_chinese(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut any_cjk = false;
    for (index, &ch) in chars.iter().enumerate() {
        if is_han(ch) || is_cjk_punctuation(ch) {
            any_cjk = true;
        }
        if !is_han(ch) {
            continue;
        }
        let previous_is_han = index > 0 && is_han(chars[index - 1]);
        let next_is_han = chars.get(index + 1).is_some_and(|&c| is_han(c));
        let precedes_letter = chars
            .get(index + 1)
            .is_some_and(|c| c.is_ascii_alphabetic());
        if precedes_letter && !previous_is_han && !next_is_han {
            return false;
        }
    }
    any_cjk
}

/// Scripts that GB2312/GBK carry besides Han: Cyrillic, Greek, kana, bopomofo and Hangul.
/// A decoded value containing one of these cannot have come from Latin-1 text.
fn has_non_latin_script(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(ch,
            '\u{0370}'..='\u{03FF}'
            | '\u{0400}'..='\u{04FF}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3100}'..='\u{312F}'
            | '\u{AC00}'..='\u{D7A3}')
    })
}

fn is_han(ch: char) -> bool {
    matches!(ch, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}')
}

fn is_cjk_punctuation(ch: char) -> bool {
    matches!(ch, '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FFEF}')
}

fn trim_nuls(raw: &[u8]) -> &[u8] {
    let start = raw.iter().position(|&b| b != 0).unwrap_or(raw.len());
    let end = raw.iter().rposition(|&b| b != 0).map_or(start, |i| i + 1);
    &raw[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `我就在你身边` as GBK, the bytes an old ID3v2.3 writer puts behind encoding byte 0.
    const WO_JIU: &[u8] = b"\xce\xd2\xbe\xcd\xd4\xda\xc4\xe3\xc9\xed\xb1\xdf";

    #[test]
    fn gbk_bytes_decode_to_chinese() {
        assert_eq!(decode(WO_JIU).as_deref(), Some("我就在你身边"));
    }

    #[test]
    fn utf8_still_wins() {
        assert_eq!(
            decode("夜空中最亮的星".as_bytes()).as_deref(),
            Some("夜空中最亮的星")
        );
    }

    #[test]
    fn empty_and_nul_only_values_are_none() {
        assert_eq!(decode(b""), None);
        assert_eq!(decode(b"\0\0"), None);
        assert_eq!(decode("\0夜\0".as_bytes()).as_deref(), Some("夜"));
    }

    #[test]
    fn undecodable_bytes_fall_back_to_lossy_utf8() {
        let decoded = decode(b"abc\xff").unwrap();
        assert!(decoded.contains('\u{FFFD}'));
    }

    #[test]
    fn damage_only_values_are_dropped() {
        // Some WAV files store literal U+FFFD bytes; a row of boxes is worse than the
        // file name, so the value becomes absent.
        assert_eq!(decode("\u{FFFD}\u{FFFD} ".as_bytes()), None);
        assert!(is_damage_only(" \u{FFFD}"));
        assert!(!is_damage_only("\u{FFFD}A"));
    }

    #[test]
    fn gbk_carries_cyrillic_kana_and_vietnamese_too() {
        // GB2312 rows 5/7/8 hold kana, Cyrillic and pinyin letters. Rejecting them as
        // "not Chinese" would leave real non-Chinese tags as replacement characters.
        assert_eq!(decode(b"\xa7\xef\xa7\xe4\xa7\xe0").as_deref(), Some("это"));
        assert_eq!(
            decode(b"\xa5\xec\xa5\xe2\xa5\xf3").as_deref(),
            Some("レモン")
        );
        assert_eq!(
            decode(b"? Sao B\xa8\xa6 Kh?ng").as_deref(),
            Some("? Sao Bé Kh?ng")
        );
    }

    #[test]
    fn a_single_chinese_character_before_latin_text_survives() {
        assert_eq!(decode(b"\xb0\xa2YueYue").as_deref(), Some("阿YueYue"));
    }

    #[test]
    fn latin1_mojibake_is_repaired() {
        assert_eq!(
            repair_latin1("ÎÒ¾ÍÔÚÄãÉí±ß").as_deref(),
            Some("我就在你身边")
        );
        assert_eq!(repair_latin1("ÈÎÏÍÆë").as_deref(), Some("任贤齐"));
        assert_eq!(repair_latin1("Ëý (Live)").as_deref(), Some("她 (Live)"));
    }

    #[test]
    fn genuine_western_titles_are_left_alone() {
        for title in [
            "Kokowääh 2 (Original Motion Picture Soundtrack)",
            "DAISHI DANCE&Cécile Corbel",
            "Blüchel & Von Deylen",
            "Álvaro Soler-Sofía",
            "Björk",
            "Mötley Crüe",
            "Café Déjà Vu",
        ] {
            assert_eq!(repair_latin1(title), None, "{title} must not be rewritten");
        }
    }

    #[test]
    fn a_single_chinese_character_survives() {
        // `A片` in GBK is `41 C6 AC`, i.e. one adjacent high-byte pair.
        assert_eq!(repair_latin1("AÆ¬").as_deref(), Some("A片"));
    }

    #[test]
    fn ascii_and_non_latin1_values_are_left_alone() {
        assert_eq!(repair_latin1("DINOSAUR"), None);
        assert_eq!(repair_latin1("晴天"), None);
        assert_eq!(repair_latin1(""), None);
    }

    #[test]
    fn gbk_with_ascii_prefix_is_repaired() {
        // "4019 倒数" as GBK; the digits survive, the title does not.
        let mut bytes = b"4019 ".to_vec();
        bytes.extend_from_slice(b"\xb5\xb9\xca\xfd");
        assert_eq!(decode(&bytes).as_deref(), Some("4019 倒数"));
        assert_eq!(repair_latin1("4019 µ¹Êý").as_deref(), Some("4019 倒数"));
    }
}
