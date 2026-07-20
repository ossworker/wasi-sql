use std::sync::{LazyLock, Mutex};

use sqlparser::ast::*;

use crate::cache::{sql_structure_hash, SqlCache};
use crate::error::SqlError;
use crate::parser::parse_single_statement;

// ============================================================
// 排序字段定义
// ============================================================

/// 排序方向
#[derive(Debug, Clone, PartialEq)]
pub enum SortOrder {
    Asc,
    Desc,
}

/// 排序字段定义
#[derive(Debug, Clone)]
pub struct SortField {
    pub field: String,
    pub order: SortOrder,
}

impl SortField {
    /// 创建升序排序字段
    pub fn asc(field: &str) -> Self {
        SortField {
            field: field.to_string(),
            order: SortOrder::Asc,
        }
    }

    /// 创建降序排序字段
    pub fn desc(field: &str) -> Self {
        SortField {
            field: field.to_string(),
            order: SortOrder::Desc,
        }
    }
}

/// 排序合并策略
#[derive(Debug, Clone, PartialEq)]
pub enum SortMergeStrategy {
    /// 追加到现有 ORDER BY 后面
    Append,
    /// 替换现有 ORDER BY
    Replace,
    /// 插入到现有 ORDER BY 前面
    Prepend,
    /// 智能合并：相同字段替换排序方向，不同字段追加
    SmartMerge,
}

/// 校验排序字段名合法性（只允许字母、数字、下划线、点号）
fn validate_sort_field(field: &str) -> Result<(), SqlError> {
    if field.is_empty() {
        return Err(SqlError::InvalidInput("Sort field name cannot be empty".into()));
    }
    for ch in field.chars() {
        if !ch.is_alphanumeric() && ch != '_' && ch != '.' {
            return Err(SqlError::InvalidInput(format!(
                "Invalid character '{}' in sort field '{}'. Only alphanumeric, underscore and dot are allowed",
                ch, field
            )));
        }
    }
    Ok(())
}

/// 解析字符串格式的排序字段
/// 格式: "updateTime desc, createTime desc" 或 "id asc"
/// 支持: "field [asc|desc]" 逗号分隔，大小写不敏感
pub fn parse_sort_fields(sort_str: &str) -> Result<Vec<SortField>, SqlError> {
    if sort_str.trim().is_empty() {
        return Ok(vec![]);
    }
    sort_str
        .split(',')
        .map(|part| {
            let parts: Vec<&str> = part.trim().split_whitespace().collect();
            match parts.len() {
                1 => {
                    validate_sort_field(parts[0])?;
                    Ok(SortField::asc(parts[0]))
                }
                2 => {
                    validate_sort_field(parts[0])?;
                    let order = match parts[1].to_lowercase().as_str() {
                        "desc" => SortOrder::Desc,
                        _ => SortOrder::Asc,
                    };
                    Ok(SortField {
                        field: parts[0].to_string(),
                        order,
                    })
                }
                _ => Err(SqlError::ParseError(format!(
                    "Invalid sort field: '{}'",
                    part.trim()
                ))),
            }
        })
        .collect()
}

/// 简化版分页 API（主接口）
/// sort: 排序字符串，如 "updateTime desc, createTime desc"
///       为 None 或空时保留原 SQL 排序不变
pub fn generate_page(
    sql: &str,
    page: u32,
    page_size: u32,
    sort: Option<&str>,
) -> Result<String, SqlError> {
    match sort {
        Some(s) if !s.trim().is_empty() => {
            let fields = parse_sort_fields(s)?;
            generate_pagination_with_sort(sql, page, page_size, &fields, SortMergeStrategy::SmartMerge)
        }
        _ => {
            // sort 为空/None：保留原有 ORDER BY，只加分页
            generate_pagination(sql, page, page_size)
        }
    }
}

/// 将 SortField 转换为 sqlparser 的 OrderByExpr
fn sort_field_to_order_by_expr(sort_field: &SortField) -> OrderByExpr {
    let expr = if sort_field.field.contains('.') {
        // 处理带点号的字段名（如 table.column）
        let parts: Vec<&str> = sort_field.field.split('.').collect();
        Expr::CompoundIdentifier(
            parts.iter().map(|p| Ident::new(*p)).collect(),
        )
    } else {
        Expr::Identifier(Ident::new(&sort_field.field))
    };

    let asc = match sort_field.order {
        SortOrder::Asc => Some(true),
        SortOrder::Desc => Some(false),
    };

    OrderByExpr {
        expr,
        options: OrderByOptions {
            asc,
            nulls_first: None,
        },
        with_fill: None,
    }
}

/// 规范化字段名：去除反引号和表前缀，转小写
/// 例如: `u`.`name` → name, t.created_at → created_at
fn normalize_field_name(name: &str) -> String {
    name.trim_matches('`')
        .rsplit('.')
        .next()
        .unwrap_or(name)
        .trim_matches('`')
        .to_lowercase()
}

