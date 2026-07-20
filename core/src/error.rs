use std::fmt;

#[derive(Debug)]
pub enum SqlError {
    ParseError(String),
    TransformError(String),
    UnsupportedSql(String),
    InvalidInput(String),
}

impl fmt::Display for SqlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SqlError::ParseError(msg) => write!(f, "SQL parse error: {}", msg),
            SqlError::TransformError(msg) => write!(f, "Transform error: {}", msg),
            SqlError::UnsupportedSql(msg) => write!(f, "Unsupported SQL: {}", msg),
            SqlError::InvalidInput(msg) => write!(f, "Invalid input: {}", msg),
        }
    }
}

impl std::error::Error for SqlError {}

impl From<sqlparser::parser::ParserError> for SqlError {
    fn from(err: sqlparser::parser::ParserError) -> Self {
        SqlError::ParseError(err.to_string())
    }
}
