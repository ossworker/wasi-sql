use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct EsQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aggs: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(rename = "_source", skip_serializing_if = "Option::is_none")]
    pub source: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<Value>,
}

/// 高级配置，通过 config JSON 驱动
#[derive(Debug, Deserialize, Default)]
pub struct EsAdvancedConfig {
    /// 需要作为 nested query 处理的路径前缀
    #[serde(default)]
    pub nested_paths: Vec<String>,

    /// script_score 脚本表达式
    #[serde(default)]
    pub script_score: Option<String>,

    /// geo_distance 查询配置
    #[serde(default)]
    pub geo_fields: Option<HashMap<String, GeoFieldConfig>>,

    /// 搜索高亮配置
    #[serde(default)]
    pub highlight: Option<HighlightConfig>,

    /// date_histogram 字段配置: field_name -> interval
    #[serde(default)]
    pub date_histogram_fields: Option<HashMap<String, String>>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct GeoFieldConfig {
    pub lat: f64,
    pub lon: f64,
    pub distance: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct HighlightConfig {
    pub fields: Vec<String>,
    #[serde(default)]
    pub pre_tags: Option<Vec<String>>,
    #[serde(default)]
    pub post_tags: Option<Vec<String>>,
}
