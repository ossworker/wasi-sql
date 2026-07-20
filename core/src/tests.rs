use crate::count::generate_count;
use crate::count::generate_count_cached;
use crate::count::generate_count_with_pk;
use crate::es_dsl::to_es_dsl;
use crate::es_dsl::to_es_dsl_cached;
use crate::pagination::generate_pagination;
use crate::pagination::generate_pagination_cached;
use crate::pagination::{generate_pagination_with_sort, generate_pagination_sorted, SortField, SortMergeStrategy, SortOrder};
use crate::pagination::{generate_page, parse_sort_fields};
use crate::cache::sql_structure_hash;
use serde_json::{json, Value as JsonValue};

// ============================================================
// COUNT 生成器测试
// ============================================================

mod count_tests {
    use super::*;

    #[test]
    fn test_basic_select_star_to_count() {
        let result = generate_count("SELECT * FROM users").unwrap();
        // sqlparser outputs uppercase keywords
        assert!(
            result.to_uppercase().contains("COUNT(1)"),
            "Expected COUNT(1), got: {}",
            result
        );
        assert!(
            result.to_uppercase().contains("FROM"),
            "Expected FROM clause, got: {}",
            result
        );
        assert!(
            result.to_uppercase().contains("USERS"),
            "Expected table 'users', got: {}",
            result
        );
    }

    #[test]
    fn test_select_columns_to_count() {
        let result = generate_count("SELECT id, name FROM users").unwrap();
        assert!(
            result.to_uppercase().contains("COUNT(1)"),
            "Expected COUNT(1), got: {}",
            result
        );
        // Should not contain the original columns
        assert!(
            !result.to_uppercase().contains("ID,") && !result.to_uppercase().contains(", NAME"),
            "Should not contain original columns, got: {}",
            result
        );
    }

    #[test]
    fn test_count_with_where_clause() {
        let result = generate_count("SELECT * FROM users WHERE age > 18").unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
        assert!(upper.contains("WHERE"), "Expected WHERE clause, got: {}", result);
        assert!(upper.contains("AGE"), "Expected 'age' in WHERE, got: {}", result);
        assert!(upper.contains("18"), "Expected '18' in WHERE, got: {}", result);
    }

    #[test]
    fn test_count_removes_order_by() {
        let result = generate_count("SELECT * FROM users ORDER BY id").unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
        assert!(
            !upper.contains("ORDER BY"),
            "ORDER BY should be removed, got: {}",
            result
        );
    }

    #[test]
    fn test_count_removes_limit_offset() {
        let result = generate_count("SELECT * FROM users LIMIT 10 OFFSET 20").unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
        assert!(!upper.contains("LIMIT"), "LIMIT should be removed, got: {}", result);
        assert!(
            !upper.contains("OFFSET"),
            "OFFSET should be removed, got: {}",
            result
        );
    }

    #[test]
    fn test_count_removes_unnecessary_left_join() {
        // WHERE only references the main table 'u' (users), so LEFT JOIN can be removed
        let sql = "SELECT u.* FROM users u LEFT JOIN orders o ON u.id = o.user_id WHERE u.age > 18";
        let result = generate_count(sql).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
        assert!(
            !upper.contains("LEFT JOIN") && !upper.contains("LEFT OUTER JOIN"),
            "LEFT JOIN should be removed (WHERE only refs main table), got: {}",
            result
        );
    }

    #[test]
    fn test_count_preserves_left_join_when_referenced() {
        // WHERE references the joined table 'o' (orders), so LEFT JOIN must be kept
        let sql = "SELECT u.* FROM users u LEFT JOIN orders o ON u.id = o.user_id WHERE o.amount > 100";
        let result = generate_count(sql).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
        assert!(
            upper.contains("JOIN"),
            "LEFT JOIN should be preserved (WHERE refs joined table), got: {}",
            result
        );
    }

    #[test]
    fn test_count_preserves_inner_join() {
        let sql = "SELECT * FROM users u INNER JOIN orders o ON u.id = o.user_id";
        let result = generate_count(sql).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
        assert!(
            upper.contains("JOIN"),
            "INNER JOIN should be preserved, got: {}",
            result
        );
    }

    #[test]
    fn test_count_error_non_select() {
        let result = generate_count("INSERT INTO users (name) VALUES ('test')");
        assert!(result.is_err(), "Non-SELECT should return error");
    }

    #[test]
    fn test_count_error_empty_sql() {
        let result = generate_count("");
        assert!(result.is_err(), "Empty SQL should return error");
    }

    // --- LEFT JOIN 移除精确判断测试 ---

    #[test]
    fn test_count_left_join_with_where_filter_on_b() {
        // WHERE 引用了 B 表字段 → 保留 LEFT JOIN
        let sql = "SELECT u.name, o.total FROM users u LEFT JOIN orders o ON u.id = o.user_id WHERE u.age > 18 AND o.status = 'paid'";
        let result = generate_count_with_pk(sql, None).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LEFT JOIN"), "LEFT JOIN should be preserved when WHERE refs B table, got: {}", result);
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }

    #[test]
    fn test_count_left_join_no_filter_on_b() {
        // WHERE 只引用 A 表 → 移除 LEFT JOIN
        let sql = "SELECT u.name, o.total FROM users u LEFT JOIN orders o ON u.id = o.user_id WHERE u.age > 18";
        let result = generate_count_with_pk(sql, None).unwrap();
        let upper = result.to_uppercase();
        assert!(!upper.contains("LEFT JOIN"), "LEFT JOIN should be removed when no B table filter, got: {}", result);
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }

    #[test]
    fn test_count_left_join_on_has_extra_filter() {
        // ON 有额外过滤 → 保留 LEFT JOIN
        let sql = "SELECT u.name FROM users u LEFT JOIN orders o ON u.id = o.user_id AND o.type = 'vip'";
        let result = generate_count_with_pk(sql, None).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LEFT JOIN"), "LEFT JOIN should be preserved when ON has extra filter, got: {}", result);
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }

    #[test]
    fn test_count_left_join_on_pure_join_condition() {
        // ON 只有纯 join 条件（两表字段等值比较）→ 可以移除
        let sql = "SELECT u.name FROM users u LEFT JOIN orders o ON u.id = o.user_id";
        let result = generate_count_with_pk(sql, None).unwrap();
        let upper = result.to_uppercase();
        assert!(!upper.contains("LEFT JOIN"), "LEFT JOIN should be removed with pure join condition, got: {}", result);
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }

