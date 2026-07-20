mod bindings {
    wit_bindgen::generate!({
        path: "../wit",
        world: "sql-transformer",
    });
}

struct Component;

impl bindings::Guest for Component {
    fn generate_count(sql: String, pk: String) -> Result<String, String> {
        let pk_opt = if pk.is_empty() { None } else { Some(pk.as_str()) };
        wasi_sql_core::count::generate_count_with_pk(&sql, pk_opt)
            .map_err(|e| e.to_string())
    }

    fn generate_pagination(sql: String, page: u32, page_size: u32, sort: String) -> Result<String, String> {
        let sort_opt = if sort.is_empty() { None } else { Some(sort.as_str()) };
        wasi_sql_core::pagination::generate_page(&sql, page, page_size, sort_opt)
            .map_err(|e| e.to_string())
    }

    fn generate_pagination_sorted(sql: String, page: u32, page_size: u32, sort_json: String, strategy: String) -> Result<String, String> {
        use wasi_sql_core::pagination::{SortField, SortOrder, SortMergeStrategy};

        let sort_fields: Vec<SortField> = serde_json::from_str::<Vec<serde_json::Value>>(&sort_json)
            .map_err(|e| format!("Invalid sort JSON: {}", e))?
            .into_iter()
            .map(|v| SortField {
                field: v["field"].as_str().unwrap_or_default().to_string(),
                order: match v["order"].as_str().unwrap_or("asc").to_lowercase().as_str() {
                    "desc" => SortOrder::Desc,
                    _ => SortOrder::Asc,
                },
            })
            .collect();

        let strat = match strategy.to_lowercase().as_str() {
            "append" => SortMergeStrategy::Append,
            "prepend" => SortMergeStrategy::Prepend,
            "smartmerge" | "smart_merge" => SortMergeStrategy::SmartMerge,
            _ => SortMergeStrategy::Replace,
        };

        wasi_sql_core::pagination::generate_pagination_with_sort(&sql, page, page_size, &sort_fields, strat)
            .map_err(|e| e.to_string())
    }

    fn to_es_dsl(sql: String, config: String) -> Result<String, String> {
        wasi_sql_core::es_dsl::to_es_dsl(&sql, &config)
            .map_err(|e| e.to_string())
    }
}

bindings::export!(Component with_types_in bindings);
