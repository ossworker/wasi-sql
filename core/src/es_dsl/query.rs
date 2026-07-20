use serde_json::{json, Value as JsonValue};
use sqlparser::ast::*;

use crate::error::SqlError;

/// 将 WHERE 表达式转换为 ES query DSL
pub fn convert_where_to_query(expr: &Expr) -> Result<JsonValue, SqlError> {
    convert_where_to_query_inner(expr, &[])
}

/// 将 WHERE 表达式转换为 ES query DSL，支持 nested query 自动检测
pub fn convert_where_to_query_with_nested(
    expr: &Expr,
    nested_paths: &[String],
) -> Result<JsonValue, SqlError> {
    convert_where_to_query_inner(expr, nested_paths)
}

/// 内部实现：将 WHERE 表达式转换为 ES query DSL
fn convert_where_to_query_inner(expr: &Expr, nested_paths: &[String]) -> Result<JsonValue, SqlError> {
    match expr {
        Expr::BinaryOp { left, op, right } => match op {
            BinaryOperator::And => {
                let left_q = convert_where_to_query_inner(left, nested_paths)?;
                let right_q = convert_where_to_query_inner(right, nested_paths)?;
                Ok(json!({ "bool": { "must": [left_q, right_q] } }))
            }
            BinaryOperator::Or => {
                let left_q = convert_where_to_query_inner(left, nested_paths)?;
                let right_q = convert_where_to_query_inner(right, nested_paths)?;
                Ok(json!({ "bool": { "should": [left_q, right_q] } }))
            }
            BinaryOperator::Eq => {
                let field = expr_to_field_name(left)?;
                let value = expr_to_json_value(right)?;
                let q = json!({ "term": { &field: value } });
                Ok(wrap_nested_if_needed(&field, q, nested_paths))
            }
            BinaryOperator::NotEq => {
                let field = expr_to_field_name(left)?;
                let value = expr_to_json_value(right)?;
                let q = json!({ "bool": { "must_not": [{ "term": { &field: value } }] } });
                Ok(wrap_nested_if_needed(&field, q, nested_paths))
            }
            BinaryOperator::Gt => {
                let field = expr_to_field_name(left)?;
                let value = expr_to_json_value(right)?;
                let q = json!({ "range": { &field: { "gt": value } } });
                Ok(wrap_nested_if_needed(&field, q, nested_paths))
            }
            BinaryOperator::GtEq => {
                let field = expr_to_field_name(left)?;
                let value = expr_to_json_value(right)?;
                let q = json!({ "range": { &field: { "gte": value } } });
                Ok(wrap_nested_if_needed(&field, q, nested_paths))
            }
            BinaryOperator::Lt => {
                let field = expr_to_field_name(left)?;
                let value = expr_to_json_value(right)?;
                let q = json!({ "range": { &field: { "lt": value } } });
                Ok(wrap_nested_if_needed(&field, q, nested_paths))
            }
            BinaryOperator::LtEq => {
                let field = expr_to_field_name(left)?;
                let value = expr_to_json_value(right)?;
                let q = json!({ "range": { &field: { "lte": value } } });
                Ok(wrap_nested_if_needed(&field, q, nested_paths))
            }
            _ => Err(SqlError::UnsupportedSql(format!(
                "Unsupported binary operator: {:?}",
                op
            ))),
        },
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            let field = expr_to_field_name(expr)?;
            let values: Vec<JsonValue> = list
                .iter()
                .map(|e| expr_to_json_value(e))
                .collect::<Result<_, _>>()?;
            let q = if *negated {
                json!({ "bool": { "must_not": [{ "terms": { &field: values } }] } })
            } else {
                json!({ "terms": { &field: values } })
            };
            Ok(wrap_nested_if_needed(&field, q, nested_paths))
        }
        Expr::Between {
            expr,
            negated,
            low,
            high,
        } => {
            let field = expr_to_field_name(expr)?;
            let low_val = expr_to_json_value(low)?;
            let high_val = expr_to_json_value(high)?;
            let range = json!({ "range": { &field: { "gte": low_val, "lte": high_val } } });
            let q = if *negated {
                json!({ "bool": { "must_not": [range] } })
            } else {
                range
            };
            Ok(wrap_nested_if_needed(&field, q, nested_paths))
        }
        Expr::IsNull(inner) => {
            let field = expr_to_field_name(inner)?;
            let q = json!({ "bool": { "must_not": [{ "exists": { "field": &field } }] } });
            Ok(wrap_nested_if_needed(&field, q, nested_paths))
        }
        Expr::IsNotNull(inner) => {
            let field = expr_to_field_name(inner)?;
            let q = json!({ "exists": { "field": &field } });
            Ok(wrap_nested_if_needed(&field, q, nested_paths))
        }
        Expr::Like {
            negated,
            expr,
            pattern,
            ..
        } => {
            let field = expr_to_field_name(expr)?;
            let pattern_str = expr_to_string_value(pattern)?;
            // 将 SQL LIKE 的 % 转为 ES 的 *, _ 转为 ?
            let es_pattern = pattern_str.replace('%', "*").replace('_', "?");
            let wildcard = json!({ "wildcard": { &field: { "value": es_pattern } } });
            let q = if *negated {
                json!({ "bool": { "must_not": [wildcard] } })
            } else {
                wildcard
            };
            Ok(wrap_nested_if_needed(&field, q, nested_paths))
        }
        Expr::UnaryOp {
            op: UnaryOperator::Not,
            expr,
        } => {
            let inner = convert_where_to_query_inner(expr, nested_paths)?;
            Ok(json!({ "bool": { "must_not": [inner] } }))
        }
        Expr::Nested(inner) => convert_where_to_query_inner(inner, nested_paths),
        _ => Err(SqlError::UnsupportedSql(format!(
            "Unsupported expression: {:?}",
            expr
        ))),
    }
}