    #[test]
    fn test_count_multiple_left_joins_partial_removal() {
        // 多个 LEFT JOIN，部分可移除
        // o 表在 WHERE 中被引用(o.amount) → 不能移除 orders 的 LEFT JOIN
        // p 表在 WHERE 中未被引用, ON 条件引用了 o 表 → 可以移除 products 的 LEFT JOIN
        let sql = "SELECT u.*, o.total, p.name FROM users u LEFT JOIN orders o ON u.id = o.user_id LEFT JOIN products p ON o.product_id = p.id WHERE u.age > 18 AND o.amount > 100";
        let result = generate_count_with_pk(sql, None).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
        // orders 不能移除（WHERE 引用了 o.amount）
        assert!(upper.contains("ORDERS"), "orders should be preserved (WHERE refs o.amount), got: {}", result);
        // products 可以移除（WHERE/ON 都没有对 p 表的额外过滤）
        assert!(!upper.contains("PRODUCTS"), "products should be removed, got: {}", result);
    }

    #[test]
    fn test_count_left_join_on_filter_with_literal_number() {
        // ON 有数字字面值过滤 → 保留 LEFT JOIN
        let sql = "SELECT u.name FROM users u LEFT JOIN orders o ON u.id = o.user_id AND o.status = 1";
        let result = generate_count_with_pk(sql, None).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LEFT JOIN"), "LEFT JOIN should be preserved with ON numeric filter, got: {}", result);
    }

    #[test]
    fn test_count_left_join_no_where_pure_join() {
        // 无 WHERE、ON 是纯 join 条件 → 可以移除
        let sql = "SELECT u.name, o.total FROM users u LEFT JOIN orders o ON u.id = o.user_id";
        let result = generate_count_with_pk(sql, None).unwrap();
        let upper = result.to_uppercase();
        assert!(!upper.contains("LEFT JOIN"), "LEFT JOIN should be removed (no WHERE, pure ON), got: {}", result);
    }
}

// ============================================================
// 分页生成器测试
// ============================================================

mod pagination_tests {
    use super::*;

    #[test]
    fn test_basic_pagination_page1() {
        let result = generate_pagination("SELECT * FROM users", 1, 10).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
        // Page 1 should have no OFFSET (or OFFSET 0)
        assert!(
            !upper.contains("OFFSET") || upper.contains("OFFSET 0"),
            "Page 1 should have no OFFSET, got: {}",
            result
        );
    }

    #[test]
    fn test_basic_pagination_page2() {
        let result = generate_pagination("SELECT * FROM users", 2, 10).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
        assert!(
            upper.contains("OFFSET 10"),
            "Expected OFFSET 10, got: {}",
            result
        );
    }

    #[test]
    fn test_basic_pagination_page3_size20() {
        let result = generate_pagination("SELECT * FROM users", 3, 20).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LIMIT 20"), "Expected LIMIT 20, got: {}", result);
        assert!(
            upper.contains("OFFSET 40"),
            "Expected OFFSET 40, got: {}",
            result
        );
    }

    #[test]
    fn test_pagination_preserves_order_by() {
        let result =
            generate_pagination("SELECT * FROM users ORDER BY created_at DESC", 2, 10).unwrap();
        let upper = result.to_uppercase();
        assert!(
            upper.contains("ORDER BY"),
            "ORDER BY should be preserved, got: {}",
            result
        );
        assert!(
            upper.contains("CREATED_AT"),
            "ORDER BY field should be preserved, got: {}",
            result
        );
    }

    #[test]
    fn test_pagination_overrides_existing_limit() {
        let result = generate_pagination("SELECT * FROM users LIMIT 5", 2, 10).unwrap();
        let upper = result.to_uppercase();
        assert!(
            upper.contains("LIMIT 10"),
            "Should override with new LIMIT 10, got: {}",
            result
        );
        assert!(
            upper.contains("OFFSET 10"),
            "Expected OFFSET 10, got: {}",
            result
        );
    }

    #[test]
    fn test_pagination_error_page_zero() {
        let result = generate_pagination("SELECT * FROM users", 0, 10);
        assert!(result.is_err(), "page=0 should return error");
    }

    #[test]
    fn test_pagination_error_page_size_zero() {
        let result = generate_pagination("SELECT * FROM users", 1, 0);
        assert!(result.is_err(), "page_size=0 should return error");
    }

    #[test]
    fn test_pagination_error_non_select() {
        let result = generate_pagination("DELETE FROM users WHERE id = 1", 1, 10);
        assert!(result.is_err(), "Non-SELECT should return error");
    }
}

// ============================================================
// ES DSL 生成器测试
// ============================================================

mod es_dsl_tests {
    use super::*;

    /// Helper: parse ES DSL result into JSON Value
    fn parse_es_dsl(sql: &str) -> JsonValue {
        let result = to_es_dsl(sql, "{}").unwrap();
        serde_json::from_str(&result).unwrap()
    }

    // --- WHERE 转换测试 ---

