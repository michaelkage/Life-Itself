use criterion::{black_box, criterion_group, criterion_main, Criterion};
use sre_core::DeterministicRng;

fn deterministic_rng(c: &mut Criterion) {
    c.bench_function("deterministic_rng/next_u64", |b| {
        let mut rng = DeterministicRng::seeded(0x5EED);
        b.iter(|| black_box(rng.next_u64()));
    });
}

criterion_group!(benches, deterministic_rng);
criterion_main!(benches);
