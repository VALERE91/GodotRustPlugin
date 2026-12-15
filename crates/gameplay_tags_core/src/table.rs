use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// Index of a tag in its table, in depth-first pre-order.
pub type TagId = u16;

/// Characters a tag can't contain: query syntax (`(),`), source comments (`#`), quotes, whitespace.
const FORBIDDEN: &[char] = &['(', ')', ',', '#', '"', '\''];

/// The frozen, sorted set of every tag of a project.
#[derive(Debug, Default)]
pub struct TagTable {
    names: Vec<Box<str>>,
    comments: Vec<Box<str>>,
    parents: Vec<Option<TagId>>,
    /// Exclusive end of each tag's subtree: descendants of `t` are `t + 1 .. subtree_end[t]`.
    subtree_end: Vec<TagId>,
    lookup: HashMap<Box<str>, TagId>,
    hash: u64,
}

/// A tag rejected while building a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableError {
    pub tag: String,
    pub reason: &'static str,
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "'{}': {}", self.tag, self.reason)
    }
}

/// A line of a tag source file that isn't a valid tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError {
    /// 1-based.
    pub line: usize,
    pub error: TableError,
}

/// Parse a tag source: one tag per line, text after `#` is the tag's dev comment.
/// Returns `(tag, comment)` pairs; invalid lines are reported and skipped.
pub fn parse_source(text: &str) -> (Vec<(&str, &str)>, Vec<SourceError>) {
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let (tag, comment) = line.split_once('#').unwrap_or((line, ""));
        let tag = tag.trim();
        if tag.is_empty() {
            continue;
        }
        match validate(tag) {
            Ok(()) => entries.push((tag, comment.trim())),
            Err(reason) => errors.push(SourceError {
                line: i + 1,
                error: TableError {
                    tag: tag.into(),
                    reason,
                },
            }),
        }
    }
    (entries, errors)
}

fn validate(tag: &str) -> Result<(), &'static str> {
    if tag.split('.').any(str::is_empty) {
        return Err("empty segment (leading, trailing or doubled '.')");
    }
    if tag
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || FORBIDDEN.contains(&c))
    {
        return Err("contains whitespace or one of ( ) , # \" '");
    }
    Ok(())
}

impl TagTable {
    /// Build a table from `(tag, comment)` entries. Parents are implied (`A.B` adds `A`),
    /// duplicates are merged (the first non-empty comment wins), invalid tags are skipped and reported.
    pub fn build<'a>(
        entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> (Self, Vec<TableError>) {
        // Segment-wise order is pre-order: a parent sorts before its children, and a subtree is contiguous.
        let mut sorted: BTreeMap<Vec<&str>, &str> = BTreeMap::new();
        let mut errors = Vec::new();
        for (tag, comment) in entries {
            if let Err(reason) = validate(tag) {
                errors.push(TableError {
                    tag: tag.into(),
                    reason,
                });
                continue;
            }
            let segments: Vec<&str> = tag.split('.').collect();
            for depth in 1..segments.len() {
                sorted.entry(segments[..depth].to_vec()).or_insert("");
            }
            let slot = sorted.entry(segments).or_insert("");
            if slot.is_empty() {
                *slot = comment;
            }
        }
        if sorted.len() > usize::from(TagId::MAX) {
            errors.push(TableError {
                tag: String::new(),
                reason: "more than 65535 tags",
            });
            return (Self::default(), errors);
        }

        let mut table = Self::default();
        let mut hash = Fnv::new();
        // Ancestors of the current tag: (id, depth).
        let mut stack: Vec<(TagId, usize)> = Vec::new();
        for (id, (segments, comment)) in sorted.into_iter().enumerate() {
            let id = id as TagId;
            while stack
                .last()
                .is_some_and(|&(_, depth)| depth >= segments.len())
            {
                let (done, _) = stack.pop().unwrap();
                table.subtree_end[usize::from(done)] = id;
            }
            let name: Box<str> = segments.join(".").into();
            hash.write(name.as_bytes());
            hash.write(b"\n");
            table.parents.push(stack.last().map(|&(parent, _)| parent));
            table.subtree_end.push(0);
            table.lookup.insert(name.clone(), id);
            table.names.push(name);
            table.comments.push(comment.into());
            stack.push((id, segments.len()));
        }
        let len = table.len() as TagId;
        for (done, _) in stack {
            table.subtree_end[usize::from(done)] = len;
        }
        table.hash = hash.finish();
        (table, errors)
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn id(&self, name: &str) -> Option<TagId> {
        self.lookup.get(name).copied()
    }

    /// Panics if `id` is out of range, like slice indexing: ids come from this table.
    pub fn name(&self, id: TagId) -> &str {
        &self.names[usize::from(id)]
    }

    pub fn comment(&self, id: TagId) -> &str {
        &self.comments[usize::from(id)]
    }

    pub fn parent(&self, id: TagId) -> Option<TagId> {
        self.parents[usize::from(id)]
    }

    /// Exclusive end of `id`'s subtree.
    pub fn subtree_end(&self, id: TagId) -> TagId {
        self.subtree_end[usize::from(id)]
    }

    /// Direct children of `id`.
    pub fn children(&self, id: TagId) -> impl Iterator<Item = TagId> + '_ {
        let end = self.subtree_end(id);
        let mut next = id + 1;
        std::iter::from_fn(move || {
            (next < end).then(|| {
                let child = next;
                next = self.subtree_end(child);
                child
            })
        })
    }