    #[test]
    fn test_where_eq_number() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE age = 30");
        let expected = json!({ "term": { "age": 30 } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_gt_number() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE age > 18");
        let expected = json!({ "range": { "age": { "gt": 18 } } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_eq_string() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE name = 'test'");
        let expected = json!({ "term": { "name": "test" } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_gte() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE age >= 21");
        let expected = json!({ "range": { "age": { "gte": 21 } } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_lt() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE price < 100");
        let expected = json!({ "range": { "price": { "lt": 100 } } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_lte() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE score <= 50");
        let expected = json!({ "range": { "score": { "lte": 50 } } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_not_eq() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE status != 'deleted'");
        let expected = json!({ "bool": { "must_not": [{ "term": { "status": "deleted" } }] } });
        assert_eq!(dsl["query"], expected);
    }

    // --- 复合条件测试 ---

    #[test]
    fn test_where_and() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE age > 18 AND status = 'active'");
        let expected = json!({
            "bool": {
                "must": [
                    { "range": { "age": { "gt": 18 } } },
                    { "term": { "status": "active" } }
                ]
            }
        });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_or() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE age > 18 OR status = 'vip'");
        let expected = json!({
            "bool": {
                "should": [
                    { "range": { "age": { "gt": 18 } } },
                    { "term": { "status": "vip" } }
                ]
            }
        });
        assert_eq!(dsl["query"], expected);
    }

    // --- IN 列表测试 ---

    #[test]
    fn test_where_in_list() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE id IN (1, 2, 3)");
        let expected = json!({ "terms": { "id": [1, 2, 3] } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_not_in_list() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE id NOT IN (1, 2, 3)");
        let expected = json!({ "bool": { "must_not": [{ "terms": { "id": [1, 2, 3] } }] } });
        assert_eq!(dsl["query"], expected);
    }

    // --- LIKE 模式测试 ---

    #[test]
    fn test_where_like_contains() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE name LIKE '%test%'");
        let expected = json!({ "wildcard": { "name": { "value": "*test*" } } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_like_prefix() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE name LIKE 'test%'");
        let expected = json!({ "wildcard": { "name": { "value": "test*" } } });
        assert_eq!(dsl["query"], expected);
    }

    // --- IS NULL / IS NOT NULL ---

    #[test]
    fn test_where_is_null() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE email IS NULL");
        let expected = json!({ "bool": { "must_not": [{ "exists": { "field": "email" } }] } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_where_is_not_null() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE email IS NOT NULL");
        let expected = json!({ "exists": { "field": "email" } });
        assert_eq!(dsl["query"], expected);
    }

    // --- BETWEEN ---

    #[test]
    fn test_where_between() {
        let dsl = parse_es_dsl("SELECT * FROM users WHERE age BETWEEN 18 AND 30");
        let expected = json!({ "range": { "age": { "gte": 18, "lte": 30 } } });
        assert_eq!(dsl["query"], expected);
    }

    // --- 分页测试 ---

    #[test]
    fn test_es_dsl_limit_offset() {
        let dsl = parse_es_dsl("SELECT * FROM users LIMIT 10 OFFSET 20");
        assert_eq!(dsl["from"], json!(20));
        assert_eq!(dsl["size"], json!(10));
    }

    #[test]
    fn test_es_dsl_limit_only() {
        let dsl = parse_es_dsl("SELECT * FROM users LIMIT 5");
        assert_eq!(dsl["size"], json!(5));
        assert!(dsl.get("from").is_none() || dsl["from"].is_null());
    }

    // --- 排序测试 ---

    #[test]
    fn test_es_dsl_order_by_desc() {
        let dsl = parse_es_dsl("SELECT * FROM users ORDER BY age DESC");
        let expected_sort = json!([{ "age": { "order": "desc" } }]);
        assert_eq!(dsl["sort"], expected_sort);
    }

    #[test]
    fn test_es_dsl_order_by_asc() {
        let dsl = parse_es_dsl("SELECT * FROM users ORDER BY name ASC");
        let expected_sort = json!([{ "name": { "order": "asc" } }]);
        assert_eq!(dsl["sort"], expected_sort);
    }

    #[test]
    fn test_es_dsl_order_by_multiple() {
        let dsl = parse_es_dsl("SELECT * FROM users ORDER BY age DESC, name ASC");
        let expected_sort = json!([
            { "age": { "order": "desc" } },
            { "name": { "order": "asc" } }
        ]);
        assert_eq!(dsl["sort"], expected_sort);
    }

    // --- GROUP BY + 聚合测试 ---

    #[test]
    fn test_es_dsl_group_by_with_count() {
        let dsl = parse_es_dsl("SELECT status, COUNT(*) FROM users GROUP BY status");
        // Should produce a terms aggregation for status
        let aggs = &dsl["aggs"];
        assert!(aggs.is_object(), "Expected aggs object, got: {:?}", aggs);
        // The agg should be named "agg_status" and contain a "terms" field
        assert!(
            aggs["agg_status"].is_object(),
            "Expected agg_status, got: {:?}",
            aggs
        );
        assert_eq!(aggs["agg_status"]["terms"]["field"], json!("status"));
    }

    #[test]
    fn test_es_dsl_group_by_with_sum() {
        let dsl = parse_es_dsl("SELECT status, SUM(amount) FROM users GROUP BY status");
        let aggs = &dsl["aggs"];
        assert!(aggs["agg_status"].is_object());
        assert_eq!(aggs["agg_status"]["terms"]["field"], json!("status"));
        // Should have inner aggs for sum
        let inner_aggs = &aggs["agg_status"]["aggs"];
        assert!(
            inner_aggs["sum_amount"].is_object(),
            "Expected sum_amount agg, got: {:?}",
            inner_aggs
        );
        assert_eq!(inner_aggs["sum_amount"]["sum"]["field"], json!("amount"));
    }

    // --- _source 字段测试 ---

    #[test]
    fn test_es_dsl_source_fields() {
        let dsl = parse_es_dsl("SELECT id, name, email FROM users");
        let source = &dsl["_source"];
        let expected = json!(["id", "name", "email"]);
        assert_eq!(source, &expected);
    }

    #[test]
    fn test_es_dsl_select_star_no_source() {
        let dsl = parse_es_dsl("SELECT * FROM users");
        // SELECT * means no _source restriction
        assert!(
            dsl.get("_source").is_none() || dsl["_source"].is_null(),
            "SELECT * should not include _source, got: {:?}",
            dsl
        );
    }

    // --- 错误处理测试 ---

    #[test]
    fn test_es_dsl_error_non_select() {
        let result = to_es_dsl("UPDATE users SET name = 'test'", "{}");
        assert!(result.is_err(), "Non-SELECT should return error");
    }

    #[test]
    fn test_es_dsl_error_invalid_sql() {
        let result = to_es_dsl("NOT A VALID SQL", "{}");
        assert!(result.is_err(), "Invalid SQL should return error");
    }

    // --- 综合测试 ---

    #[test]
    fn test_es_dsl_combined_where_sort_limit() {
        let dsl = parse_es_dsl(
            "SELECT * FROM users WHERE status = 'active' ORDER BY created_at DESC LIMIT 10 OFFSET 0",
        );
        assert_eq!(dsl["query"], json!({ "term": { "status": "active" } }));
        assert_eq!(dsl["sort"], json!([{ "created_at": { "order": "desc" } }]));
        assert_eq!(dsl["size"], json!(10));
        assert_eq!(dsl["from"], json!(0));
    }
}

// ============================================================
// ES DSL 高级特性测试
// ============================================================

mod es_dsl_advanced_tests {
    use super::*;

    /// Helper: parse ES DSL result with config
    fn parse_es_dsl_with_config(sql: &str, config: &str) -> JsonValue {
        let result = to_es_dsl(sql, config).unwrap();
        serde_json::from_str(&result).unwrap()
    }

    // --- Nested Query 测试 ---

    #[test]
    fn test_nested_query_auto_detect() {
        let config = r#"{"nested_paths": ["comments"]}"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT * FROM posts WHERE comments.author = 'John'",
            config,
        );
        let expected = json!({
            "nested": {
                "path": "comments",
                "query": {
                    "term": { "comments.author": "John" }
                }
            }
        });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_nested_query_not_triggered_without_config() {
        // 没有配置 nested_paths 时，不包装
        let dsl: JsonValue = {
            let result = to_es_dsl("SELECT * FROM posts WHERE comments.author = 'John'", "{}").unwrap();
            serde_json::from_str(&result).unwrap()
        };
        let expected = json!({ "term": { "comments.author": "John" } });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_nested_query_with_range() {
        let config = r#"{"nested_paths": ["items"]}"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT * FROM orders WHERE items.price > 100",
            config,
        );
        let expected = json!({
            "nested": {
                "path": "items",
                "query": {
                    "range": { "items.price": { "gt": 100 } }
                }
            }
        });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_nested_query_mixed_fields() {
        let config = r#"{"nested_paths": ["comments"]}"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT * FROM posts WHERE status = 'active' AND comments.author = 'John'",
            config,
        );
        // status 不是 nested，comments.author 是 nested
        let query = &dsl["query"];
        assert!(query["bool"]["must"].is_array());
        let must = &query["bool"]["must"];
        assert_eq!(must[0], json!({ "term": { "status": "active" } }));
        assert_eq!(must[1], json!({
            "nested": {
                "path": "comments",
                "query": { "term": { "comments.author": "John" } }
            }
        }));
    }

    // --- Script Score 测试 ---

    #[test]
    fn test_script_score_with_query() {
        let config = r#"{"script_score": "doc['price'].value * doc['discount_rate'].value"}"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT * FROM products WHERE status = 'active'",
            config,
        );
        let expected = json!({
            "function_score": {
                "query": { "term": { "status": "active" } },
                "script_score": {
                    "script": "doc['price'].value * doc['discount_rate'].value"
                }
            }
        });
        assert_eq!(dsl["query"], expected);
    }

    #[test]
    fn test_script_score_without_where() {
        let config = r#"{"script_score": "doc['popularity'].value * 2"}"#;
        let dsl = parse_es_dsl_with_config("SELECT * FROM products", config);
        let expected = json!({
            "function_score": {
                "query": { "match_all": {} },
                "script_score": {
                    "script": "doc['popularity'].value * 2"
                }
            }
        });
        assert_eq!(dsl["query"], expected);
    }

    // --- Geo Distance 测试 ---

    #[test]
    fn test_geo_distance_query() {
        let config = r#"{
            "geo_fields": {
                "location": { "lat": 40.0, "lon": -70.0, "distance": "10km" }
            }
        }"#;
        let dsl = parse_es_dsl_with_config("SELECT * FROM shops", config);
        let query = &dsl["query"];
        assert!(query["bool"]["filter"].is_array());
        let filter = &query["bool"]["filter"][0];
        assert_eq!(filter["geo_distance"]["distance"], json!("10km"));
        assert_eq!(filter["geo_distance"]["location"]["lat"], json!(40.0));
        assert_eq!(filter["geo_distance"]["location"]["lon"], json!(-70.0));
    }

    #[test]
    fn test_geo_distance_with_where() {
        let config = r#"{
            "geo_fields": {
                "location": { "lat": 35.0, "lon": 139.0, "distance": "5km" }
            }
        }"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT * FROM shops WHERE category = 'restaurant'",
            config,
        );
        let query = &dsl["query"];
        // original query is in "must"
        let must = &query["bool"]["must"][0];
        assert_eq!(must, &json!({ "term": { "category": "restaurant" } }));
        // geo filter is in "filter"
        let filter = &query["bool"]["filter"][0];
        assert_eq!(filter["geo_distance"]["distance"], json!("5km"));
    }

    // --- Highlight 测试 ---

    #[test]
    fn test_highlight_basic() {
        let config = r#"{
            "highlight": {
                "fields": ["title", "content"]
            }
        }"#;
        let dsl = parse_es_dsl_with_config("SELECT * FROM articles WHERE title = 'test'", config);
        let highlight = &dsl["highlight"];
        assert!(highlight["fields"]["title"].is_object());
        assert!(highlight["fields"]["content"].is_object());
    }

    #[test]
    fn test_highlight_with_tags() {
        let config = r#"{
            "highlight": {
                "fields": ["title"],
                "pre_tags": ["<em>"],
                "post_tags": ["</em>"]
            }
        }"#;
        let dsl = parse_es_dsl_with_config("SELECT * FROM articles", config);
        let highlight = &dsl["highlight"];
        assert_eq!(highlight["pre_tags"], json!(["<em>"]));
        assert_eq!(highlight["post_tags"], json!(["</em>"]));
        assert!(highlight["fields"]["title"].is_object());
    }

    // --- Date Histogram 测试 ---

    #[test]
    fn test_date_histogram_group_by() {
        let config = r#"{
            "date_histogram_fields": {
                "created_at": "month"
            }
        }"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT created_at, COUNT(*) FROM logs GROUP BY created_at",
            config,
        );
        let aggs = &dsl["aggs"];
        let agg = &aggs["agg_created_at"];
        assert!(agg["date_histogram"].is_object());
        assert_eq!(agg["date_histogram"]["field"], json!("created_at"));
        assert_eq!(agg["date_histogram"]["calendar_interval"], json!("month"));
    }

    #[test]
    fn test_date_histogram_with_metric() {
        let config = r#"{
            "date_histogram_fields": {
                "timestamp": "day"
            }
        }"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT timestamp, AVG(response_time) FROM logs GROUP BY timestamp",
            config,
        );
        let aggs = &dsl["aggs"];
        let agg = &aggs["agg_timestamp"];
        assert_eq!(agg["date_histogram"]["field"], json!("timestamp"));
        assert_eq!(agg["date_histogram"]["calendar_interval"], json!("day"));
        // inner metric agg
        let inner = &agg["aggs"]["avg_response_time"];
        assert_eq!(inner["avg"]["field"], json!("response_time"));
    }

    // --- Cardinality (COUNT DISTINCT) 测试 ---

    #[test]
    fn test_count_distinct_to_cardinality() {
        let dsl: JsonValue = {
            let result = to_es_dsl("SELECT COUNT(DISTINCT user_id) FROM logs", "{}").unwrap();
            serde_json::from_str(&result).unwrap()
        };
        let aggs = &dsl["aggs"];
        assert!(
            aggs["cardinality_user_id"].is_object(),
            "Expected cardinality_user_id, got: {:?}",
            aggs
        );
        assert_eq!(aggs["cardinality_user_id"]["cardinality"]["field"], json!("user_id"));
    }

    #[test]
    fn test_count_distinct_with_group_by() {
        let dsl: JsonValue = {
            let result = to_es_dsl(
                "SELECT status, COUNT(DISTINCT user_id) FROM logs GROUP BY status",
                "{}",
            ).unwrap();
            serde_json::from_str(&result).unwrap()
        };
        let aggs = &dsl["aggs"];
        let status_agg = &aggs["agg_status"];
        assert_eq!(status_agg["terms"]["field"], json!("status"));
        let inner = &status_agg["aggs"]["cardinality_user_id"];
        assert_eq!(inner["cardinality"]["field"], json!("user_id"));
    }

    // --- Percentiles 测试 ---

    #[test]
    fn test_percentiles_aggregation() {
        let dsl: JsonValue = {
            let result = to_es_dsl("SELECT PERCENTILES(response_time) FROM logs", "{}").unwrap();
            serde_json::from_str(&result).unwrap()
        };
        let aggs = &dsl["aggs"];
        assert!(
            aggs["percentiles_response_time"].is_object(),
            "Expected percentiles_response_time, got: {:?}",
            aggs
        );
        assert_eq!(
            aggs["percentiles_response_time"]["percentiles"]["field"],
            json!("response_time")
        );
    }

    // --- 综合高级配置测试 ---

    #[test]
    fn test_combined_advanced_config() {
        let config = r#"{
            "nested_paths": ["comments"],
            "highlight": {
                "fields": ["title", "body"],
                "pre_tags": ["<b>"],
                "post_tags": ["</b>"]
            }
        }"#;
        let dsl = parse_es_dsl_with_config(
            "SELECT * FROM posts WHERE comments.author = 'Alice' AND status = 'published'",
            config,
        );
        // nested query
        let query = &dsl["query"]["bool"]["must"];
        assert!(query.is_array());
        // highlight present
        assert!(dsl["highlight"]["fields"]["title"].is_object());
        assert!(dsl["highlight"]["fields"]["body"].is_object());
        assert_eq!(dsl["highlight"]["pre_tags"], json!(["<b>"]));
    }

    #[test]
    fn test_invalid_config_json_error() {
        let result = to_es_dsl("SELECT * FROM users", "not valid json");
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(err_msg.contains("Invalid config JSON"), "Got: {}", err_msg);
    }
}

// ============================================================
// 缓存和快速路径测试
// ============================================================

mod cache_tests {
    use super::*;

    // --- SQL 结构哈希测试 ---

    #[test]
    fn test_same_structure_different_numbers_same_hash() {
        let hash1 = sql_structure_hash("SELECT * FROM users WHERE id = 123");
        let hash2 = sql_structure_hash("SELECT * FROM users WHERE id = 456");
        assert_eq!(hash1, hash2);
    }

    #[test]
    fn test_same_structure_different_strings_same_hash() {
        let hash1 = sql_structure_hash("SELECT * FROM users WHERE name = 'Alice'");
        let hash2 = sql_structure_hash("SELECT * FROM users WHERE name = 'Bob'");
        assert_eq!(hash1, hash2);
    }

    #[test]
    fn test_different_structure_different_hash() {
        let hash1 = sql_structure_hash("SELECT * FROM users WHERE id = 1");
        let hash2 = sql_structure_hash("SELECT * FROM orders WHERE id = 1");
        assert_ne!(hash1, hash2);
    }

    #[test]
    fn test_different_columns_different_hash() {
        let hash1 = sql_structure_hash("SELECT * FROM users WHERE age = 1");
        let hash2 = sql_structure_hash("SELECT * FROM users WHERE name = 'x'");
        assert_ne!(hash1, hash2);
    }

    // --- COUNT 缓存测试 ---

    #[test]
    fn test_count_cached_basic() {
        let result1 = generate_count_cached("SELECT * FROM users WHERE id = 100").unwrap();
        let result2 = generate_count_cached("SELECT * FROM users WHERE id = 200").unwrap();
        // 两个结果应该结构相同（都是 COUNT）
        assert!(result1.to_uppercase().contains("COUNT(1)"));
        assert!(result2.to_uppercase().contains("COUNT(1)"));
    }

    #[test]
    fn test_count_cached_hit() {
        // 第一次调用
        let result1 = generate_count_cached("SELECT id, name FROM products WHERE price > 50").unwrap();
        // 第二次调用（不同参数值，相同结构），应命中缓存
        let result2 = generate_count_cached("SELECT id, name FROM products WHERE price > 99").unwrap();
        // 缓存命中时应返回相同结果
        assert_eq!(result1, result2);
    }

    #[test]
    fn test_count_cached_consistency() {
        // 缓存版本和非缓存版本结果一致
        let sql = "SELECT * FROM users WHERE age > 18 AND status = 'active'";
        let cached = generate_count_cached(sql).unwrap();
        let direct = generate_count(sql).unwrap();
        assert_eq!(cached.to_uppercase(), direct.to_uppercase());
    }

    // --- 分页缓存测试 ---

    #[test]
    fn test_pagination_cached_basic() {
        let result = generate_pagination_cached("SELECT * FROM users WHERE id > 5", 2, 10).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LIMIT 10"));
        assert!(upper.contains("OFFSET 10"));
    }

    #[test]
    fn test_pagination_cached_different_pages() {
        let r1 = generate_pagination_cached("SELECT * FROM items WHERE category = 'A'", 1, 20).unwrap();
        let r2 = generate_pagination_cached("SELECT * FROM items WHERE category = 'B'", 3, 20).unwrap();
        // page 1 无 OFFSET
        assert!(!r1.to_uppercase().contains("OFFSET"));
        // page 3 有 OFFSET 40
        assert!(r2.to_uppercase().contains("OFFSET 40"));
    }

    // --- ES DSL 缓存测试 ---

    #[test]
    fn test_es_dsl_cached_basic() {
        let result = to_es_dsl_cached("SELECT * FROM users WHERE age > 18", "{}").unwrap();
        let json: JsonValue = serde_json::from_str(&result).unwrap();
        assert_eq!(json["query"], json!({"range": {"age": {"gt": 18}}}));
    }

    #[test]
    fn test_es_dsl_cached_hit() {
        let r1 = to_es_dsl_cached("SELECT * FROM logs WHERE level = 'error'", "{}").unwrap();
        let r2 = to_es_dsl_cached("SELECT * FROM logs WHERE level = 'warn'", "{}").unwrap();
        // 相同结构应该命中缓存，返回相同结果
        assert_eq!(r1, r2);
    }

    // --- 快速路径正确性测试 ---

    #[test]
    fn test_fast_path_count_simple() {
        // 简单 SQL 走快速路径
        let fast = generate_count("SELECT * FROM users WHERE id > 10").unwrap();
        assert!(fast.to_uppercase().contains("COUNT(1)"));
        assert!(fast.to_uppercase().contains("FROM USERS"));
        assert!(fast.to_uppercase().contains("WHERE"));
    }

    #[test]
    fn test_fast_path_count_with_order_by() {
        let result = generate_count("SELECT * FROM users WHERE age > 18 ORDER BY id DESC").unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"));
        assert!(!upper.contains("ORDER BY"));
    }

    #[test]
    fn test_fast_path_count_with_limit() {
        let result = generate_count("SELECT * FROM users WHERE age > 18 LIMIT 100").unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"));
        assert!(!upper.contains("LIMIT"));
    }

    #[test]
    fn test_fast_path_count_with_order_and_limit() {
        let result = generate_count("SELECT * FROM users WHERE age > 18 ORDER BY id LIMIT 50").unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(1)"));
        assert!(!upper.contains("ORDER BY"));
        assert!(!upper.contains("LIMIT"));
    }

    #[test]
    fn test_fast_path_falls_back_for_join() {
        // JOIN SQL 不走快速路径，走标准路径
        let sql = "SELECT u.* FROM users u LEFT JOIN orders o ON u.id = o.user_id WHERE o.amount > 100";
        let result = generate_count(sql).unwrap();
        assert!(result.to_uppercase().contains("COUNT(1)"));
    }

    #[test]
    fn test_fast_path_pagination_simple() {
        let result = generate_pagination("SELECT * FROM users WHERE age > 18", 2, 10).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LIMIT 10"));
        assert!(upper.contains("OFFSET 10"));
        assert!(upper.contains("WHERE AGE > 18"));
    }

    #[test]
    fn test_fast_path_pagination_removes_existing_limit() {
        let result = generate_pagination("SELECT * FROM users LIMIT 5", 2, 10).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LIMIT 10"));
        assert!(upper.contains("OFFSET 10"));
        // 不应包含旧的 LIMIT 5
        assert!(!upper.contains("LIMIT 5"));
    }

    #[test]
    fn test_fast_path_pagination_preserves_order_by() {
        let result = generate_pagination("SELECT * FROM users ORDER BY created_at DESC", 3, 20).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("ORDER BY CREATED_AT DESC"));
        assert!(upper.contains("LIMIT 20"));
        assert!(upper.contains("OFFSET 40"));
    }
}

// ============================================================
// 带排序的分页生成器测试
// ============================================================

mod pagination_with_sort_tests {
    use super::*;

