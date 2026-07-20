use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use sqlparser::ast::*;

use crate::cache::{sql_structure_hash, SqlCache};
use crate::error::SqlError;
use crate::optimizer::{check_on_has_extra_filter, remove_unnecessary_joins};
use crate::parser::parse_single_statement;

/// 全局 SQL 缓存实例
static CACHE: LazyLock<Mutex<SqlCache>> = LazyLock::new(|| Mutex::new(SqlCache::new(10000)));

/// 检测是否为简单 SQL（可以走快速路径）
/// 无 JOIN、无子查询、无 UNION/INTERSECT/EXCEPT
fn is_simple_sql(sql: &str) -> bool {
    let upper = sql.to_uppercase();
    let select_count = upper.matches("SELECT ").count();
    select_count == 1
        && !upper.contains(" JOIN ")
        && !upper.contains(" UNION ")
        && !upper.contains(" INTERSECT ")
        && !upper.contains(" EXCEPT ")
}

/// 快速路径 COUNT（支持自定义 count 表达式）
fn fast_count_with_expr(sql: &str, count_expr: &str) -> Option<String> {
    let upper = sql.to_uppercase();

    // 找到主 FROM 位置
    let from_pos = upper.find(" FROM ")?;

    // 从 FROM 开始截取
    let working = &sql[from_pos..];
    let working_upper = &upper[from_pos..];

    // 去除 ORDER BY（从后往前找）
    let without_order = if let Some(order_pos) = working_upper.rfind(" ORDER BY ") {
        &working[..order_pos]
    } else {
        working
    };

    // 去除 LIMIT
    let without_order_upper = without_order.to_uppercase();
    let clean = if let Some(limit_pos) = without_order_upper.rfind(" LIMIT ") {
        &without_order[..limit_pos]
    } else {
        without_order
    };

    Some(format!("SELECT {}{}", count_expr, clean))
}

/// 生成 COUNT 查询语句（带快速路径优化）
/// 输入原始 SELECT SQL，输出优化的 COUNT(1) SQL
pub fn generate_count(sql: &str) -> Result<String, SqlError> {
    generate_count_with_pk(sql, None)
}

/// COUNT 生成 - 支持自定义主键
/// pk: 主键字段名，为 None 或空时使用 COUNT(1)
pub fn generate_count_with_pk(sql: &str, pk: Option<&str>) -> Result<String, SqlError> {
    let count_expr = match pk {
        Some(key) if !key.trim().is_empty() => format!("COUNT({})", key.trim()),
        _ => "COUNT(1)".to_string(),
    };

    // 快速路径：简单 SQL 直接字符串操作（无需解析）
    if is_simple_sql(sql) {
        if let Some(result) = fast_count_with_expr(sql, &count_expr) {
            return Ok(result);
        }
    }

    // AST+字符串路径：解析 AST 获取结构信息，然后用字符串操作生成结果
    let stmt = parse_single_statement(sql)?;
    let query = match stmt {
        Statement::Query(q) => *q,
        _ => {
            return Err(SqlError::UnsupportedSql(
                "Only SELECT statements supported".into(),
            ))
        }
    };

    // 尝试 AST 引导的字符串拼接路径
    match build_count_by_string_with_expr(sql, &query, &count_expr) {
        Ok(result) => Ok(result),
        Err(_) => {
            // 回退到完整 AST 修改 + to_string()
            generate_count_full_from_query_with_expr(query, &count_expr)
        }
    }
}

/// 带缓存的 COUNT 生成
pub fn generate_count_cached(sql: &str) -> Result<String, SqlError> {
    generate_count_cached_with_pk(sql, None)
}

/// 带缓存的 COUNT 生成（支持自定义主键）
pub fn generate_count_cached_with_pk(sql: &str, pk: Option<&str>) -> Result<String, SqlError> {
    let hash = sql_structure_hash(sql);

    // 尝试缓存命中（只有 pk 为 None/空 时才走缓存）
    let use_cache = matches!(pk, None | Some(""));
    if use_cache {
        let mut cache = CACHE.lock().unwrap();
        if let Some(cached) = cache.get_count(&hash) {
            return Ok(cached.clone());
        }
    }

    // 未命中，执行转换
    let result = generate_count_with_pk(sql, pk)?;

    // 写入缓存（只缓存默认 COUNT(1)）
    if use_cache {
        let mut cache = CACHE.lock().unwrap();
        cache.insert_count(hash, result.clone());
    }

    Ok(result)
}

/// 清除 COUNT 缓存（供外部重置使用）
pub fn clear_cache() {
    let mut cache = CACHE.lock().unwrap();
    cache.clear();
}

