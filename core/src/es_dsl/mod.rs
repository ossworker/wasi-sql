pub mod agg;
pub mod query;
pub mod sort;
pub mod types;

use std::sync::{LazyLock, Mutex};

use serde_json::json;
use sqlparser::ast::*;

use crate::cache::{sql_structure_hash, string_hash, SqlCache};
use crate::error::SqlError;
use crate::parser::parse_single_statement;

use self::query::expr_to_json_value;
use self::types::{EsAdvancedConfig, EsQuery};

/// 全局 SQL 缓存实例
static CACHE: LazyLock<Mutex<SqlCache>> = LazyLock::new(|| Mutex::new(SqlCache::new(10000)));

/// SQL 转 ES DSL 的主入口
/// config 为 JSON 格式配置（支持高级特性）
pub fn to_es_dsl(sql: &str, config: &str) -> Result<String, SqlError> {
    let stmt = parse_single_statement(sql)?;

    let query_ast = match stmt {
        Statement::Query(query) => *query,
        _ => {
            return Err(SqlError::UnsupportedSql(
                "Only SELECT statements are supported".into(),
            ))
        }
    };

    // 解析高级配置
    let advanced_config: EsAdvancedConfig = if config.is_empty() || config == "{}" {
        EsAdvancedConfig::default()
    } else {
        serde_json::from_str(config)
            .map_err(|e| SqlError::TransformError(format!("Invalid config JSON: {}", e)))?
    };

    let es_query = build_es_query(&query_ast, &advanced_config)?;

    serde_json::to_string(&es_query).map_err(|e| SqlError::TransformError(e.to_string()))
}

/// 带缓存的 ES DSL 生成
pub fn to_es_dsl_cached(sql: &str, config: &str) -> Result<String, SqlError> {
    let sql_hash = sql_structure_hash(sql);
    let config_hash = string_hash(config);

    // 尝试缓存命中
    {
        let mut cache = CACHE.lock().unwrap();
        if let Some(cached) = cache.get_es_dsl(&sql_hash, &config_hash) {
            return Ok(cached.clone());
        }
    }

    // 未命中，执行转换
    let result = to_es_dsl(sql, config)?;

    // 写入缓存
    {
        let mut cache = CACHE.lock().unwrap();
        cache.insert_es_dsl(sql_hash, config_hash, result.clone());
    }

    Ok(result)
}

/// 清除 ES DSL 缓存
pub fn clear_cache() {
    let mut cache = CACHE.lock().unwrap();
    cache.clear();
}

fn build_es_query(query_ast: &Query, config: &EsAdvancedConfig) -> Result<EsQuery, SqlError> {
    let mut es = EsQuery::default();

    if let SetExpr::Select(ref select) = *query_ast.body {
        // WHERE → query (支持 nested)
        if let Some(ref where_clause) = select.selection {
            es.query = Some(query::convert_where_to_query_with_nested(
                where_clause,
                &config.nested_paths,
            )?);
        }

        // GROUP BY → aggregations (支持 date_histogram)
        let group_exprs = extract_group_by_exprs(&select.group_by);
        es.aggs = agg::convert_group_by_to_aggs_with_config(
            &group_exprs,
            &select.projection,
            config.date_histogram_fields.as_ref(),
        )?;

        // SELECT fields → _source
        es.source = extract_source_fields(&select.projection);
    }

    // ORDER BY → sort
    let order_exprs = extract_order_by_exprs(query_ast);
    es.sort = sort::convert_order_by_to_sort(&order_exprs)?;

    // LIMIT/OFFSET → size/from
    if let Some(ref limit_clause) = query_ast.limit_clause {
        match limit_clause {
            LimitClause::LimitOffset { limit, offset, .. } => {
                if let Some(ref limit_expr) = limit {
                    es.size = Some(expr_to_u64(limit_expr)?);
                }
                if let Some(ref offset_val) = offset {
                    es.from = Some(expr_to_u64(&offset_val.value)?);
                }
            }
            LimitClause::OffsetCommaLimit { offset, limit } => {
                es.from = Some(expr_to_u64(offset)?);
                es.size = Some(expr_to_u64(limit)?);
            }
        }
    }

    // 应用高级配置
    apply_advanced_config(&mut es, config)?;

    Ok(es)
}

