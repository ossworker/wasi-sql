use std::collections::HashSet;

use sqlparser::ast::*;

/// 移除 COUNT 查询中不必要的 LEFT JOIN
/// 规则：
/// 1. 如果 WHERE 条件中引用了 LEFT JOIN 表的列 → 不可移除
/// 2. 如果 ON 条件中有对 LEFT JOIN 表的额外过滤（非纯 join 条件） → 不可移除
/// 3. 两者都没有 → 可以安全移除
pub fn remove_unnecessary_joins(select: &mut Select) {
    // 1. 收集 WHERE 中引用的所有表别名/表名
    let referenced_tables = match &select.selection {
        Some(expr) => collect_referenced_tables(expr),
        None => HashSet::new(),
    };

    // 2. 遍历 FROM 子句中的 JOINs，对于 LEFT JOIN 检查是否可移除
    for table_with_joins in &mut select.from {
        table_with_joins.joins.retain(|join| {
            match &join.join_operator {
                JoinOperator::Left(_)
                | JoinOperator::LeftOuter(_)
                | JoinOperator::LeftSemi(_)
                | JoinOperator::LeftAnti(_) => {
                    // 提取 JOIN 表的名称（别名或表名）
                    let join_table = extract_table_name(&join.relation);
                    match join_table {
                        Some(ref name) => {
                            // WHERE 引用了该表 → 保留
                            if referenced_tables.contains(name) {
                                return true;
                            }
                            // ON 有额外过滤 → 保留
                            if check_on_has_extra_filter(&join.join_operator, name) {
                                return true;
                            }
                            // 可以移除
                            false
                        }
                        None => true, // 保守策略：无法确定时保留
                    }
                }
                _ => true, // 保留 INNER JOIN、CROSS JOIN 等
            }
        });
    }
}

/// 判断指定表是否可以从 LEFT JOIN 中安全移除
/// 综合检查 WHERE 和 ON 条件
pub fn is_left_join_removable(join: &Join, where_referenced_tables: &HashSet<String>) -> bool {
    match &join.join_operator {
        JoinOperator::Left(_)
        | JoinOperator::LeftOuter(_)
        | JoinOperator::LeftSemi(_)
        | JoinOperator::LeftAnti(_) => {
            let join_table = extract_table_name(&join.relation);
            match join_table {
                Some(ref name) => {
                    // WHERE 引用了该表 → 不可移除
                    if where_referenced_tables.contains(name) {
                        return false;
                    }
                    // ON 有额外过滤 → 不可移除
                    if check_on_has_extra_filter(&join.join_operator, name) {
                        return false;
                    }
                    true
                }
                None => false, // 保守策略：无法确定时不移除
            }
        }
        _ => false, // 非 LEFT JOIN 不处理
    }
}

