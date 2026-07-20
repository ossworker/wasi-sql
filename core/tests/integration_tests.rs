//! Integration tests for wasi-sql-core
//! Tests the public API as an external consumer would use it.

use serde_json::{json, Value as JsonValue};
use wasi_sql_core::count::generate_count;
use wasi_sql_core::es_dsl::to_es_dsl;
use wasi_sql_core::pagination::generate_pagination;

// ============================================================
// COUNT 集成测试 - End-to-end scenarios
// ============================================================

#[test]
fn test_count_complex_query_with_multiple_conditions() {
    let sql = "SELECT u.id, u.name, o.total FROM users u \
               INNER JOIN orders o ON u.id = o.user_id \
               WHERE u.age > 18 AND o.status = 'paid' \
               ORDER BY o.total DESC LIMIT 50";
    let result = generate_count(sql).unwrap();
    let upper = result.to_uppercase();
    assert!(upper.contains("COUNT(1)"));
    assert!(upper.contains("JOIN"));
    assert!(!upper.contains("ORDER BY"));
    assert!(!upper.contains("LIMIT"));
}

#[test]
fn test_count_subquery_not_affected() {
    let sql = "SELECT * FROM users WHERE id IN (SELECT user_id FROM orders)";
    let result = generate_count(sql).unwrap();
    let upper = result.to_uppercase();
    assert!(upper.contains("COUNT(1)"));
    // The subquery should still be there
    assert!(upper.contains("SELECT"));
}

#[test]
fn test_count_multiple_left_joins_selective_removal() {
    // Two LEFT JOINs: one referenced in WHERE, one not
    let sql = "SELECT u.* FROM users u \
               LEFT JOIN orders o ON u.id = o.user_id \
               LEFT JOIN profiles p ON u.id = p.user_id \
               WHERE o.amount > 100";
    let result = generate_count(sql).unwrap();
    let upper = result.to_uppercase();
    assert!(upper.contains("COUNT(1)"));
    // Orders JOIN should be kept (referenced in WHERE via 'o')
    assert!(upper.contains("ORDERS"));
    // Profiles JOIN should be removed (not referenced in WHERE)
    assert!(
        !upper.contains("PROFILES"),
        "Unreferenced LEFT JOIN to profiles should be removed, got: {}",
        result
    );
}

// ============================================================
// 分页集成测试
// ============================================================

#[test]
fn test_pagination_large_page_number() {
    let result = generate_pagination("SELECT * FROM users", 1000, 50).unwrap();
    let upper = result.to_uppercase();
    assert!(upper.contains("LIMIT 50"));
    assert!(upper.contains("OFFSET 49950")); // (1000-1)*50 = 49950
}

#[test]
fn test_pagination_with_where_and_order() {
    let sql = "SELECT * FROM products WHERE category = 'electronics' ORDER BY price ASC";
    let result = generate_pagination(sql, 3, 20).unwrap();
    let upper = result.to_uppercase();
    assert!(upper.contains("CATEGORY"));
    assert!(upper.contains("ORDER BY"));
    assert!(upper.contains("LIMIT 20"));
    assert!(upper.contains("OFFSET 40"));
}

#[test]
fn test_pagination_preserves_where_clause() {
    let sql = "SELECT * FROM users WHERE status = 'active'";
    let result = generate_pagination(sql, 1, 25).unwrap();
    let upper = result.to_uppercase();
    assert!(upper.contains("WHERE"));
    assert!(upper.contains("ACTIVE"));
    assert!(upper.contains("LIMIT 25"));
}

// ============================================================
// ES DSL 集成测试 - Complex scenarios
// ============================================================

fn parse_es(sql: &str) -> JsonValue {
    let result = to_es_dsl(sql, "{}").unwrap();
    serde_json::from_str(&result).unwrap()
}

#[test]
fn test_es_dsl_complex_boolean_query() {
    let dsl = parse_es("SELECT * FROM users WHERE (age > 18 AND status = 'active') OR level = 'vip'");
    // The outer OR wraps the AND clause and the level term
    let query = &dsl["query"];
    assert!(query["bool"]["should"].is_array());
    let should = query["bool"]["should"].as_array().unwrap();
    assert_eq!(should.len(), 2);
    // First element should be a bool.must
    assert!(should[0]["bool"]["must"].is_array());
    // Second element should be a term for level
    assert_eq!(should[1], json!({ "term": { "level": "vip" } }));
}

