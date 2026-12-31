//! The legacy character-name matching contract, pinned independently of Rust's
//! Unicode version. Database keys must record NORMALIZATION_VERSION.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[path = "casefold.rs"]
mod casefold;

pub const MAX_ALIAS_CHARACTERS: usize = 64;
pub const MAX_ALIAS_BYTES: usize = 256;

/// A standard name retains every candidate (including both traveler variants).
/// An explicit character ID narrows the target to that exact bundled character.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum AliasTarget {
    CanonicalName(String),
    CharacterId(u32),
}

/// Equivalent to Python: "".join(text.casefold().split()).replace("·", "").
/// This deliberately does not apply NFC or compatibility normalization.
pub fn normalize_alias(value: &str) -> String {
    let mut folded = String::with_capacity(value.len());
    for character in value.chars() {
        casefold::push_folded(character, &mut folded);
    }
    folded
        .chars()
        .filter(|character| *character != '·' && !casefold::is_python_whitespace(*character))
        .collect()
}

/// Validate a new display value and return its database lookup key. Reserved
/// numeric/traveler/builtin names are checked by the database/catalog layer.
pub fn validate_alias(value: &str) -> Result<String> {
    ensure!(
        value.len() <= MAX_ALIAS_BYTES && value.chars().count() <= MAX_ALIAS_CHARACTERS,
        "角色别名最多 64 个字符、256 字节"
    );
    ensure!(
        !value.chars().any(char::is_control),
        "角色别名不能包含控制字符"
    );
    let key = normalize_alias(value);
    ensure!(!key.is_empty(), "角色别名不能为空");
    ensure!(
        key.len() <= MAX_ALIAS_BYTES && key.chars().count() <= MAX_ALIAS_CHARACTERS,
        "规范化后的角色别名最多 64 个字符、256 字节"
    );
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_casefold_handles_expansions_and_non_lowercase_pairs() {
        assert_eq!(normalize_alias("Straße STRASSE ẞ"), "strassestrassess");
        assert_eq!(normalize_alias("Σςσ"), "σσσ");
        assert_eq!(normalize_alias("İﬃŉ"), "i\u{307}ffiʼn");
        assert_eq!(normalize_alias("Ꭰꭰ"), "ᎠᎠ");
        assert_ne!(normalize_alias("é"), normalize_alias("e\u{301}"));
        assert_ne!(normalize_alias("Ａ"), normalize_alias("A"));
    }

    #[test]
    fn every_generated_mapping_and_python_whitespace_is_applied() {
        assert_eq!(casefold::UNICODE_VERSION, "16.0.0");
        assert_eq!(casefold::MAPPINGS.len(), 1557);
        for &(source, expected) in casefold::MAPPINGS {
            let mut actual = String::new();
            casefold::push_folded(source, &mut actual);
            assert_eq!(actual, expected, "casefold U+{:04X}", source as u32);
        }
        assert_eq!(casefold::PYTHON_WHITESPACE.len(), 29);
        for &space in casefold::PYTHON_WHITESPACE {
            assert_eq!(normalize_alias(&format!("A{space}·B")), "ab");
        }
        assert_eq!(
            normalize_alias("\u{1c}\u{1d}\u{1e}\u{1f}· 陆 · 赫斯"),
            "陆赫斯"
        );
        assert_eq!(normalize_alias("a\u{200b}b"), "a\u{200b}b");
    }

    #[test]
    fn new_alias_validation_limits_input_and_expanded_key() {
        assert_eq!(validate_alias("  陆 · 赫斯  ").unwrap(), "陆赫斯");
        for value in ["", " · ", "a\0b", "a\nb", "a\u{85}b", "a\u{1c}b"] {
            assert!(validate_alias(value).is_err(), "{value:?}");
        }
        assert!(validate_alias(&"a".repeat(64)).is_ok());
        assert!(validate_alias(&"a".repeat(65)).is_err());
        assert!(validate_alias(&"ß".repeat(32)).is_ok());
        assert!(validate_alias(&"ß".repeat(33)).is_err());
        assert!(validate_alias(&"🦀".repeat(64)).is_ok());
        assert!(validate_alias(&"🦀".repeat(65)).is_err());
    }

    #[test]
    fn tagged_target_roundtrip_preserves_gender_policy_and_numeric_id() {
        for target in [
            AliasTarget::CanonicalName("漂泊者·衍射".into()),
            AliasTarget::CharacterId(1501),
        ] {
            let value = serde_json::to_value(&target).unwrap();
            assert!(value.get("kind").is_some());
            assert_eq!(
                serde_json::from_value::<AliasTarget>(value).unwrap(),
                target
            );
        }
    }
}
