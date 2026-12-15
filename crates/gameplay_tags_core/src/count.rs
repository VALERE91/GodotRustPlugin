use smallvec::SmallVec;

use crate::container::TagContainer;
use crate::table::{TagId, TagTable};

/// Tags with a reference count, for stacking sources (two stuns: the tag stays until both end).
///
/// Only explicit counts are stored. The count of `A` is the sum of the explicit counts of `A`
/// and every tag under it, read from the table's subtree range, as in Unreal's count container.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagCountContainer {
    /// Explicit counts, sorted by tag, all > 0.
    counts: SmallVec<[(TagId, u32); 8]>,
    /// The tags of `counts`, kept for container queries.
    tags: TagContainer,
}

/// The count of `tag` (explicit + descendants) went from `old` to `new`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountChange {
    pub tag: TagId,
    pub old: u32,
    pub new: u32,
}

impl CountChange {
    /// The tag appeared (0 -> n) or disappeared (n -> 0).
    pub fn is_new_or_removed(&self) -> bool {
        (self.old == 0) != (self.new == 0)
    }
}

impl TagCountContainer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tags with an explicit count > 0, for container queries (`has_tag`, `TagQuery::matches`, ...).
    pub fn tags(&self) -> &TagContainer {
        &self.tags
    }

    pub fn explicit_count(&self, tag: TagId) -> u32 {
        self.counts
            .binary_search_by_key(&tag, |&(t, _)| t)
            .map_or(0, |i| self.counts[i].1)
    }

    /// Explicit count of `tag` plus those of every tag under it.
    pub fn count(&self, table: &TagTable, tag: TagId) -> u32 {
        let start = self.counts.partition_point(|&(t, _)| t < tag);
        let end = table.subtree_end(tag);
        self.counts[start..]
            .iter()
            .take_while(|&&(t, _)| t < end)
            .fold(0u32, |sum, &(_, c)| sum.saturating_add(c))
    }

    /// Adds `delta` to the explicit count of `tag`, clamped to `0..=u32::MAX`. Pushes one change
    /// per count that moved to `changes`: `tag` first, then its ancestors up to the root.
    /// Returns the explicit count actually added (0 if nothing changed).
    pub fn update(
        &mut self,
        table: &TagTable,
        tag: TagId,
        delta: i64,
        changes: &mut Vec<CountChange>,
    ) -> i64 {
        let (i, old) = match self.counts.binary_search_by_key(&tag, |&(t, _)| t) {
            Ok(i) => (i, self.counts[i].1),
            Err(i) => (i, 0),
        };
        let new = (i64::from(old) + delta).clamp(0, i64::from(u32::MAX)) as u32;
        if new == old {
            return 0;
        }
        // Counts of `tag` and its ancestors before the update (saturated sums are not exact deltas).
        let mut before: SmallVec<[(TagId, u32); 8]> = SmallVec::new();
        let mut t = Some(tag);
        while let Some(id) = t {
            before.push((id, self.count(table, id)));
            t = table.parent(id);
        }
        match (old, new) {
            (0, _) => {
                self.counts.insert(i, (tag, new));
                self.tags.add(tag);
            }
            (_, 0) => {
                self.counts.remove(i);
                self.tags.remove(tag);
            }
            _ => self.counts[i].1 = new,
        }
        for (id, old) in before {
            let new = self.count(table, id);
            if new != old {
                changes.push(CountChange { tag: id, old, new });
            }
        }
        i64::from(new) - i64::from(old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_include_descendants_and_report_changes() {
        let (t, _) = TagTable::build(["A.B.C", "A.D"].map(|t| (t, "")));
        let id = |n| t.id(n).unwrap();
        let mut c = TagCountContainer::new();
        let mut changes = Vec::new();

        assert_eq!(c.update(&t, id("A.B.C"), 2, &mut changes), 2);
        let change = |n, old, new| CountChange {
            tag: id(n),
            old,
            new,
        };
        assert_eq!(
            changes,
            [
                change("A.B.C", 0, 2),
                change("A.B", 0, 2),
                change("A", 0, 2)
            ]
        );
        assert!(changes.iter().all(CountChange::is_new_or_removed));

        changes.clear();
        c.update(&t, id("A.D"), 1, &mut changes);
        assert_eq!(changes, [change("A.D", 0, 1), change("A", 2, 3)]);
        assert!(!changes[1].is_new_or_removed());
        assert_eq!(c.count(&t, id("A")), 3);
        assert_eq!(c.explicit_count(id("A")), 0);
        assert!(c.tags().has_tag(&t, id("A.B")));

        // Removing more than present clamps at 0; removing an absent tag changes nothing.
        changes.clear();
        assert_eq!(c.update(&t, id("A.B.C"), -5, &mut changes), -2);
        assert_eq!(
            changes,
            [
                change("A.B.C", 2, 0),
                change("A.B", 2, 0),
                change("A", 3, 1)
            ]
        );
        changes.clear();
        assert_eq!(c.update(&t, id("A.B"), -1, &mut changes), 0);
        assert!(changes.is_empty());
        assert!(!c.tags().has_tag(&t, id("A.B")));
        assert_eq!(c.tags().tags(), [id("A.D")]);
    }
}