/// 应用高级配置项（script_score, geo_distance, highlight）
fn apply_advanced_config(es: &mut EsQuery, config: &EsAdvancedConfig) -> Result<(), SqlError> {
    // script_score: 包装现有 query
    if let Some(ref script) = config.script_score {
        let original_query = es.query.take().unwrap_or(json!({"match_all": {}}));
        es.query = Some(json!({
            "function_score": {
                "query": original_query,
                "script_score": {
                    "script": script
                }
            }
        }));
    }

    // geo_distance: 添加 geo_distance filter 到 query 的 bool.filter 中
    if let Some(ref geo_fields) = config.geo_fields {
        for (field, geo_config) in geo_fields {
            let geo_query = json!({
                "geo_distance": {
                    "distance": &geo_config.distance,
                    field: {
                        "lat": geo_config.lat,
                        "lon": geo_config.lon
                    }
                }
            });
            let original_query = es.query.take().unwrap_or(json!({"match_all": {}}));
            es.query = Some(json!({
                "bool": {
                    "must": [original_query],
                    "filter": [geo_query]
                }
            }));
        }
    }

    // highlight
    if let Some(ref highlight_config) = config.highlight {
        let mut highlight_fields = serde_json::Map::new();
        for field in &highlight_config.fields {
            highlight_fields.insert(field.clone(), json!({}));
        }
        let mut highlight = json!({
            "fields": highlight_fields
        });
        if let Some(ref pre_tags) = highlight_config.pre_tags {
            highlight
                .as_object_mut()
                .unwrap()
                .insert("pre_tags".to_string(), json!(pre_tags));
        }
        if let Some(ref post_tags) = highlight_config.post_tags {
            highlight
                .as_object_mut()
                .unwrap()
                .insert("post_tags".to_string(), json!(post_tags));
        }
        es.highlight = Some(highlight);
    }

    Ok(())
}

/// 从 GroupByExpr 中提取表达式列表
fn extract_group_by_exprs(group_by: &GroupByExpr) -> Vec<Expr> {
    match group_by {
        GroupByExpr::Expressions(exprs, _) => exprs.clone(),
        GroupByExpr::All(_) => Vec::new(),
    }
}

/// 从 Query 的 order_by 中提取 OrderByExpr 列表
fn extract_order_by_exprs(query: &Query) -> Vec<OrderByExpr> {
    match &query.order_by {
        Some(order_by) => match &order_by.kind {
            OrderByKind::Expressions(exprs) => exprs.clone(),
            OrderByKind::All(_) => Vec::new(),
        },
        None => Vec::new(),
    }
}

/// 从 SELECT projection 中提取普通字段名作为 _source
fn extract_source_fields(projection: &[SelectItem]) -> Option<Vec<String>> {
    let mut fields = Vec::new();

    for item in projection {
        match item {
            SelectItem::UnnamedExpr(expr) => {
                if let Ok(name) = query::expr_to_field_name(expr) {
                    fields.push(name);
                }
                // 如果是函数或其他表达式，跳过（不加入 _source）
            }
            SelectItem::ExprWithAlias { expr, .. } => {
                if let Ok(name) = query::expr_to_field_name(expr) {
                    fields.push(name);
                }
            }
            SelectItem::Wildcard(_) => {
                // SELECT * 不限制 _source
                return None;
            }
            SelectItem::QualifiedWildcard(_, _) => {
                return None;
            }
            _ => {}
        }
    }

    if fields.is_empty() {
        None
    } else {
        Some(fields)
    }
}

/// 将表达式转换为 u64（用于 LIMIT/OFFSET）
fn expr_to_u64(expr: &Expr) -> Result<u64, SqlError> {
    let value = expr_to_json_value(expr)?;
    match value.as_u64() {
        Some(n) => Ok(n),
        None => match value.as_i64() {
            Some(n) if n >= 0 => Ok(n as u64),
            _ => Err(SqlError::TransformError(format!(
                "Expected non-negative integer for LIMIT/OFFSET, got: {}",
                value
            ))),
        },
    }
}