    #[test]
    fn test_pagination_with_sort_replace() {
        let fields = vec![SortField::desc("created_at"), SortField::asc("id")];
        let result = generate_pagination_sorted(
            "SELECT * FROM users WHERE age > 18",
            1, 10, &fields
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("ORDER BY"), "Expected ORDER BY, got: {}", result);
        assert!(upper.contains("CREATED_AT DESC"), "Expected created_at DESC, got: {}", result);
        assert!(upper.contains("id ASC") || upper.contains("ID ASC"), "Expected id ASC, got: {}", result);
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
        // Page 1 should not have OFFSET
        assert!(!upper.contains("OFFSET"), "Page 1 should have no OFFSET, got: {}", result);
    }

    #[test]
    fn test_pagination_with_sort_append() {
        let fields = vec![SortField::desc("id")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users ORDER BY name ASC",
            1, 10, &fields, SortMergeStrategy::Append
        ).unwrap();
        let upper = result.to_uppercase();
        // 应保留原来的 name ASC，后面追加 id DESC
        assert!(upper.contains("ORDER BY"), "Expected ORDER BY, got: {}", result);
        assert!(upper.contains("NAME ASC"), "Expected name ASC preserved, got: {}", result);
        assert!(upper.contains("id DESC") || upper.contains("ID DESC"), "Expected id DESC appended, got: {}", result);
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
    }

