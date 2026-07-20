use sqlparser::ast::Query;
use crate::error::SqlError;

/// SQL 转换规则 trait - 所有转换规则的扩展点
pub trait SqlTransform: Send + Sync {
    /// 对 Query AST 执行转换
    fn transform(&self, query: &mut Query) -> Result<(), SqlError>;
}

/// 转换管道，支持链式组合多个转换规则
pub struct TransformPipeline {
    rules: Vec<Box<dyn SqlTransform>>,
}

impl TransformPipeline {
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }

    pub fn add_rule(&mut self, rule: Box<dyn SqlTransform>) -> &mut Self {
        self.rules.push(rule);
        self
    }

    pub fn execute(&self, query: &mut Query) -> Result<(), SqlError> {
        for rule in &self.rules {
            rule.transform(query)?;
        }
        Ok(())
    }
}

impl Default for TransformPipeline {
    fn default() -> Self {
        Self::new()
    }
}