// ============================================================
// AST + 字符串拼接路径（高性能）
// ============================================================

/// 核心（支持自定义 count 表达式）：用 AST 理解结构，用字符串操作生成结果
/// 避免 AST to_string() 的重序列化开销
fn build_count_by_string_with_expr(original_sql: &str, query: &Query, count_expr: &str) -> Result<String, SqlError> {
    let upper = original_sql.to_uppercase();

    // 定位主 FROM 子句位置（跳过子查询中的 FROM）
    let from_pos = find_main_from_position(&upper)?;

    // 从 FROM 开始截取原始 SQL（保留原始大小写）
    let after_select = &original_sql[from_pos..];

    // 移除 ORDER BY（从后向前查找，跳过括号内的）
    let without_order = remove_trailing_clause(after_select, "ORDER BY");

    // 移除 LIMIT/OFFSET
    let without_limit = remove_trailing_clause(&without_order, "LIMIT");

    // 移除 OFFSET（如果单独出现，某些方言）
    let without_offset = remove_trailing_clause(&without_limit, "OFFSET");

    // 处理 LEFT JOIN 移除
    let final_sql = remove_left_joins_by_ast(&without_offset, query)?;

    // 拼接最终结果
    let trimmed = final_sql.trim();
    if trimmed.is_empty() {
        return Err(SqlError::ParseError("Empty result after processing".into()));
    }

    Ok(format!("SELECT {} {}", count_expr, trimmed))
}