/// 检查 ON 条件中是否有对目标表的额外过滤条件
/// 纯 join 条件: a.id = b.fk_id（两边分别引用不同表的字段）
/// 额外过滤: b.status = 'active'（单侧引用目标表 + 字面值/常量比较）
pub fn check_on_has_extra_filter(join_op: &JoinOperator, target_table: &str) -> bool {
    let constraint = match join_op {
        JoinOperator::Left(c)
        | JoinOperator::LeftOuter(c)
        | JoinOperator::LeftSemi(c)
        | JoinOperator::LeftAnti(c) => c,
        _ => return false,
    };

    match constraint {
        JoinConstraint::On(expr) => {
            let conditions = split_and_conditions(expr);
            for cond in &conditions {
                if is_single_table_filter(cond, target_table) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

/// 将表达式按 AND 拆分为多个条件
fn split_and_conditions(expr: &Expr) -> Vec<&Expr> {
    let mut result = Vec::new();
    split_and_recursive(expr, &mut result);
    result
}

fn split_and_recursive<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    match expr {
        Expr::BinaryOp { left, op: BinaryOperator::And, right } => {
            split_and_recursive(left, out);
            split_and_recursive(right, out);
        }
        Expr::Nested(inner) => {
            split_and_recursive(inner, out);
        }
        _ => {
            out.push(expr);
        }
    }
}

/// 判断一个条件表达式是否是对目标表的单表过滤
/// 例如: b.status = 'active'、b.type IN ('vip')、b.flag IS NOT NULL
/// 规则：条件引用了 target_table 的字段，但另一侧没有引用其他表的字段（是字面值/常量）
fn is_single_table_filter(expr: &Expr, target_table: &str) -> bool {
    match expr {
        // 二元比较: b.col = 'value', b.col > 100 等
        Expr::BinaryOp { left, right, op } => {
            // 排除 AND/OR，这些是逻辑连接符不是过滤条件
            if matches!(op, BinaryOperator::And | BinaryOperator::Or) {
                return false;
            }
            let left_tables = collect_referenced_tables(left);
            let right_tables = collect_referenced_tables(right);

            // 条件引用了目标表
            let refs_target = left_tables.contains(&target_table.to_lowercase())
                || right_tables.contains(&target_table.to_lowercase());

            if !refs_target {
                return false;
            }

            // 另一侧是字面值（无表引用）或只引用目标表自身
            // 如果两侧都有表引用且至少一侧引用了非目标表，则是纯 join 条件
            let all_tables: HashSet<String> = left_tables.union(&right_tables).cloned().collect();
            let non_target_refs: Vec<&String> = all_tables.iter()
                .filter(|t| t.as_str() != target_table.to_lowercase())
                .collect();

            // 如果没有引用其他表（只有目标表 + 字面值），则为额外过滤
            non_target_refs.is_empty()
        }
        // IN 列表: b.type IN ('vip', 'premium')
        Expr::InList { expr: inner, .. } => {
            let tables = collect_referenced_tables(inner);
            tables.contains(&target_table.to_lowercase()) && tables.len() <= 1
        }
        // IS NULL / IS NOT NULL: b.deleted_at IS NULL
        Expr::IsNull(inner) | Expr::IsNotNull(inner) => {
            let tables = collect_referenced_tables(inner);
            tables.contains(&target_table.to_lowercase())
        }
        // BETWEEN: b.age BETWEEN 18 AND 30
        Expr::Between { expr: inner, .. } => {
            let tables = collect_referenced_tables(inner);
            tables.contains(&target_table.to_lowercase()) && tables.len() <= 1
        }
        // LIKE: b.name LIKE '%test%'
        Expr::Like { expr: inner, .. } | Expr::ILike { expr: inner, .. } => {
            let tables = collect_referenced_tables(inner);
            tables.contains(&target_table.to_lowercase()) && tables.len() <= 1
        }
        _ => false,
    }
}

/// 从表达式中收集所有被引用的表别名/表名
/// 通过递归遍历 WHERE 表达式，提取 CompoundIdentifier 中的第一个标识符（表前缀）
fn collect_referenced_tables(expr: &Expr) -> HashSet<String> {
    let mut tables = HashSet::new();
    collect_tables_from_expr(expr, &mut tables);
    tables
}

fn collect_tables_from_expr(expr: &Expr, tables: &mut HashSet<String>) {
    match expr {
        // table.column 形式
        Expr::CompoundIdentifier(parts) => {
            if parts.len() >= 2 {
                tables.insert(parts[0].value.to_lowercase());
            }
        }
        // 二元运算符：a AND b, a = b, etc.
        Expr::BinaryOp { left, right, .. } => {
            collect_tables_from_expr(left, tables);
            collect_tables_from_expr(right, tables);
        }
        // 一元运算符：NOT x
        Expr::UnaryOp { expr: inner, .. } => {
            collect_tables_from_expr(inner, tables);
        }
        // IS NULL / IS NOT NULL
        Expr::IsNull(inner) | Expr::IsNotNull(inner) => {
            collect_tables_from_expr(inner, tables);
        }
        // IS TRUE / IS FALSE 等
        Expr::IsTrue(inner)
        | Expr::IsFalse(inner)
        | Expr::IsNotTrue(inner)
        | Expr::IsNotFalse(inner) => {
            collect_tables_from_expr(inner, tables);
        }
        // IN (list)
        Expr::InList { expr: inner, list, .. } => {
            collect_tables_from_expr(inner, tables);
            for item in list {
                collect_tables_from_expr(item, tables);
            }
        }
        // IN (subquery)
        Expr::InSubquery { expr: inner, .. } => {
            collect_tables_from_expr(inner, tables);
        }
        // BETWEEN
        Expr::Between { expr: inner, low, high, .. } => {
            collect_tables_from_expr(inner, tables);
            collect_tables_from_expr(low, tables);
            collect_tables_from_expr(high, tables);
        }
        // LIKE / ILIKE
        Expr::Like { expr: inner, pattern, .. } | Expr::ILike { expr: inner, pattern, .. } => {
            collect_tables_from_expr(inner, tables);
            collect_tables_from_expr(pattern, tables);
        }
        // 嵌套表达式
        Expr::Nested(inner) => {
            collect_tables_from_expr(inner, tables);
        }
        // 函数调用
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
        // CASE WHEN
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
        // CAST
        Expr::Cast { expr: inner, .. } => {
            collect_tables_from_expr(inner, tables);
        }
        // EXISTS
        Expr::Exists { .. } => {
            // 子查询中的引用不影响外层 JOIN 决策
        }
        // 其他类型暂不处理，保守策略
        _ => {}
    }
}

/// 从 TableFactor 中提取表名（优先返回别名，否则返回表名本身）
fn extract_table_name(relation: &TableFactor) -> Option<String> {
    match relation {
        TableFactor::Table { name, alias, .. } => {
            // 优先使用别名
            if let Some(alias) = alias {
                Some(alias.name.value.to_lowercase())
            } else {
                // 使用表名的最后一个部分（去掉 schema 前缀）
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
