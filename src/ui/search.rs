//! Search terms shared by the jump dialog and the library panel.

/// Lowercased query split on whitespace; blank input gives no terms.
pub fn terms(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// True when every term is a substring of `hay`. `hay` must already be
/// lowercased by the caller. No terms matches everything.
pub fn matches(terms: &[String], hay: &str) -> bool {
    terms.iter().all(|w| hay.contains(w.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_fold_cyrillic_case() {
        assert_eq!(terms("КИНО звез"), ["кино", "звез"]);
        assert_eq!(terms("  Kino \t ЗВЕЗДА "), ["kino", "звезда"]);
    }

    #[test]
    fn matches_requires_every_term() {
        let t = terms("КИНО звез");
        assert!(matches(&t, "кино звезда по имени солнце"));
        assert!(!matches(&t, "кино группа крови"));
        assert!(!matches(&t, "звезда"));
    }

    #[test]
    fn empty_query_matches_everything() {
        assert!(terms("").is_empty());
        assert!(terms("   ").is_empty());
        assert!(matches(&[], "anything"));
        assert!(matches(&[], ""));
    }
}
