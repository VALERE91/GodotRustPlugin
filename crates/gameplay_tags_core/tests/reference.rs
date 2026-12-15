//! Property tests: every hierarchical query agrees with a naive string-prefix implementation.

use gameplay_tags_core::{CountChange, NetCodec, TagContainer, TagCountContainer, TagId, TagTable};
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

proptest! {
    #[test]
    fn counts_match_naive(tags in prop::collection::vec(tag_name(), 1..20), ops in prop::collection::vec((0usize..64, -3i64..4), 0..30)) {
        let (table, _) = TagTable::build(tags.iter().map(|t| (t.as_str(), "")));
        let n = table.len();
        let name = |id: TagId| table.name(id);
        let mut explicit = vec![0i64; n];
        let naive = |explicit: &[i64], tag: TagId| -> u32 {
            (0..n).filter(|&t| naive_matches(name(t as TagId), name(tag))).map(|t| explicit[t] as u32).sum()
        };
        let mut c = TagCountContainer::new();
        let mut changes = Vec::new();
        for (pick, delta) in ops {
            let tag = (pick % n) as TagId;
            let before: Vec<u32> = (0..n as TagId).map(|t| naive(&explicit, t)).collect();
            let old = explicit[tag as usize];
            explicit[tag as usize] = (old + delta).max(0);
            changes.clear();
            prop_assert_eq!(c.update(&table, tag, delta, &mut changes), explicit[tag as usize] - old);
            let expected: Vec<CountChange> = std::iter::successors(Some(tag), |&t| table.parent(t))
                .map(|t| CountChange { tag: t, old: before[t as usize], new: naive(&explicit, t) })
                .filter(|ch| ch.old != ch.new)
                .collect();
            prop_assert_eq!(&changes, &expected);
            for t in 0..n as TagId {
                prop_assert_eq!(c.count(&table, t), naive(&explicit, t));
                prop_assert_eq!(c.explicit_count(t), explicit[t as usize] as u32);
                prop_assert_eq!(c.tags().has_tag_exact(t), explicit[t as usize] > 0);
            }
        }
    }
}

proptest! {
    #[test]
    fn net_round_trips_and_never_panics(
        tags in prop::collection::vec(tag_name(), 0..40),
        common in prop::collection::vec(0usize..64, 0..8),
        picks in prop::collection::vec(0usize..64, 0..30),
        garbage in prop::collection::vec(any::<u8>(), 0..32),
    ) {
        let (table, _) = TagTable::build(tags.iter().map(|t| (t.as_str(), "")));
        let n = table.len().max(1);
        let ids = |p: &[usize]| -> Vec<TagId> { p.iter().map(|&p| (p % n) as TagId).filter(|&t| usize::from(t) < table.len()).collect() };
        let codec = NetCodec::new(&table, &ids(&common));
        let container: TagContainer = ids(&picks).into_iter().collect();
        prop_assert_eq!(codec.decode(&codec.encode(&container)), Ok(container));
        if let Ok(decoded) = codec.decode(&garbage) {
            prop_assert!(decoded.tags().iter().all(|&t| usize::from(t) < table.len()));
        }
    }
}
