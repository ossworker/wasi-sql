use std::collections::HashMap;

use serde_json::{json, Value as JsonValue};
use sqlparser::ast::*;

use crate::error::SqlError;

use super::query::expr_to_field_name;

/// 将 GROUP BY + SELECT 聚合函数转换为 ES aggregations
pub fn convert_group_by_to_aggs(
    group_by: &[Expr],
    projection: &[SelectItem],
) -> Result<Option<JsonValue>, SqlError> {
    convert_group_by_to_aggs_with_config(group_by, projection, None)
}

/// 带配置的聚合转换，支持 date_histogram
pub fn convert_group_by_to_aggs_with_config(
    group_by: &[Expr],
    projection: &[SelectItem],
    date_histogram_fields: Option<&HashMap<String, String>>,
) -> Result<Option<JsonValue>, SqlError> {
    if group_by.is_empty() {
        // 检查 projection 中是否有聚合函数（无 GROUP BY 的情况）
        return convert_projection_aggs(projection);
    }

    // 提取 projection 中的聚合函数
    let metric_aggs = extract_metric_aggs(projection)?;

    // 构建嵌套的 terms/date_histogram aggregation
    build_nested_terms_aggs(group_by, &metric_aggs, 0, date_histogram_fields)
}

/// 没有 GROUP BY 时，检查 SELECT 中是否有聚合函数
fn convert_projection_aggs(projection: &[SelectItem]) -> Result<Option<JsonValue>, SqlError> {
    let metric_aggs = extract_metric_aggs(projection)?;
    if metric_aggs.is_empty() {
        return Ok(None);
    }

    let mut aggs_map = serde_json::Map::new();
    for (name, agg_body) in &metric_aggs {
        aggs_map.insert(name.clone(), agg_body.clone());
    }

    Ok(Some(JsonValue::Object(aggs_map)))
}

/// 递归构建嵌套的 terms aggregation（支持 date_histogram）
fn build_nested_terms_aggs(
    group_by: &[Expr],
    metric_aggs: &[(String, JsonValue)],
    depth: usize,
    date_histogram_fields: Option<&HashMap<String, String>>,
) -> Result<Option<JsonValue>, SqlError> {
    if depth >= group_by.len() {
        return Ok(None);
    }

    let field = expr_to_field_name(&group_by[depth])?;
    let agg_name = format!("agg_{}", field.replace('.', "_"));

    // 检查是否配置了 date_histogram
    let mut terms_agg = if let Some(dh_fields) = date_histogram_fields {
        if let Some(interval) = dh_fields.get(&field) {
            json!({
                "date_histogram": { "field": &field, "calendar_interval": interval }
            })
        } else {
            json!({
                "terms": { "field": &field }
            })
        }
    } else {
        json!({
            "terms": { "field": &field }
        })
    };

    // 如果还有更深层的 group by 字段，递归构建子 agg
    if depth + 1 < group_by.len() {
        if let Some(sub_aggs) =
            build_nested_terms_aggs(group_by, metric_aggs, depth + 1, date_histogram_fields)?
        {
            terms_agg
                .as_object_mut()
                .unwrap()
                .insert("aggs".to_string(), sub_aggs);
        }
    } else {
        // 最内层：附加 metric aggregations
        if !metric_aggs.is_empty() {
            let mut inner_aggs = serde_json::Map::new();
            for (name, agg_body) in metric_aggs {
                inner_aggs.insert(name.clone(), agg_body.clone());
            }
            terms_agg
                .as_object_mut()
                .unwrap()
                .insert("aggs".to_string(), JsonValue::Object(inner_aggs));
        }
    }

    let mut result = serde_json::Map::new();
    result.insert(agg_name, terms_agg);
    Ok(Some(JsonValue::Object(result)))
}

/// 从 projection 中提取聚合函数，返回 (agg_name, agg_body) 列表
fn extract_metric_aggs(projection: &[SelectItem]) -> Result<Vec<(String, JsonValue)>, SqlError> {
    let mut aggs = Vec::new();

    for item in projection {
        match item {
            SelectItem::UnnamedExpr(expr) => {
                if let Some(agg) = try_extract_agg_from_expr(expr)? {
                    aggs.push(agg);
                }
            }
            SelectItem::ExprWithAlias { expr, alias } => {
                if let Some((_, body)) = try_extract_agg_from_expr(expr)? {
                    aggs.push((alias.value.clone(), body));
                }
            }
            _ => {}
        }
    }

    Ok(aggs)
}