/// 检查字段是否属于 nested 路径，如果是则包装为 nested query
fn wrap_nested_if_needed(field: &str, query: JsonValue, nested_paths: &[String]) -> JsonValue {
    if nested_paths.is_empty() {
        return query;
    }
    // 字段包含 `.` 时检查前缀是否为 nested path
    if let Some(dot_pos) = field.find('.') {
        let prefix = &field[..dot_pos];
        if nested_paths.iter().any(|p| p == prefix) {
            return json!({
                "nested": {
                    "path": prefix,
                    "query": query
                }
            });
        }
    }
    query
}

/// 从表达式中提取字段名
pub fn expr_to_field_name(expr: &Expr) -> Result<String, SqlError> {
    match expr {
        Expr::Identifier(ident) => Ok(ident.value.clone()),
        Expr::CompoundIdentifier(idents) => {
            let parts: Vec<&str> = idents.iter().map(|i| i.value.as_str()).collect();
            Ok(parts.join("."))
        }
        _ => Err(SqlError::TransformError(format!(
            "Cannot extract field name from expression: {:?}",
            expr
        ))),
    }
}

/// 将 SQL AST 表达式转换为 serde_json::Value
pub fn expr_to_json_value(expr: &Expr) -> Result<JsonValue, SqlError> {
    match expr {
        Expr::Value(value_with_span) => sql_value_to_json(&value_with_span.value),
        Expr::UnaryOp {
            op: UnaryOperator::Minus,
            expr,
        } => {
            // 处理负数
            let inner = expr_to_json_value(expr)?;
            match inner {
                JsonValue::Number(n) => {
                    if let Some(i) = n.as_i64() {
                        Ok(json!(-i))
                    } else if let Some(f) = n.as_f64() {
                        Ok(json!(-f))
                    } else {
                        Err(SqlError::TransformError(
                            "Cannot negate number".to_string(),
                        ))
                    }
                }
                _ => Err(SqlError::TransformError(
                    "Unary minus on non-number".to_string(),
                )),
            }
        }
        Expr::Identifier(ident) => Ok(JsonValue::String(ident.value.clone())),
        _ => Err(SqlError::TransformError(format!(
            "Cannot convert expression to value: {:?}",
            expr
        ))),
    }
}

/// 从表达式中提取字符串值（用于 LIKE pattern）
pub fn expr_to_string_value(expr: &Expr) -> Result<String, SqlError> {
    match expr {
        Expr::Value(value_with_span) => match &value_with_span.value {
            Value::SingleQuotedString(s) => Ok(s.clone()),
            Value::DoubleQuotedString(s) => Ok(s.clone()),
            other => Err(SqlError::TransformError(format!(
                "Expected string value, got: {:?}",
                other
            ))),
        },
        _ => Err(SqlError::TransformError(format!(
            "Expected string literal, got: {:?}",
            expr
        ))),
    }
}

/// 将 SQL Value 转换为 JSON Value
fn sql_value_to_json(value: &Value) -> Result<JsonValue, SqlError> {
    match value {
        Value::Number(n, _) => {
            // 尝试解析为整数，否则解析为浮点数
            if let Ok(i) = n.parse::<i64>() {
                Ok(json!(i))
            } else if let Ok(f) = n.parse::<f64>() {
                Ok(json!(f))
            } else {
                Err(SqlError::TransformError(format!(
                    "Cannot parse number: {}",
                    n
                )))
            }
        }
        Value::SingleQuotedString(s) => Ok(JsonValue::String(s.clone())),
        Value::DoubleQuotedString(s) => Ok(JsonValue::String(s.clone())),
        Value::Boolean(b) => Ok(json!(*b)),
        Value::Null => Ok(JsonValue::Null),
        _ => Err(SqlError::TransformError(format!(
            "Unsupported SQL value type: {:?}",
            value
        ))),
    }
}