    #[test]
    fn test_pagination_with_sort_prepend() {
        let fields = vec![SortField::desc("id")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users ORDER BY name ASC",
            1, 10, &fields, SortMergeStrategy::Prepend
        ).unwrap();
        let upper = result.to_uppercase();
        // id DESC 应在 name ASC 之前
        assert!(upper.contains("ORDER BY"), "Expected ORDER BY, got: {}", result);
        let id_pos = upper.find("ID DESC").expect("Expected id DESC in result");
        let name_pos = upper.find("NAME ASC").expect("Expected name ASC in result");
        assert!(id_pos < name_pos, "id DESC should come before name ASC, got: {}", result);
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
    }

    #[test]
    fn test_pagination_with_sort_replace_existing() {
        let fields = vec![SortField::desc("updated_at")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users ORDER BY name ASC",
            2, 20, &fields, SortMergeStrategy::Replace
        ).unwrap();
        let upper = result.to_uppercase();
        // 替换策略：不应包含 name ASC
        assert!(!upper.contains("NAME"), "Replace strategy should remove original ORDER BY, got: {}", result);
        assert!(upper.contains("UPDATED_AT DESC"), "Expected updated_at DESC, got: {}", result);
        assert!(upper.contains("LIMIT 20"), "Expected LIMIT 20, got: {}", result);
        assert!(upper.contains("OFFSET 20"), "Expected OFFSET 20, got: {}", result);
    }