/// 从 OrderByExpr 中提取规范化的字段名
fn extract_field_name_from_order_expr(expr: &OrderByExpr) -> String {
    match &expr.expr {
        Expr::Identifier(ident) => normalize_field_name(&ident.value),
        Expr::CompoundIdentifier(idents) => {
            // 取最后一段作为字段名
            idents
                .last()
                .map(|i| normalize_field_name(&i.value))
                .unwrap_or_default()
        }
        other => normalize_field_name(&other.to_string()),
    }
}

/// 增强版分页生成器 - 支持自定义排序字段
///
/// # Arguments
/// * `sql` - 原始 SQL 语句
/// * `page` - 页码（从1开始）
/// * `page_size` - 每页大小
/// * `sort_fields` - 自定义排序字段列表
/// * `strategy` - 排序合并策略（Append/Replace/Prepend）
pub fn generate_pagination_with_sort(
    sql: &str,
    page: u32,
    page_size: u32,
    sort_fields: &[SortField],
    strategy: SortMergeStrategy,
) -> Result<String, SqlError> {
    if page == 0 {
        return Err(SqlError::InvalidInput("Page number must be >= 1".into()));
    }
    if page_size == 0 {
        return Err(SqlError::InvalidInput("Page size must be >= 1".into()));
    }

    // 校验排序字段名合法性
    for sf in sort_fields {
        validate_sort_field(&sf.field)?;
    }

    // 如果没有排序字段，回退到普通分页
    if sort_fields.is_empty() {
        return generate_pagination(sql, page, page_size);
    }

    // 需要修改 ORDER BY，必须走 AST 路径
    let stmt = parse_single_statement(sql)?;
    let query = match stmt {
        Statement::Query(query) => *query,
        _ => return Err(SqlError::UnsupportedSql("Only SELECT statements supported".into())),
    };

    let paginated_query = build_pagination_query_with_sort(query, page, page_size, sort_fields, strategy);
    Ok(paginated_query.to_string())
}

/// 简洁版：默认 SmartMerge 策略
pub fn generate_pagination_sorted(
    sql: &str,
    page: u32,
    page_size: u32,
    sort_fields: &[SortField],
) -> Result<String, SqlError> {
    generate_pagination_with_sort(sql, page, page_size, sort_fields, SortMergeStrategy::SmartMerge)
}

/// 构建带排序的分页查询
fn build_pagination_query_with_sort(
    mut query: Query,
    page: u32,
    page_size: u32,
    sort_fields: &[SortField],
    strategy: SortMergeStrategy,
) -> Query {
    let offset = (page as u64 - 1) * page_size as u64;

    // 转换新排序字段为 OrderByExpr
    let new_order_exprs: Vec<OrderByExpr> = sort_fields
        .iter()
        .map(sort_field_to_order_by_expr)
        .collect();

    // 获取现有排序字段
    let existing_exprs: Vec<OrderByExpr> = match &query.order_by {
        Some(order_by) => match &order_by.kind {
            OrderByKind::Expressions(exprs) => exprs.clone(),
            OrderByKind::All(_) => Vec::new(),
        },
        None => Vec::new(),
    };

    // 根据策略合并排序字段
    let merged_exprs = match strategy {
        SortMergeStrategy::Replace => new_order_exprs,
        SortMergeStrategy::Append => {
            let mut merged = existing_exprs;
            merged.extend(new_order_exprs);
            merged
        }
        SortMergeStrategy::Prepend => {
            let mut merged = new_order_exprs;
            merged.extend(existing_exprs);
            merged
        }
        SortMergeStrategy::SmartMerge => {
            let mut merged = existing_exprs;
            for (custom_field, custom_expr) in sort_fields.iter().zip(new_order_exprs.into_iter()) {
                let normalized_custom = normalize_field_name(&custom_field.field);
                if let Some(pos) = merged.iter().position(|item| {
                    extract_field_name_from_order_expr(item) == normalized_custom
                }) {
                    // 相同字段：替换排序方向
                    merged[pos] = custom_expr;
                } else {
                    // 不同字段：追加到末尾
                    merged.push(custom_expr);
                }
            }
            merged
        }
    };

    // 设置 ORDER BY
    query.order_by = Some(OrderBy {
        kind: OrderByKind::Expressions(merged_exprs),
        interpolate: None,
    });

    // 设置 LIMIT/OFFSET
    let limit_expr = Expr::value(Value::Number(page_size.to_string(), false));
    let offset_clause = if offset > 0 {
        Some(Offset {
            value: Expr::value(Value::Number(offset.to_string(), false)),
            rows: OffsetRows::None,
        })
    } else {
        None
    };

    query.limit_clause = Some(LimitClause::LimitOffset {
        limit: Some(limit_expr),
        offset: offset_clause,
        limit_by: vec![],
    });

    query
}

/// 全局 SQL 缓存实例
static CACHE: LazyLock<Mutex<SqlCache>> = LazyLock::new(|| Mutex::new(SqlCache::new(10000)));

