//! Legacy numeric resistance filters use decimal digits and saturate at 4.
//! The decimal zero code points are from Python Unicode 16.0.0, matching the
//! fixed Unicode version of character aliases; no locale or NFKC is involved.
use super::service::WikiUserError;
use anyhow::Result;

const MAX_FILTER_DIGITS: usize = 4096;
const DECIMAL_ZEROES: &[u32] = &[
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66,
    0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
    0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10,
    0x104a0, 0x10d30, 0x10d40, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0,
    0x11650, 0x116c0, 0x116d0, 0x116da, 0x11730, 0x118e0, 0x11950, 0x11bf0, 0x11c50, 0x11d50,
    0x11da0, 0x11f50, 0x16130, 0x16a60, 0x16ac0, 0x16b50, 0x16d70, 0x1ccf0, 0x1d7ce, 0x1d7d8,
    0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e5f1, 0x1e950, 0x1fbf0,
];

fn decimal_digit(character: char) -> Option<u8> {
    let codepoint = u32::from(character);
    let index = DECIMAL_ZEROES.partition_point(|zero| *zero <= codepoint);
    let zero = *DECIMAL_ZEROES.get(index.checked_sub(1)?)?;
    let digit = codepoint - zero;
    (digit < 10).then_some(digit as u8)
}

/// Preserve `min(int(num)-1, 3)`: zero and one both select all known monsters.
/// Saturating while scanning avoids overflow and allocating a huge integer.
pub fn minimum_rarity(filter: Option<&str>) -> Result<u8> {
    let Some(filter) = filter else { return Ok(3) };
    if filter.is_empty() || filter.chars().count() > MAX_FILTER_DIGITS {
        return Err(WikiUserError("抗性表筛选数字不能为空，最多 4096 位".into()).into());
    }
    let mut value = 0u8;
    for character in filter.chars() {
        let digit = decimal_digit(character)
            .ok_or_else(|| WikiUserError("抗性表筛选只接受非负十进制数字".into()))?;
        value = (value * 10 + digit).min(4);
    }
    Ok(value.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_filter_keeps_legacy_rarity_semantics_with_overflow_and_unicode() {
        assert_eq!(minimum_rarity(None).unwrap(), 3);
        for (filter, expected) in [
            ("0", 0),
            ("1", 0),
            ("2", 1),
            ("3", 2),
            ("4", 3),
            ("99", 3),
            ("00003", 2),
            ("００３", 2),
            ("٣", 2),
            ("३", 2),
            ("𝟚", 1),
            ("٠０𝟜", 3),
        ] {
            assert_eq!(minimum_rarity(Some(filter)).unwrap(), expected, "{filter}");
        }
        assert_eq!(minimum_rarity(Some(&"9".repeat(4096))).unwrap(), 3);
        for filter in ["", "-1", "+1", "²", "Ⅳ", "1 2", "4.0", "４\n"] {
            assert!(minimum_rarity(Some(filter)).is_err(), "{filter}");
        }
        assert!(minimum_rarity(Some(&"9".repeat(4097))).is_err());
    }
}
