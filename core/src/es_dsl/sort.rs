use serde_json::{json, Value as JsonValue};
use sqlparser::ast::*;

use crate::error::SqlError;

use super::query::expr_to_field_name;

/// 将 ORDER BY 转换为 ES sort 数组
pub fn convert_order_by_to_sort(order_by: &[OrderByExpr]) -> Result<Option<Vec<JsonValue>>, SqlError> {
    if order_by.is_empty() {
        return Ok(None);
    }

    let sorts: Vec<JsonValue> = order_by
        .iter()
        .map(|item| {
            let field = expr_to_field_name(&item.expr)?;
            let order = if item.options.asc.unwrap_or(true) {
                "asc"
            } else {
                "desc"
            };
            Ok(json!({ field: { "order": order } }))
        })
        .collect::<Result<_, SqlError>>()?;

    Ok(Some(sorts))
}