/// 检测是否为简单 SQL（可以走快速路径）
fn is_simple_sql(sql: &str) -> bool {
    let upper = sql.to_uppercase();
    let select_count = upper.matches("SELECT ").count();
    select_count == 1
        && !upper.contains(" JOIN ")
        && !upper.contains(" UNION ")
        && !upper.contains(" INTERSECT ")
        && !upper.contains(" EXCEPT ")
}

/// 快速路径分页：直接字符串操作
fn fast_pagination(sql: &str, page: u32, page_size: u32) -> Option<String> {
    if !is_simple_sql(sql) {
        return None;
    }

    let offset = (page as u64 - 1) * page_size as u64;

    // 移除已有的 LIMIT/OFFSET
    let upper = sql.to_uppercase();
    let base_sql = if let Some(limit_pos) = upper.rfind(" LIMIT ") {
        sql[..limit_pos].trim_end()
    } else {
        sql.trim_end()
    };

    if offset > 0 {
        Some(format!("{} LIMIT {} OFFSET {}", base_sql, page_size, offset))
    } else {
        Some(format!("{} LIMIT {}", base_sql, page_size))
    }
}

/// 生成分页查询语句（带快速路径优化）
/// 输入原始 SQL、页码（从1开始）、每页大小
/// 输出带 LIMIT/OFFSET 的分页 SQL
pub fn generate_pagination(sql: &str, page: u32, page_size: u32) -> Result<String, SqlError> {
    if page == 0 {
        return Err(SqlError::InvalidInput("Page number must be >= 1".into()));
    }
    if page_size == 0 {
        return Err(SqlError::InvalidInput("Page size must be >= 1".into()));
    }

    // 快速路径
    if let Some(result) = fast_pagination(sql, page, page_size) {
        return Ok(result);
    }

    // 标准路径
    generate_pagination_full(sql, page, page_size)
}

/// 带缓存的分页生成
/// 缓存的是去除 LIMIT/OFFSET 后的基础 SQL，然后拼接新的分页参数
pub fn generate_pagination_cached(sql: &str, page: u32, page_size: u32) -> Result<String, SqlError> {
    if page == 0 {
        return Err(SqlError::InvalidInput("Page number must be >= 1".into()));
    }
    if page_size == 0 {
        return Err(SqlError::InvalidInput("Page size must be >= 1".into()));
    }

    // 快速路径优先
    if let Some(result) = fast_pagination(sql, page, page_size) {
        return Ok(result);
    }

    let hash = sql_structure_hash(sql);
    let offset = (page as u64 - 1) * page_size as u64;

    // 尝试缓存命中（缓存中存的是 base SQL，不含 LIMIT/OFFSET）
    {
        let mut cache = CACHE.lock().unwrap();
        if let Some(base_sql) = cache.get_pagination(&hash) {
            let base = base_sql.clone();
            drop(cache);
            return Ok(format_pagination(&base, page_size, offset));
        }
    }

    // 未命中，执行完整解析得到 base SQL
    let stmt = parse_single_statement(sql)?;
    let query = match stmt {
        Statement::Query(query) => *query,
        _ => return Err(SqlError::UnsupportedSql("Only SELECT statements supported".into())),
    };

    // 去掉 limit 后得到 base
    let mut base_query = query;
    base_query.limit_clause = None;
    let base_sql = base_query.to_string();

    // 写入缓存
    {
        let mut cache = CACHE.lock().unwrap();
        cache.insert_pagination(hash, base_sql.clone());
    }

    Ok(format_pagination(&base_sql, page_size, offset))
}

/// 格式化分页 SQL
fn format_pagination(base_sql: &str, page_size: u32, offset: u64) -> String {
    if offset > 0 {
        format!("{} LIMIT {} OFFSET {}", base_sql, page_size, offset)
    } else {
        format!("{} LIMIT {}", base_sql, page_size)
    }
}

/// 清除分页缓存
pub fn clear_cache() {
    let mut cache = CACHE.lock().unwrap();
    cache.clear();
}

/// 标准路径：通过 AST 解析生成分页 SQL
fn generate_pagination_full(sql: &str, page: u32, page_size: u32) -> Result<String, SqlError> {
    let stmt = parse_single_statement(sql)?;

    let query = match stmt {
        Statement::Query(query) => *query,
        _ => return Err(SqlError::UnsupportedSql("Only SELECT statements supported".into())),
    };

    let paginated_query = build_pagination_query(query, page, page_size);

    Ok(paginated_query.to_string())
}

fn build_pagination_query(mut query: Query, page: u32, page_size: u32) -> Query {
    let offset = (page as u64 - 1) * page_size as u64;

    let limit_expr = Expr::value(Value::Number(page_size.to_string(), false));

    let offset_clause = if offset > 0 {
        Some(Offset {
            value: Expr::value(Value::Number(offset.to_string(), false)),
            rows: OffsetRows::None,
        })
    } else {
        None
    };

    query.limit_clause = Some(LimitClause::LimitOffset {
        limit: Some(limit_expr),
        offset: offset_clause,
        limit_by: vec![],
    });

    query
}