    #[test]
    fn test_pagination_with_sort_no_existing_order_by() {
        let fields = vec![SortField::asc("name"), SortField::desc("created_at")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users WHERE active = 1",
            3, 15, &fields, SortMergeStrategy::Append
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("ORDER BY"), "Expected ORDER BY added, got: {}", result);
        assert!(upper.contains("NAME ASC"), "Expected name ASC, got: {}", result);
        assert!(upper.contains("CREATED_AT DESC"), "Expected created_at DESC, got: {}", result);
        assert!(upper.contains("LIMIT 15"), "Expected LIMIT 15, got: {}", result);
        assert!(upper.contains("OFFSET 30"), "Expected OFFSET 30, got: {}", result);
    }

    #[test]
    fn test_pagination_with_sort_empty_fields_fallback() {
        // 空排序字段应等同于普通 generate_pagination
        let fields: Vec<SortField> = vec![];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users",
            2, 10, &fields, SortMergeStrategy::Replace
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
        assert!(upper.contains("OFFSET 10"), "Expected OFFSET 10, got: {}", result);
    }

    #[test]
    fn test_pagination_with_sort_invalid_field_name() {
        // SQL 注入防护: 字段名不应含有特殊字符
        let fields = vec![SortField::asc("name; DROP TABLE users")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users",
            1, 10, &fields, SortMergeStrategy::Replace
        );
        assert!(result.is_err(), "Invalid field name should return error");
    }

