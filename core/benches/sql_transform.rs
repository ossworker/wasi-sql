use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use wasi_sql_core::{count, es_dsl, pagination};

// ==================== COUNT 生成器基准 ====================

fn bench_count(c: &mut Criterion) {
    let mut group = c.benchmark_group("count_generator");

    let simple_sql = "SELECT * FROM users WHERE id > 10";

    let medium_sql = "SELECT u.*, o.amount FROM users u \
        LEFT JOIN orders o ON u.id = o.user_id \
        WHERE u.age > 18 ORDER BY u.id LIMIT 100";

    let complex_sql = "SELECT u.id, u.name, o.amount, p.name as product \
        FROM users u \
        LEFT JOIN orders o ON u.id = o.user_id \
        LEFT JOIN products p ON o.product_id = p.id \
        LEFT JOIN categories c ON p.category_id = c.id \
        WHERE u.status = 'active' AND u.age > 18 AND o.amount > 100 \
        ORDER BY o.created_at DESC LIMIT 50 OFFSET 100";

    group.bench_with_input(BenchmarkId::new("simple", ""), &simple_sql, |b, sql| {
        b.iter(|| count::generate_count(sql).unwrap())
    });
    group.bench_with_input(BenchmarkId::new("simple_cached", ""), &simple_sql, |b, sql| {
        b.iter(|| count::generate_count_cached(sql).unwrap())
    });
    group.bench_with_input(BenchmarkId::new("medium", ""), &medium_sql, |b, sql| {
        b.iter(|| count::generate_count(sql).unwrap())
    });
    group.bench_with_input(BenchmarkId::new("medium_cached", ""), &medium_sql, |b, sql| {
        b.iter(|| count::generate_count_cached(sql).unwrap())
    });
    group.bench_with_input(
        BenchmarkId::new("complex", ""),
        &complex_sql,
        |b, sql| b.iter(|| count::generate_count(sql).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("complex_cached", ""),
        &complex_sql,
        |b, sql| b.iter(|| count::generate_count_cached(sql).unwrap()),
    );

    group.finish();
}

// ==================== 分页生成器基准 ====================

fn bench_pagination(c: &mut Criterion) {
    let mut group = c.benchmark_group("pagination_generator");

    let simple_sql = "SELECT * FROM users WHERE id > 10";

    let complex_sql = "SELECT u.id, u.name, o.amount \
        FROM users u \
        LEFT JOIN orders o ON u.id = o.user_id \
        WHERE u.status = 'active' AND u.age > 18 \
        ORDER BY u.created_at DESC, u.id ASC";

    let with_limit_sql = "SELECT * FROM users WHERE age > 18 ORDER BY id LIMIT 200 OFFSET 50";

    group.bench_with_input(
        BenchmarkId::new("simple_page1", ""),
        &simple_sql,
        |b, sql| b.iter(|| pagination::generate_pagination(sql, 1, 20).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("simple_page1_cached", ""),
        &simple_sql,
        |b, sql| b.iter(|| pagination::generate_pagination_cached(sql, 1, 20).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("simple_page10", ""),
        &simple_sql,
        |b, sql| b.iter(|| pagination::generate_pagination(sql, 10, 20).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("simple_page10_cached", ""),
        &simple_sql,
        |b, sql| b.iter(|| pagination::generate_pagination_cached(sql, 10, 20).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("complex_with_order", ""),
        &complex_sql,
        |b, sql| b.iter(|| pagination::generate_pagination(sql, 5, 50).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("complex_with_order_cached", ""),
        &complex_sql,
        |b, sql| b.iter(|| pagination::generate_pagination_cached(sql, 5, 50).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("re_paginate_existing_limit", ""),
        &with_limit_sql,
        |b, sql| b.iter(|| pagination::generate_pagination(sql, 3, 30).unwrap()),
    );

    group.finish();
}

// ==================== ES DSL 生成器基准 ====================

fn bench_es_dsl(c: &mut Criterion) {
    let mut group = c.benchmark_group("es_dsl_generator");

    let simple_where_sql = "SELECT * FROM users WHERE age > 18";

    let compound_sql = "SELECT * FROM users \
        WHERE age > 18 AND status = 'active' AND city IN ('Beijing', 'Shanghai')";

    let group_by_sql = "SELECT status, COUNT(*), AVG(age) FROM users \
        GROUP BY status ORDER BY count DESC LIMIT 10";

    let full_sql = "SELECT name, age, status FROM users \
        WHERE age > 18 AND status = 'active' AND city IN ('Beijing', 'Shanghai') \
        GROUP BY status \
        ORDER BY age DESC \
        LIMIT 20 OFFSET 10";

    let config = "{}";

    group.bench_with_input(
        BenchmarkId::new("simple_where", ""),
        &simple_where_sql,
        |b, sql| b.iter(|| es_dsl::to_es_dsl(sql, config).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("simple_where_cached", ""),
        &simple_where_sql,
        |b, sql| b.iter(|| es_dsl::to_es_dsl_cached(sql, config).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("compound_conditions", ""),
        &compound_sql,
        |b, sql| b.iter(|| es_dsl::to_es_dsl(sql, config).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("compound_conditions_cached", ""),
        &compound_sql,
        |b, sql| b.iter(|| es_dsl::to_es_dsl_cached(sql, config).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("group_by_with_agg", ""),
        &group_by_sql,
        |b, sql| b.iter(|| es_dsl::to_es_dsl(sql, config).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("full_query", ""),
        &full_sql,
        |b, sql| b.iter(|| es_dsl::to_es_dsl(sql, config).unwrap()),
    );
    group.bench_with_input(
        BenchmarkId::new("full_query_cached", ""),
        &full_sql,
        |b, sql| b.iter(|| es_dsl::to_es_dsl_cached(sql, config).unwrap()),
    );

    group.finish();
}

// ==================== 批量处理吞吐量基准 ====================

fn bench_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("throughput");

    // 生成 100 条不同的 SQL
    let sqls: Vec<String> = (0..100)
        .map(|i| {
            format!(
                "SELECT id, name, email FROM users WHERE id > {} AND status = 'active' ORDER BY id LIMIT {}",
                i * 10,
                20 + i
            )
        })
        .collect();

    group.bench_function("count_100_sqls", |b| {
        b.iter(|| {
            for sql in &sqls {
                count::generate_count(sql).unwrap();
            }
        })
    });

    group.bench_function("count_100_sqls_cached", |b| {
        b.iter(|| {
            for sql in &sqls {
                count::generate_count_cached(sql).unwrap();
            }
        })
    });

    group.bench_function("pagination_100_sqls", |b| {
        b.iter(|| {
            for (i, sql) in sqls.iter().enumerate() {
                pagination::generate_pagination(sql, (i as u32 / 10) + 1, 20).unwrap();
            }
        })
    });

    group.bench_function("pagination_100_sqls_cached", |b| {
        b.iter(|| {
            for (i, sql) in sqls.iter().enumerate() {
                pagination::generate_pagination_cached(sql, (i as u32 / 10) + 1, 20).unwrap();
            }
        })
    });

    group.bench_function("es_dsl_100_sqls", |b| {
        let config = "{}";
        b.iter(|| {
            for sql in &sqls {
                es_dsl::to_es_dsl(sql, config).unwrap();
            }
        })
    });

    group.bench_function("es_dsl_100_sqls_cached", |b| {
        let config = "{}";
        b.iter(|| {
            for sql in &sqls {
                es_dsl::to_es_dsl_cached(sql, config).unwrap();
            }
        })
    });

    group.finish();
}

criterion_group!(benches, bench_count, bench_pagination, bench_es_dsl, bench_throughput);
criterion_main!(benches);
