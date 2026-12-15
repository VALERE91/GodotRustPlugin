//! `cargo bench -p gameplay_tags_core`: a 1110-tag table (10 x 10 x 10 leaves + parents),
//! containers of 8 leaves, as an actor's tags would look.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use gameplay_tags_core::{NetCodec, TagContainer, TagCountContainer, TagId, TagQuery, TagTable};

fn names() -> Vec<String> {
    let mut names = Vec::new();
    for a in 0..10 {
        for b in 0..10 {
            for c in 0..10 {
                names.push(format!("A{a}.B{b}.C{c}"));
            }
        }
    }
    names
}

fn bench(c: &mut Criterion) {
    let names = names();
    let (table, _) = TagTable::build(names.iter().map(|n| (n.as_str(), "")));
    let id = |n: &str| table.id(n).unwrap();
    let leaves = [
        "A0.B1.C2", "A1.B2.C3", "A2.B3.C4", "A3.B4.C5", "A4.B5.C6", "A5.B6.C7", "A6.B7.C8",
        "A7.B8.C9",
    ];
    let tags: TagContainer = leaves.iter().map(|&n| id(n)).collect();
    let parents: TagContainer = ["A0", "A3.B4", "A6", "A7.B8.C9"]
        .iter()
        .map(|&n| id(n))
        .collect();
    let query = TagQuery::parse("ALL(A0.B1, A3) AND NOT ANY(A9.B9.C9, A8)", &table).unwrap();
    let codec = NetCodec::new(&table, &[]);
    let encoded = codec.encode(&tags);

    let (hit, miss, exact) = (id("A3.B4"), id("A9"), id("A5.B6.C7"));
    c.bench_function("table_build_1110", |b| {
        b.iter(|| TagTable::build(names.iter().map(|n| (n.as_str(), ""))))
    });
    c.bench_function("has_tag_parent_hit", |b| {
        b.iter(|| black_box(&tags).has_tag(&table, black_box(hit)))
    });
    c.bench_function("has_tag_miss", |b| {
        b.iter(|| black_box(&tags).has_tag(&table, black_box(miss)))
    });
    c.bench_function("has_tag_exact", |b| {
        b.iter(|| black_box(&tags).has_tag_exact(black_box(exact)))
    });
    c.bench_function("has_all_4", |b| {
        b.iter(|| black_box(&tags).has_all(&table, black_box(&parents)))
    });
    c.bench_function("query_matches", |b| {
        b.iter(|| query.matches(&table, black_box(&tags)))
    });
    let leaf: TagId = id("A3.B4.C5");
    let mut counts = TagCountContainer::new();
    let mut changes = Vec::new();
    c.bench_function("count_add_remove", |b| {
        b.iter(|| {
            changes.clear();
            counts.update(&table, black_box(leaf), 1, &mut changes);
            counts.update(&table, black_box(leaf), -1, &mut changes);
        })
    });
    c.bench_function("net_encode_8", |b| {
        b.iter(|| codec.encode(black_box(&tags)))
    });
    c.bench_function("net_decode_8", |b| {
        b.iter(|| codec.decode(black_box(&encoded)))
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