    #[test]
    fn test_pagination_with_sort_invalid_field_quote() {
        let fields = vec![SortField::desc("name'")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users",
            1, 10, &fields, SortMergeStrategy::Replace
        );
        assert!(result.is_err(), "Field name with quote should return error");
    }

    #[test]
    fn test_pagination_with_sort_dotted_field() {
        // 支持 table.column 格式
        let fields = vec![SortField::desc("t.created_at")];
        let result = generate_pagination_sorted(
            "SELECT * FROM users t",
            1, 10, &fields
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("T.CREATED_AT"), "Expected t.created_at, got: {}", result);
        assert!(upper.contains("DESC"), "Expected DESC, got: {}", result);
    }

    #[test]
    fn test_pagination_with_sort_page_zero_error() {
        let fields = vec![SortField::asc("id")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users", 0, 10, &fields, SortMergeStrategy::Replace
        );
        assert!(result.is_err(), "page=0 should return error");
    }

    #[test]
    fn test_pagination_with_sort_page_size_zero_error() {
        let fields = vec![SortField::asc("id")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users", 1, 0, &fields, SortMergeStrategy::Replace
        );
        assert!(result.is_err(), "page_size=0 should return error");
    }

    #[test]
    fn test_pagination_sorted_default_smart_merge() {
        // generate_pagination_sorted 默认使用 SmartMerge 策略
        let fields = vec![SortField::desc("id")];
        let result = generate_pagination_sorted(
            "SELECT * FROM users ORDER BY name ASC",
            1, 10, &fields
        ).unwrap();
        let upper = result.to_uppercase();
        // SmartMerge: id 不在原有字段中 → 追加，name 保留
        assert!(upper.contains("NAME ASC"), "SmartMerge should preserve original name ASC, got: {}", result);
        assert!(upper.contains("ID DESC"), "Expected id DESC appended, got: {}", result);
    }

    // ============================================================
    // SmartMerge 策略测试
    // ============================================================

    #[test]
    fn test_smart_merge_replace_same_field() {
        // 相同字段替换排序方向
        let fields = vec![SortField::asc("age")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users ORDER BY name ASC, age DESC",
            1, 10, &fields, SortMergeStrategy::SmartMerge
        ).unwrap();
        let upper = result.to_uppercase();
        // age 从 DESC 变为 ASC，name 保留
        assert!(upper.contains("NAME ASC"), "name should be preserved, got: {}", result);
        assert!(upper.contains("AGE ASC"), "age should be replaced to ASC, got: {}", result);
        assert!(!upper.contains("AGE DESC"), "age DESC should be gone, got: {}", result);
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
    }

    #[test]
    fn test_smart_merge_append_new_field() {
        // 不同字段追加
        let fields = vec![SortField::desc("created_at")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users ORDER BY name ASC",
            1, 10, &fields, SortMergeStrategy::SmartMerge
        ).unwrap();
        let upper = result.to_uppercase();
        // name 保留，created_at 追加
        assert!(upper.contains("NAME ASC"), "name should be preserved, got: {}", result);
        assert!(upper.contains("CREATED_AT DESC"), "created_at should be appended, got: {}", result);
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
    }

    #[test]
    fn test_smart_merge_mixed() {
        // 混合场景：age 替换 + created_at 追加
        let fields = vec![SortField::asc("age"), SortField::desc("created_at")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users ORDER BY name ASC, age DESC",
            1, 10, &fields, SortMergeStrategy::SmartMerge
        ).unwrap();
        let upper = result.to_uppercase();
        // name 保留, age 替换为 ASC, created_at 追加
        assert!(upper.contains("NAME ASC"), "name should be preserved, got: {}", result);
        assert!(upper.contains("AGE ASC"), "age should be replaced to ASC, got: {}", result);
        assert!(upper.contains("CREATED_AT DESC"), "created_at should be appended, got: {}", result);
        // 顺序验证: name 在 age 前面, created_at 在最后
        let name_pos = upper.find("NAME").unwrap();
        let age_pos = upper.find("AGE").unwrap();
        let created_pos = upper.find("CREATED_AT").unwrap();
        assert!(name_pos < age_pos, "name should come before age");
        assert!(age_pos < created_pos, "age should come before created_at");
    }

    #[test]
    fn test_smart_merge_no_existing_order() {
        // 源 SQL 无 ORDER BY，自定义字段全部新增
        let fields = vec![SortField::desc("id")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users WHERE status = 'active'",
            1, 10, &fields, SortMergeStrategy::SmartMerge
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("ORDER BY"), "Expected ORDER BY added, got: {}", result);
        assert!(upper.contains("ID DESC"), "Expected id DESC, got: {}", result);
        assert!(upper.contains("LIMIT 10"), "Expected LIMIT 10, got: {}", result);
    }

    #[test]
    fn test_smart_merge_all_same_fields() {
        // 全部相同字段，全部替换
        let fields = vec![SortField::desc("id")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users ORDER BY id ASC",
            1, 10, &fields, SortMergeStrategy::SmartMerge
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("ID DESC"), "id should be replaced to DESC, got: {}", result);
        assert!(!upper.contains("ID ASC"), "id ASC should be gone, got: {}", result);
    }

    #[test]
    fn test_smart_merge_with_table_prefix() {
        // 字段名比较忽略表前缀: u.name 和 name 应视为相同
        let fields = vec![SortField::desc("name")];
        let result = generate_pagination_with_sort(
            "SELECT * FROM users u ORDER BY u.name ASC",
            1, 10, &fields, SortMergeStrategy::SmartMerge
        ).unwrap();
        let upper = result.to_uppercase();
        // u.name 应被替换为 name DESC
        assert!(upper.contains("DESC"), "name should be replaced to DESC, got: {}", result);
        assert!(!upper.contains("ASC"), "ASC should be gone, got: {}", result);
    }
}

// ============================================================
// COUNT 自定义主键测试
// ============================================================

mod count_with_pk_tests {
    use super::*;

    #[test]
    fn test_count_with_pk() {
        let result = generate_count_with_pk("SELECT * FROM users", Some("id")).unwrap();
        assert!(result.contains("COUNT(id)"), "Expected COUNT(id), got: {}", result);
    }