/// 尝试从单个表达式中提取聚合函数信息
fn try_extract_agg_from_expr(
    expr: &Expr,
) -> Result<Option<(String, JsonValue)>, SqlError> {
    match expr {
        Expr::Function(func) => {
            let func_name = func
                .name
                .0
                .iter()
                .filter_map(|part| match part {
                    ObjectNamePart::Identifier(ident) => Some(ident.value.to_uppercase()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(".");

            match func_name.as_str() {
                "COUNT" => {
                    // 检查是否为 COUNT(DISTINCT field) → cardinality
                    if is_distinct_function(func) {
                        let (field, _) = extract_function_field(func)?;
                        let agg_name = format!("cardinality_{}", field.replace('.', "_"));
                        let body = json!({ "cardinality": { "field": field } });
                        return Ok(Some((agg_name, body)));
                    }
                    let (field, is_wildcard) = extract_function_field(func)?;
                    if is_wildcard {
                        // COUNT(*) → value_count on _index or use special _count
                        let agg_name = "count_all".to_string();
                        let body = json!({ "value_count": { "field": "_index" } });
                        Ok(Some((agg_name, body)))
                    } else {
                        let agg_name = format!("count_{}", field.replace('.', "_"));
                        let body = json!({ "value_count": { "field": field } });
                        Ok(Some((agg_name, body)))
                    }
                }
                "SUM" => {
                    let (field, _) = extract_function_field(func)?;
                    let agg_name = format!("sum_{}", field.replace('.', "_"));
                    let body = json!({ "sum": { "field": field } });
                    Ok(Some((agg_name, body)))
                }
                "AVG" => {
                    let (field, _) = extract_function_field(func)?;
                    let agg_name = format!("avg_{}", field.replace('.', "_"));
                    let body = json!({ "avg": { "field": field } });
                    Ok(Some((agg_name, body)))
                }
                "MAX" => {
                    let (field, _) = extract_function_field(func)?;
                    let agg_name = format!("max_{}", field.replace('.', "_"));
                    let body = json!({ "max": { "field": field } });
                    Ok(Some((agg_name, body)))
                }
                "MIN" => {
                    let (field, _) = extract_function_field(func)?;
                    let agg_name = format!("min_{}", field.replace('.', "_"));
                    let body = json!({ "min": { "field": field } });
                    Ok(Some((agg_name, body)))
                }
                "PERCENTILES" => {
                    let (field, _) = extract_function_field(func)?;
                    let agg_name = format!("percentiles_{}", field.replace('.', "_"));
                    let body = json!({ "percentiles": { "field": field } });
                    Ok(Some((agg_name, body)))
                }
                _ => Ok(None), // 非聚合函数，忽略
            }
        }
        _ => Ok(None),
    }
}

/// 检查函数是否使用了 DISTINCT 修饰符
fn is_distinct_function(func: &Function) -> bool {
    match &func.args {
        FunctionArguments::List(arg_list) => {
            matches!(arg_list.duplicate_treatment, Some(DuplicateTreatment::Distinct))
        }
        _ => false,
    }
}

/// 从函数参数中提取字段名，返回 (field_name, is_wildcard)
fn extract_function_field(func: &Function) -> Result<(String, bool), SqlError> {
    match &func.args {
        FunctionArguments::List(arg_list) => {
            if arg_list.args.is_empty() {
                return Ok(("*".to_string(), true));
            }
            match &arg_list.args[0] {
                FunctionArg::Unnamed(arg_expr) => match arg_expr {
                    FunctionArgExpr::Wildcard => Ok(("*".to_string(), true)),
                    FunctionArgExpr::Expr(expr) => {
                        let field = expr_to_field_name(expr)?;
                        Ok((field, false))
                    }
                    FunctionArgExpr::QualifiedWildcard(_) => Ok(("*".to_string(), true)),
                    FunctionArgExpr::WildcardWithOptions(_) => Ok(("*".to_string(), true)),
                },
                _ => Err(SqlError::TransformError(
                    "Named function arguments not supported in aggregations".to_string(),
                )),
            }
        }
        FunctionArguments::None => Ok(("*".to_string(), true)),
        FunctionArguments::Subquery(_) => Err(SqlError::UnsupportedSql(
            "Subquery in aggregate function not supported".to_string(),
        )),
    }
}
