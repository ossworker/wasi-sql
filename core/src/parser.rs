use sqlparser::ast::Statement;
use sqlparser::dialect::MySqlDialect;
use sqlparser::parser::Parser;

use crate::error::SqlError;

/// 解析 SQL 语句（MySQL 方言）
pub fn parse_sql(sql: &str) -> Result<Vec<Statement>, SqlError> {
    let dialect = MySqlDialect {};
    let statements = Parser::parse_sql(&dialect, sql)?;
    Ok(statements)
}

/// 解析单条 SQL 语句
pub fn parse_single_statement(sql: &str) -> Result<Statement, SqlError> {
    let mut statements = parse_sql(sql)?;
    if statements.len() != 1 {
        return Err(SqlError::InvalidInput(format!(
            "Expected exactly one statement, got {}",
            statements.len()
        )));
    }
    Ok(statements.remove(0))
}
