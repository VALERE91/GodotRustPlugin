//! Property tests: every hierarchical query agrees with a naive string-prefix implementation.

use gameplay_tags_core::{TagContainer, TagId, TagTable};
use proptest::prelude::*;

/// Is `tag` equal to `parent` or below it, by name.
fn naive_matches(tag: &str, parent: &str) -> bool {
    tag == parent
        || tag
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Tag names from a small alphabet (incl. '-' and '_', which sort around '.') so trees overlap.
fn tag_name() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop::sample::select(vec!["A", "B", "A-B", "a_1", "AB"]),
        1..4,
    )
    .prop_map(|s| s.join("."))
}

fn setup() -> impl Strategy<Value = (Vec<String>, Vec<usize>, Vec<usize>)> {
    prop::collection::vec(tag_name(), 1..20).prop_flat_map(|tags| {
        // Picks are indices into the table (which also holds the implied parents): bounded later.
        let picks = prop::collection::vec(0usize..64, 0..6);
        (Just(tags), picks.clone(), picks)
    })
}

proptest! {
    #[test]
    fn container_queries_match_naive((tags, a, b) in setup()) {
        let (table, errors) = TagTable::build(tags.iter().map(|t| (t.as_str(), "")));
        prop_assert!(errors.is_empty());
        let n = table.len();
        let ids = |picks: &[usize]| -> Vec<TagId> { picks.iter().map(|&p| (p % n) as TagId).collect() };
        let (a, b) = (ids(&a), ids(&b));
        let ca: TagContainer = a.iter().copied().collect();
        let cb: TagContainer = b.iter().copied().collect();
        let name = |id: TagId| table.name(id);
        let has = |c: &[TagId], tag: TagId| c.iter().any(|&t| naive_matches(name(t), name(tag)));

        for tag in 0..n as TagId {
            prop_assert_eq!(ca.has_tag(&table, tag), has(&a, tag), "has_tag {}", name(tag));
            for other in 0..n as TagId {
                prop_assert_eq!(table.matches(tag, other), naive_matches(name(tag), name(other)));
            }
            if let Some(parent) = table.parent(tag) {
                prop_assert!(naive_matches(name(tag), name(parent)) && parent != tag);
            }
        }
        prop_assert_eq!(ca.has_any(&table, &cb), b.iter().any(|&t| has(&a, t)));
        prop_assert_eq!(ca.has_all(&table, &cb), b.iter().all(|&t| has(&a, t)));
        let filtered: Vec<TagId> = ca.filter(&table, &cb).tags().to_vec();
        let expected: TagContainer = a.iter().copied().filter(|&t| b.iter().any(|&o| naive_matches(name(t), name(o)))).collect();
        prop_assert_eq!(filtered, expected.tags().to_vec());
    }
}
