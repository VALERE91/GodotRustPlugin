use smallvec::SmallVec;

use crate::table::{TagId, TagTable};

/// A set of explicit tags, sorted by id. Hierarchical queries (`has_tag(A)` is true for a
/// container holding `A.B`) are answered from the table's subtree ranges, so parents are never stored.
///
/// Every id must come from the table passed to the queries: ids are not checked here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TagContainer {
    tags: SmallVec<[TagId; 8]>,
}

impl TagContainer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Explicit tags, sorted by id.
    pub fn tags(&self) -> &[TagId] {
        &self.tags
    }

    pub fn len(&self) -> usize {
        self.tags.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    pub fn clear(&mut self) {
        self.tags.clear();
    }

    /// Returns false if `tag` was already there.
    pub fn add(&mut self, tag: TagId) -> bool {
        match self.tags.binary_search(&tag) {
            Ok(_) => false,
            Err(i) => {
                self.tags.insert(i, tag);
                true
            }
        }
    }

    /// Removes `tag` itself (exact, as in Unreal: removing `A` keeps `A.B`). Returns false if absent.
    pub fn remove(&mut self, tag: TagId) -> bool {
        match self.tags.binary_search(&tag) {
            Ok(i) => {
                self.tags.remove(i);
                true
            }
            Err(_) => false,
        }
    }

    pub fn append(&mut self, other: &TagContainer) {
        for &tag in &other.tags {
            self.add(tag);
        }
    }

    pub fn has_tag_exact(&self, tag: TagId) -> bool {
        self.tags.binary_search(&tag).is_ok()
    }

    /// Some explicit tag is `tag` or one of its descendants.
    pub fn has_tag(&self, table: &TagTable, tag: TagId) -> bool {
        let i = self.tags.partition_point(|&t| t < tag);
        self.tags
            .get(i)
            .is_some_and(|&t| t < table.subtree_end(tag))
    }

    /// False when `other` is empty.
    pub fn has_any(&self, table: &TagTable, other: &TagContainer) -> bool {
        other.tags.iter().any(|&t| self.has_tag(table, t))
    }

    /// True when `other` is empty.
    pub fn has_all(&self, table: &TagTable, other: &TagContainer) -> bool {
        other.tags.iter().all(|&t| self.has_tag(table, t))
    }

    /// False when `other` is empty.
    pub fn has_any_exact(&self, other: &TagContainer) -> bool {
        other.tags.iter().any(|&t| self.has_tag_exact(t))
    }

    /// True when `other` is empty.
    pub fn has_all_exact(&self, other: &TagContainer) -> bool {
        other.tags.iter().all(|&t| self.has_tag_exact(t))
    }

    /// The tags of `self` that are, or are under, a tag of `other`.
    pub fn filter(&self, table: &TagTable, other: &TagContainer) -> TagContainer {
        let tags = self
            .tags
            .iter()
            .copied()
            .filter(|&t| other.tags.iter().any(|&o| table.matches(t, o)));
        Self {
            tags: tags.collect(),
        }
    }

    /// The tags in both.
    pub fn filter_exact(&self, other: &TagContainer) -> TagContainer {
        Self {
            tags: self
                .tags
                .iter()
                .copied()
                .filter(|&t| other.has_tag_exact(t))
                .collect(),
        }
    }
}

impl FromIterator<TagId> for TagContainer {
    fn from_iter<I: IntoIterator<Item = TagId>>(iter: I) -> Self {
        let mut tags: SmallVec<[TagId; 8]> = iter.into_iter().collect();
        tags.sort_unstable();
        tags.dedup();
        Self { tags }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (TagTable, impl Fn(&[&str]) -> TagContainer) {
        let (t, _) = TagTable::build(["A.B.C", "A.D", "E.F"].map(|t| (t, "")));
        let names: Vec<(String, TagId)> = ["A", "A.B", "A.B.C", "A.D", "E", "E.F"]
            .iter()
            .map(|&n| (n.to_string(), t.id(n).unwrap()))
            .collect();
        let make = move |tags: &[&str]| {
            tags.iter()
                .map(|n| names.iter().find(|(m, _)| m == n).unwrap().1)
                .collect()
        };
        (t, make)
    }

    #[test]
    fn has_tag_includes_parents_of_explicit_tags() {
        let (t, c) = setup();
        let x = c(&["A.B.C"]);
        let id = |n| t.id(n).unwrap();
        assert!(x.has_tag(&t, id("A")));
        assert!(x.has_tag(&t, id("A.B")));
        assert!(x.has_tag(&t, id("A.B.C")));
        assert!(!x.has_tag(&t, id("A.D")));
        assert!(!x.has_tag(&t, id("E")));
        assert!(!x.has_tag_exact(id("A")));
        assert!(!c(&["A"]).has_tag(&t, id("A.B")));
    }

    #[test]
    fn any_all_and_empty_rules() {
        let (t, c) = setup();
        let x = c(&["A.B.C", "E"]);
        assert!(x.has_any(&t, &c(&["A.D", "A.B"])));
        assert!(!x.has_any(&t, &c(&["A.D", "E.F"])));
        assert!(x.has_all(&t, &c(&["A", "E"])));
        assert!(!x.has_all(&t, &c(&["A", "E.F"])));
        assert!(!x.has_any_exact(&c(&["A"])));
        assert!(x.has_all_exact(&c(&["E", "A.B.C"])));
        // Unreal's rules for an empty argument.
        assert!(!x.has_any(&t, &c(&[])));
        assert!(x.has_all(&t, &c(&[])));
        assert!(!x.has_any_exact(&c(&[])));
        assert!(x.has_all_exact(&c(&[])));
    }

    #[test]
    fn add_remove_append_filter() {
        let (t, c) = setup();
        let mut x = c(&["A.B"]);
        assert!(x.add(t.id("A").unwrap()));
        assert!(!x.add(t.id("A").unwrap()));
        assert!(x.remove(t.id("A").unwrap()));
        assert!(!x.remove(t.id("A").unwrap()));
        assert_eq!(x, c(&["A.B"]));
        x.append(&c(&["E.F", "A.B"]));
        assert_eq!(x, c(&["A.B", "E.F"]));
        assert_eq!(
            c(&["A.B.C", "A.D", "E.F"]).filter(&t, &c(&["A.B", "E"])),
            c(&["A.B.C", "E.F"])
        );
        assert_eq!(c(&["A.B", "E"]).filter_exact(&c(&["E", "A"])), c(&["E"]));
    }
}