/// 在原始 SQL 中定位主 FROM 子句位置
/// 跳过子查询中的 FROM（通过括号深度追踪）
fn find_main_from_position(upper_sql: &str) -> Result<usize, SqlError> {
    let mut depth: i32 = 0;
    let bytes = upper_sql.as_bytes();
    let len = bytes.len();

    let mut i = 0;
    while i < len.saturating_sub(4) {
        match bytes[i] {
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            b'\'' => {
                // 跳过字符串字面量
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        i += 1;
                        // 处理转义的单引号 ''
                        if i < len && bytes[i] == b'\'' {
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
            }
            b'F' if depth == 0 => {
                // 检查是否为 "FROM" 后跟空白字符
                if i + 4 <= len && &upper_sql[i..i + 4] == "FROM" {
                    // 确保 FROM 后面是空白或结束
                    if i + 4 == len || bytes[i + 4].is_ascii_whitespace() {
                        // 确保 FROM 前面是空白（不是某个标识符的一部分）
                        if i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')' {
                            return Ok(i);
                        }
                    }
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    Err(SqlError::ParseError("Cannot find FROM clause".into()))
}

/// 从字符串末尾移除指定子句（如 ORDER BY、LIMIT、OFFSET）
/// 使用从后向前查找，跳过括号内的匹配
fn remove_trailing_clause(sql: &str, clause: &str) -> String {
    let upper = sql.to_uppercase();
    if let Some(pos) = rfind_outside_parens(&upper, clause) {
        sql[..pos].trim_end().to_string()
    } else {
        sql.to_string()
    }
}

/// 从后向前查找关键字，跳过括号内的匹配
fn rfind_outside_parens(upper_sql: &str, keyword: &str) -> Option<usize> {
    let bytes = upper_sql.as_bytes();
    let kw_bytes = keyword.as_bytes();
    let kw_len = kw_bytes.len();
    let len = bytes.len();

    if len < kw_len {
        return None;
    }

    // 先计算每个位置的括号深度（从右往左）
    // 从右向左扫描，追踪括号深度
    let mut depth: i32 = 0;
    let mut i = len;

    while i >= kw_len {
        i -= 1;
        match bytes[i] {
            b')' => depth += 1,
            b'(' => depth -= 1,
            b'\'' => {
                // 反向跳过字符串字面量
                if i > 0 {
                    i -= 1;
                    while i > 0 {
                        if bytes[i] == b'\'' {
                            // 检查是否为转义
                            if i > 0 && bytes[i - 1] == b'\'' {
                                i -= 2;
                                continue;
                            }
                            break;
                        }
                        i -= 1;
                    }
                }
            }
            _ => {}
        }

        if depth == 0 && i + kw_len <= len {
            // 检查当前位置是否匹配关键字
            if &upper_sql[i..i + kw_len] == keyword {
                // 确保关键字前面是空白或开头
                let before_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
                // 确保关键字后面是空白或结束
                let after_ok =
                    i + kw_len == len || bytes[i + kw_len].is_ascii_whitespace();
                if before_ok && after_ok {
                    return Some(i);
                }
            }
        }
    }

    None
}

/// 使用 AST 信息移除不必要的 LEFT JOIN
/// 如果 WHERE 中没有引用某个 LEFT JOIN 的表，且 ON 条件中没有额外过滤，则从字符串中移除该 JOIN
fn remove_left_joins_by_ast(sql: &str, query: &Query) -> Result<String, SqlError> {
    // 只处理简单 SELECT（非 UNION 等）
    let select = match query.body.as_ref() {
        SetExpr::Select(s) => s,
        _ => return Ok(sql.to_string()),
    };

    // 检查是否有 LEFT JOIN
    let has_left_join = select.from.iter().any(|twj| {
        twj.joins.iter().any(|j| matches!(
            &j.join_operator,
            JoinOperator::Left(_) | JoinOperator::LeftOuter(_)
                | JoinOperator::LeftSemi(_) | JoinOperator::LeftAnti(_)
        ))
    });

    if !has_left_join {
        return Ok(sql.to_string());
    }

    // 收集 WHERE 中引用的表
    let referenced_tables = match &select.selection {
        Some(expr) => collect_referenced_tables(expr),
        None => HashSet::new(),
    };

    // 找出需要移除的 LEFT JOIN 表名/别名
    let mut tables_to_remove: HashSet<String> = HashSet::new();
    for twj in &select.from {
        for join in &twj.joins {
            match &join.join_operator {
                JoinOperator::Left(_)
                | JoinOperator::LeftOuter(_)
                | JoinOperator::LeftSemi(_)
                | JoinOperator::LeftAnti(_) => {
                    if let Some(name) = extract_join_table_name(&join.relation) {
                        let name_lower = name.to_lowercase();
                        // WHERE 引用了该表 → 不可移除
                        if referenced_tables.contains(&name_lower) {
                            continue;
                        }
                        // ON 有额外过滤 → 不可移除
                        if check_on_has_extra_filter(&join.join_operator, &name_lower) {
                            continue;
                        }
                        // 可以移除
                        tables_to_remove.insert(name_lower);
                    }
                }
                _ => {}
            }
        }
    }

    if tables_to_remove.is_empty() {
        return Ok(sql.to_string());
    }

    // 在字符串中移除对应的 LEFT JOIN 子句
    remove_left_join_clauses(sql, &tables_to_remove)
}

/// 从字符串中移除指定表的 LEFT JOIN 子句
fn remove_left_join_clauses(sql: &str, tables_to_remove: &HashSet<String>) -> Result<String, SqlError> {
    let upper = sql.to_uppercase();
    let bytes = upper.as_bytes();
    let len = bytes.len();

    let mut result = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        // 检查是否为 LEFT JOIN（或 LEFT OUTER JOIN）
        if bytes[i] == b'L' && is_left_join_at(&upper, i) {
            // 找到完整的 LEFT [OUTER] JOIN 开始
            let join_start = i;

            // 跳过 "LEFT" 
            i += 4;
            i = skip_whitespace(&upper, i);

            // 跳过可选的 "OUTER"
            if i < len && upper[i..].starts_with("OUTER") {
                i += 5;
                i = skip_whitespace(&upper, i);
            }

            // 跳过 "JOIN"
            if i < len && upper[i..].starts_with("JOIN") {
                i += 4;
                i = skip_whitespace(&upper, i);
            }

            // 提取表名（可能带 schema.table 或 table alias）
            let table_name = extract_table_name_from_position(sql, &upper, i);

            // 找到 ON 子句的结束位置（下一个 JOIN、WHERE、GROUP BY、ORDER BY、LIMIT 或结束）
            let join_end = find_join_clause_end(&upper, i);

            if let Some(ref name) = table_name {
                if tables_to_remove.contains(&name.to_lowercase()) {
                    // 跳过此 LEFT JOIN 子句
                    i = join_end;
                    continue;
                }
            }

            // 保留此 LEFT JOIN
            result.push_str(&sql[join_start..join_end]);
            i = join_end;
        } else {
            result.push(sql.as_bytes()[i] as char);
            i += 1;
        }
    }

    Ok(result)
}

/// 检查指定位置是否为 LEFT JOIN 关键字的开始
fn is_left_join_at(upper: &str, pos: usize) -> bool {
    let remaining = &upper[pos..];
    if !remaining.starts_with("LEFT") {
        return false;
    }
    let after_left = &remaining[4..];
    let trimmed = after_left.trim_start();
    trimmed.starts_with("JOIN") || trimmed.starts_with("OUTER")
}

/// 跳过空白字符
fn skip_whitespace(s: &str, mut pos: usize) -> usize {
    let bytes = s.as_bytes();
    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    pos
}

/// 从指定位置提取表名（含别名处理）
fn extract_table_name_from_position(original: &str, upper: &str, pos: usize) -> Option<String> {
    let bytes = upper.as_bytes();
    let len = bytes.len();

    if pos >= len {
        return None;
    }

    // 跳过可能的 schema 前缀（如 schema.table）
    let mut end = pos;
    // 读取标识符（可能含反引号）
    if end < len && bytes[end] == b'`' {
        end += 1;
        while end < len && bytes[end] != b'`' {
            end += 1;
        }
        if end < len {
            end += 1; // 跳过结束反引号
        }
    } else {
        while end < len && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'.') {
            end += 1;
        }
    }

    let full_name = original[pos..end].trim();
    if full_name.is_empty() {
        return None;
    }

    // 查看是否有别名（空格后的标识符，不是 ON）
    let after_name = skip_whitespace(upper, end);
    if after_name < len && !upper[after_name..].starts_with("ON") && !upper[after_name..].starts_with("USING") {
        // 可能是别名
        let mut alias_end = after_name;
        if alias_end < len && bytes[alias_end] == b'`' {
            alias_end += 1;
            while alias_end < len && bytes[alias_end] != b'`' {
                alias_end += 1;
            }
            if alias_end < len {
                alias_end += 1;
            }
        } else {
            while alias_end < len
                && (bytes[alias_end].is_ascii_alphanumeric() || bytes[alias_end] == b'_')
            {
                alias_end += 1;
            }
        }
        let alias = original[after_name..alias_end].trim();
        if !alias.is_empty()
            && !alias.eq_ignore_ascii_case("ON")
            && !alias.eq_ignore_ascii_case("USING")
        {
            return Some(alias.to_lowercase());
        }
    }

    // 取表名最后一部分（去掉 schema.）
    let name = if let Some(dot_pos) = full_name.rfind('.') {
        &full_name[dot_pos + 1..]
    } else {
        full_name
    };
    // 去掉反引号
    let name = name.trim_matches('`');
    Some(name.to_lowercase())
}

/// 找到 JOIN 子句的结束位置
fn find_join_clause_end(upper: &str, from_pos: usize) -> usize {
    let bytes = upper.as_bytes();
    let len = bytes.len();
    let mut i = from_pos;
    let mut depth: i32 = 0;

    // 需要先跳过当前 JOIN 的表名和 ON 条件
    // 结束标志：遇到下一个顶层 JOIN / WHERE / GROUP BY / HAVING / ORDER BY / LIMIT / OFFSET
    while i < len {
        match bytes[i] {
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            b'\'' => {
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < len && bytes[i] == b'\'' {
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
            }
            _ if depth == 0 => {
                // 检查是否到达下一个子句
                if is_clause_boundary(upper, i) {
                    return i;
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    len
}

/// 检查指定位置是否为子句边界
fn is_clause_boundary(upper: &str, pos: usize) -> bool {
    let remaining = &upper[pos..];
    let prefixes = [
        "LEFT JOIN", "LEFT OUTER JOIN", "RIGHT JOIN", "RIGHT OUTER JOIN",
        "INNER JOIN", "CROSS JOIN", "JOIN ", "FULL JOIN", "FULL OUTER JOIN",
        "WHERE ", "GROUP BY", "HAVING ", "ORDER BY", "LIMIT ", "OFFSET ",
        "UNION ", "INTERSECT ", "EXCEPT ",
    ];

    // 确保前面是空白
    if pos > 0 && !upper.as_bytes()[pos - 1].is_ascii_whitespace() {
        return false;
    }

    for prefix in &prefixes {
        if remaining.starts_with(prefix) {
            return true;
        }
    }
    false
}

/// 从表达式中收集所有被引用的表别名/表名（复用 optimizer 中的逻辑）
fn collect_referenced_tables(expr: &Expr) -> HashSet<String> {
    let mut tables = HashSet::new();
    collect_tables_from_expr(expr, &mut tables);
    tables
}

fn collect_tables_from_expr(expr: &Expr, tables: &mut HashSet<String>) {
    match expr {
        Expr::CompoundIdentifier(parts) => {
            if parts.len() >= 2 {
                tables.insert(parts[0].value.to_lowercase());
            }
        }
        Expr::BinaryOp { left, right, .. } => {
            collect_tables_from_expr(left, tables);
            collect_tables_from_expr(right, tables);
        }
        Expr::UnaryOp { expr: inner, .. } => {
            collect_tables_from_expr(inner, tables);
        }
        Expr::IsNull(inner) | Expr::IsNotNull(inner) => {
            collect_tables_from_expr(inner, tables);
        }
        Expr::IsTrue(inner)
        | Expr::IsFalse(inner)
        | Expr::IsNotTrue(inner)
        | Expr::IsNotFalse(inner) => {
            collect_tables_from_expr(inner, tables);
        }
        Expr::InList { expr: inner, list, .. } => {
            collect_tables_from_expr(inner, tables);
            for item in list {
                collect_tables_from_expr(item, tables);
            }
        }
        Expr::InSubquery { expr: inner, .. } => {
            collect_tables_from_expr(inner, tables);
        }
        Expr::Between { expr: inner, low, high, .. } => {
            collect_tables_from_expr(inner, tables);
            collect_tables_from_expr(low, tables);
            collect_tables_from_expr(high, tables);
        }
        Expr::Like { expr: inner, pattern, .. } | Expr::ILike { expr: inner, pattern, .. } => {
            collect_tables_from_expr(inner, tables);
            collect_tables_from_expr(pattern, tables);
        }
        Expr::Nested(inner) => {
            collect_tables_from_expr(inner, tables);
        }
        Expr::Function(func) => {
            if let FunctionArguments::List(arg_list) = &func.args {
                for arg in &arg_list.args {
                    match arg {
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => {
                            collect_tables_from_expr(e, tables);
                        }
                        FunctionArg::Named { arg: FunctionArgExpr::Expr(e), .. } => {
                            collect_tables_from_expr(e, tables);
                        }
                        FunctionArg::ExprNamed { arg: FunctionArgExpr::Expr(e), .. } => {
                            collect_tables_from_expr(e, tables);
                        }
                        _ => {}
                    }
                }
            }
        }
        Expr::Case { operand, conditions, else_result, .. } => {
            if let Some(op) = operand {
                collect_tables_from_expr(op, tables);
            }
            for case_when in conditions {
                collect_tables_from_expr(&case_when.condition, tables);
                collect_tables_from_expr(&case_when.result, tables);
            }
            if let Some(el) = else_result {
                collect_tables_from_expr(el, tables);
            }
        }
        Expr::Cast { expr: inner, .. } => {
            collect_tables_from_expr(inner, tables);
        }
        Expr::Exists { .. } => {}
        _ => {}
    }
}

/// 从 TableFactor 中提取 JOIN 表的名称（优先别名）
fn extract_join_table_name(relation: &TableFactor) -> Option<String> {
    match relation {
        TableFactor::Table { name, alias, .. } => {
            if let Some(alias) = alias {
                Some(alias.name.value.to_lowercase())
            } else {
                name.0.last().and_then(|part| {
                    part.as_ident().map(|id| id.value.to_lowercase())
                })
            }
        }
        TableFactor::Derived { alias, .. } => {
            alias.as_ref().map(|a| a.name.value.to_lowercase())
        }
        _ => None,
    }
}

// ============================================================
// 回退路径：完整 AST 修改 + to_string()
// ============================================================

/// 从已解析的 Query 生成 COUNT（回退路径，支持自定义表达式）
fn generate_count_full_from_query_with_expr(query: Query, count_expr: &str) -> Result<String, SqlError> {
    let count_query = build_count_query_with_expr(query, count_expr)?;
    Ok(count_query.to_string())
}

fn build_count_query_with_expr(mut query: Query, count_expr: &str) -> Result<Query, SqlError> {
    // 移除 ORDER BY
    query.order_by = None;

    // 移除 LIMIT / OFFSET
    query.limit_clause = None;

    // 移除 FETCH
    query.fetch = None;

    // 修改 SELECT body
    if let SetExpr::Select(ref mut select) = *query.body {
        // 移除不必要的 LEFT JOIN
        remove_unnecessary_joins(select);

        // 替换 projection 为 COUNT(count_expr)
        select.projection = vec![SelectItem::UnnamedExpr(Expr::Function(Function {
            name: ObjectName(vec![ObjectNamePart::Identifier(Ident::new("COUNT"))]),
            uses_odbc_syntax: false,
            parameters: FunctionArguments::None,
            args: FunctionArguments::List(FunctionArgumentList {
                duplicate_treatment: None,
                args: vec![FunctionArg::Unnamed(FunctionArgExpr::Expr(
                    Expr::Identifier(Ident::new(count_expr)),
                ))],
                clauses: vec![],
            }),
            filter: None,
            null_treatment: None,
            over: None,
            within_group: vec![],
        }))];

        // 如果没有 GROUP BY，移除 DISTINCT
        if matches!(&select.group_by, GroupByExpr::Expressions(exprs, _) if exprs.is_empty()) {
            select.distinct = None;
        }
    }

    Ok(query)
}