    /// Top-level tags (no parent).
    pub fn roots(&self) -> impl Iterator<Item = TagId> + '_ {
        let len = self.len() as TagId;
        let mut next = 0;
        std::iter::from_fn(move || {
            (next < len).then(|| {
                let root = next;
                next = self.subtree_end(root);
                root
            })
        })
    }

    /// `tag` is `parent` or one of its descendants (`A.B` matches `A`, not the reverse).
    #[inline]
    pub fn matches(&self, tag: TagId, parent: TagId) -> bool {
        parent <= tag && tag < self.subtree_end(parent)
    }

    /// FNV-1a 64 of every name in id order: equal hashes mean equal ids on both peers.
    pub fn hash(&self) -> u64 {
        self.hash
    }
}

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(tags: &[&str]) -> TagTable {
        let (t, errors) = TagTable::build(tags.iter().map(|&t| (t, "")));
        assert!(errors.is_empty(), "{errors:?}");
        t
    }

    fn names(t: &TagTable) -> Vec<&str> {
        (0..t.len() as TagId).map(|i| t.name(i)).collect()
    }

    #[test]
    fn sorts_by_segment_and_implies_parents() {
        let t = table(&["A-C", "A.C", "A.B.D"]);
        // Raw string order would put "A-C" between "A" and "A.B".
        assert_eq!(names(&t), ["A", "A.B", "A.B.D", "A.C", "A-C"]);
        assert_eq!(t.subtree_end(t.id("A").unwrap()), 4);
        assert_eq!(t.parent(t.id("A.B.D").unwrap()), t.id("A.B"));
        assert_eq!(t.parent(t.id("A-C").unwrap()), None);
    }

    #[test]
    fn matches_is_hierarchical_one_way() {
        let t = table(&["A.B.C", "A.D", "AB"]);
        let id = |n| t.id(n).unwrap();
        assert!(t.matches(id("A.B.C"), id("A")));
        assert!(t.matches(id("A.B"), id("A.B")));
        assert!(!t.matches(id("A"), id("A.B")));
        assert!(!t.matches(id("AB"), id("A")));
        assert!(!t.matches(id("A.D"), id("A.B")));
    }

    #[test]
    fn children_and_roots() {
        let t = table(&["A.B.C", "A.D", "E"]);
        let id = |n| t.id(n).unwrap();
        assert_eq!(
            t.children(id("A")).collect::<Vec<_>>(),
            [id("A.B"), id("A.D")]
        );
        assert_eq!(t.children(id("A.D")).count(), 0);
        assert_eq!(t.roots().collect::<Vec<_>>(), [id("A"), id("E")]);
    }

    #[test]
    fn rejects_invalid_tags_and_keeps_the_rest() {
        let (t, errors) = TagTable::build([
            ("A..B", ""),
            ("A B", ""),
            ("Ok", ""),
            ("x(", ""),
            (".A", ""),
        ]);
        assert_eq!(names(&t), ["Ok"]);
        assert_eq!(errors.len(), 4);
    }

    #[test]
    fn duplicates_merge_and_keep_first_comment() {
        let (t, _) = TagTable::build([("A.B", ""), ("A", "root"), ("A", "other"), ("A.B", "leaf")]);
        assert_eq!(t.len(), 2);
        assert_eq!(t.comment(t.id("A").unwrap()), "root");
        assert_eq!(t.comment(t.id("A.B").unwrap()), "leaf");
    }

    #[test]
    fn hash_depends_on_names_not_input_order() {
        assert_eq!(table(&["A.B", "C"]).hash(), table(&["C", "A.B"]).hash());
        assert_ne!(table(&["A.B", "C"]).hash(), table(&["A.B", "D"]).hash());
    }

    #[test]
    fn parse_source_lines() {
        let src = "# header\nA.B   # the comment\n\n  C\nbad tag\n";
        let (entries, errors) = parse_source(src);
        assert_eq!(entries, [("A.B", "the comment"), ("C", "")]);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].line, 5);
    }
}