    #[test]
    fn test_count_without_pk() {
        let result = generate_count_with_pk("SELECT * FROM users", None).unwrap();
        assert!(result.to_uppercase().contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }

    #[test]
    fn test_count_empty_pk() {
        let result = generate_count_with_pk("SELECT * FROM users", Some("")).unwrap();
        assert!(result.to_uppercase().contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }

    #[test]
    fn test_count_whitespace_pk() {
        let result = generate_count_with_pk("SELECT * FROM users", Some("  ")).unwrap();
        assert!(result.to_uppercase().contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }

    #[test]
    fn test_count_with_pk_trimmed() {
        let result = generate_count_with_pk("SELECT * FROM users", Some("  id  ")).unwrap();
        assert!(result.contains("COUNT(id)"), "Expected COUNT(id), got: {}", result);
    }

    #[test]
    fn test_count_with_pk_complex_sql() {
        let result = generate_count_with_pk(
            "SELECT u.* FROM users u LEFT JOIN orders o ON u.id = o.user_id WHERE u.age > 18",
            Some("u.id")
        ).unwrap();
        assert!(result.contains("COUNT(u.id)"), "Expected COUNT(u.id), got: {}", result);
    }

    #[test]
    fn test_count_with_pk_removes_order_by() {
        let result = generate_count_with_pk(
            "SELECT * FROM users ORDER BY id DESC",
            Some("id")
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("COUNT(ID)"), "Expected COUNT(id), got: {}", result);
        assert!(!upper.contains("ORDER BY"), "ORDER BY should be removed, got: {}", result);
    }

    #[test]
    fn test_count_with_pk_backward_compat() {
        // generate_count 应保持原来的行为（COUNT(1)）
        let result = generate_count("SELECT * FROM users WHERE age > 18").unwrap();
        assert!(result.to_uppercase().contains("COUNT(1)"), "Expected COUNT(1), got: {}", result);
    }
}

// ============================================================
// 简化分页 API 测试
// ============================================================

mod generate_page_tests {
    use super::*;

    #[test]
    fn test_parse_sort_fields_basic() {
        let fields = parse_sort_fields("updateTime desc, createTime desc").unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].field, "updateTime");
        assert_eq!(fields[0].order, SortOrder::Desc);
        assert_eq!(fields[1].field, "createTime");
        assert_eq!(fields[1].order, SortOrder::Desc);
    }

    #[test]
    fn test_parse_sort_fields_asc_default() {
        let fields = parse_sort_fields("id").unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].field, "id");
        assert_eq!(fields[0].order, SortOrder::Asc);
    }

    #[test]
    fn test_parse_sort_fields_case_insensitive() {
        let fields = parse_sort_fields("name DESC, age ASC").unwrap();
        assert_eq!(fields[0].order, SortOrder::Desc);
        assert_eq!(fields[1].order, SortOrder::Asc);
    }

    #[test]
    fn test_parse_sort_fields_extra_spaces() {
        let fields = parse_sort_fields("  name   desc  ,   age   asc  ").unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].field, "name");
        assert_eq!(fields[0].order, SortOrder::Desc);
        assert_eq!(fields[1].field, "age");
        assert_eq!(fields[1].order, SortOrder::Asc);
    }

    #[test]
    fn test_parse_sort_fields_empty() {
        let fields = parse_sort_fields("").unwrap();
        assert!(fields.is_empty());
    }

    #[test]
    fn test_parse_sort_fields_whitespace_only() {
        let fields = parse_sort_fields("   ").unwrap();
        assert!(fields.is_empty());
    }

    #[test]
    fn test_parse_sort_fields_invalid_field_name() {
        let result = parse_sort_fields("name; DROP TABLE users");
        assert!(result.is_err(), "Invalid field name should return error");
    }

    #[test]
    fn test_parse_sort_fields_dotted() {
        let fields = parse_sort_fields("t.created_at desc").unwrap();
        assert_eq!(fields[0].field, "t.created_at");
        assert_eq!(fields[0].order, SortOrder::Desc);
    }

    #[test]
    fn test_generate_page_with_sort_string() {
        let result = generate_page(
            "SELECT * FROM users WHERE age > 18",
            1, 10, Some("updateTime desc, createTime desc")
        ).unwrap();
        let upper = result.to_uppercase();
        assert!(upper.contains("UPDATETIME"), "Expected updateTime, got: {}", result);
        assert!(upper.contains("CREATETIME"), "Expected createTime, got: {}", result);
        assert!(upper.contains("LIMIT"), "Expected LIMIT, got: {}", result);
    }

    #[test]
    fn test_generate_page_no_sort() {
        let result = generate_page(
            "SELECT * FROM users ORDER BY name",
            1, 10, None
        ).unwrap();
        let upper = result.to_uppercase();
        // 保留原有 ORDER BY name
        assert!(upper.contains("ORDER BY"), "Expected ORDER BY preserved, got: {}", result);
        assert!(upper.contains("NAME"), "Expected name preserved, got: {}", result);
        assert!(upper.contains("LIMIT"), "Expected LIMIT, got: {}", result);
    }

    #[test]
    fn test_generate_page_empty_sort() {
        let result = generate_page(
            "SELECT * FROM users",
            2, 20, Some("")
        ).unwrap();
        let upper = result.to_uppercase();
        // 不添加排序，只加分页
        assert!(!upper.contains("ORDER BY"), "Should not add ORDER BY, got: {}", result);
        assert!(upper.contains("LIMIT 20"), "Expected LIMIT 20, got: {}", result);
        assert!(upper.contains("OFFSET 20"), "Expected OFFSET 20, got: {}", result);
    }

    #[test]
    fn test_generate_page_smart_merge_replaces_direction() {
        let result = generate_page(
            "SELECT * FROM users ORDER BY name ASC, age DESC",
            1, 10, Some("age asc")
        ).unwrap();
        let upper = result.to_uppercase();
        // SmartMerge: age 从 DESC → ASC
        assert!(upper.contains("AGE ASC"), "age should be replaced to ASC, got: {}", result);
        assert!(upper.contains("NAME ASC"), "name should be preserved, got: {}", result);
    }

    #[test]
    fn test_generate_page_smart_merge_appends_new() {
        let result = generate_page(
            "SELECT * FROM users ORDER BY name ASC",
            1, 10, Some("created_at desc")
        ).unwrap();
        let upper = result.to_uppercase();
        // SmartMerge: name 保留, created_at 追加
        assert!(upper.contains("NAME ASC"), "name should be preserved, got: {}", result);
        assert!(upper.contains("CREATED_AT DESC"), "created_at should be appended, got: {}", result);
    }

    #[test]
    fn test_generate_page_page_zero_error() {
        let result = generate_page("SELECT * FROM users", 0, 10, None);
        assert!(result.is_err(), "page=0 should return error");
    }

    #[test]
    fn test_generate_page_page_size_zero_error() {
        let result = generate_page("SELECT * FROM users", 1, 0, None);
        assert!(result.is_err(), "page_size=0 should return error");
    }
}