#[test]
fn test_es_dsl_nested_and_or() {
    let dsl = parse_es(
        "SELECT * FROM users WHERE age > 18 AND (status = 'active' OR status = 'pending')",
    );
    let query = &dsl["query"];
    // Should be bool.must with range + bool.should
    let must = query["bool"]["must"].as_array().unwrap();
    assert_eq!(must.len(), 2);
    assert_eq!(must[0], json!({ "range": { "age": { "gt": 18 } } }));
    assert!(must[1]["bool"]["should"].is_array());
}

#[test]
fn test_es_dsl_multiple_group_by_fields() {
    let dsl = parse_es(
        "SELECT department, status, COUNT(*) FROM employees GROUP BY department, status",
    );
    let aggs = &dsl["aggs"];
    // Should have nested terms: agg_department -> agg_status
    assert!(aggs["agg_department"]["terms"]["field"] == json!("department"));
    let inner = &aggs["agg_department"]["aggs"];
    assert!(inner["agg_status"]["terms"]["field"] == json!("status"));
}

#[test]
fn test_es_dsl_avg_aggregation() {
    let dsl = parse_es("SELECT department, AVG(salary) FROM employees GROUP BY department");
    let aggs = &dsl["aggs"];
    assert_eq!(aggs["agg_department"]["terms"]["field"], json!("department"));
    let inner_aggs = &aggs["agg_department"]["aggs"];
    assert_eq!(
        inner_aggs["avg_salary"]["avg"]["field"],
        json!("salary")
    );
}

#[test]
fn test_es_dsl_max_min_aggregation() {
    let dsl = parse_es("SELECT MAX(price), MIN(price) FROM products");
    let aggs = &dsl["aggs"];
    assert_eq!(aggs["max_price"]["max"]["field"], json!("price"));
    assert_eq!(aggs["min_price"]["min"]["field"], json!("price"));
}

#[test]
fn test_es_dsl_like_with_underscore() {
    // SQL _ should map to ES ?
    let dsl = parse_es("SELECT * FROM users WHERE code LIKE 'A_B%'");
    let expected = json!({ "wildcard": { "code": { "value": "A?B*" } } });
    assert_eq!(dsl["query"], expected);
}

#[test]
fn test_es_dsl_between_with_strings() {
    let dsl = parse_es("SELECT * FROM events WHERE date BETWEEN '2024-01-01' AND '2024-12-31'");
    let expected = json!({
        "range": { "date": { "gte": "2024-01-01", "lte": "2024-12-31" } }
    });
    assert_eq!(dsl["query"], expected);
}

#[test]
fn test_es_dsl_no_where_no_query_field() {
    let dsl = parse_es("SELECT * FROM users LIMIT 10");
    // Without WHERE, there should be no "query" field (or it's null)
    assert!(
        dsl.get("query").is_none() || dsl["query"].is_null(),
        "No WHERE means no query field, got: {:?}",
        dsl
    );
    assert_eq!(dsl["size"], json!(10));
}

#[test]
fn test_es_dsl_select_specific_fields_source() {
    let dsl = parse_es("SELECT name, age, email FROM users WHERE status = 'active'");
    assert_eq!(dsl["_source"], json!(["name", "age", "email"]));
    assert_eq!(dsl["query"], json!({ "term": { "status": "active" } }));
}

// ============================================================
// End-to-end workflow tests
// ============================================================

#[test]
fn test_workflow_count_then_paginate() {
    let base_sql = "SELECT * FROM products WHERE price > 10 ORDER BY name";

    // Step 1: Generate count query
    let count_sql = generate_count(base_sql).unwrap();
    let count_upper = count_sql.to_uppercase();
    assert!(count_upper.contains("COUNT(1)"));
    assert!(!count_upper.contains("ORDER BY"));

    // Step 2: Generate paginated query
    let page_sql = generate_pagination(base_sql, 2, 20).unwrap();
    let page_upper = page_sql.to_uppercase();
    assert!(page_upper.contains("ORDER BY"));
    assert!(page_upper.contains("LIMIT 20"));
    assert!(page_upper.contains("OFFSET 20"));
}

#[test]
fn test_workflow_es_dsl_full_query() {
    let sql = "SELECT name, age FROM users \
               WHERE status = 'active' AND age >= 18 \
               ORDER BY age DESC \
               LIMIT 20 OFFSET 40";
    let dsl = parse_es(sql);

    // Check query
    let query = &dsl["query"];
    assert!(query["bool"]["must"].is_array());

    // Check sort
    assert_eq!(dsl["sort"], json!([{ "age": { "order": "desc" } }]));

    // Check pagination
    assert_eq!(dsl["size"], json!(20));
    assert_eq!(dsl["from"], json!(40));

    // Check _source
    assert_eq!(dsl["_source"], json!(["name", "age"]));
}
