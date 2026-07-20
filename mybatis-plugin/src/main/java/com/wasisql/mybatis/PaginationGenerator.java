package com.wasisql.mybatis;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * 分页 SQL 生成服务。
 *
 * <p>将原始 SQL 添加分页子句（LIMIT/OFFSET），适配不同数据库方言。
 * 底层通过 WASM 实例池获取实例执行 SQL 解析和转换。
 *
 * <p>示例:
 * <pre>{@code
 * PaginationGenerator generator = new PaginationGenerator(pool);
 * String pagedSql = generator.generatePaginationSql(
 *     "SELECT id, name FROM users WHERE age > 18 ORDER BY id", 2, 10);
 * // 结果: SELECT id, name FROM users WHERE age > 18 ORDER BY id LIMIT 10 OFFSET 10
 * }</pre>
 */
public class PaginationGenerator {

    private static final Logger log = LoggerFactory.getLogger(PaginationGenerator.class);

    private final WasmInstancePool pool;

    /**
     * 创建分页 SQL 生成器。
     *
     * @param pool WASM 实例池
     */
    public PaginationGenerator(WasmInstancePool pool) {
        if (pool == null) {
            throw new IllegalArgumentException("WasmInstancePool must not be null");
        }
        this.pool = pool;
    }

    /**
     * 生成分页 SQL。
     *
     * @param originalSql 原始 SELECT SQL 语句
     * @param page        页码（从 1 开始）
     * @param pageSize    每页记录数
     * @return 带有分页子句的 SQL
     * @throws WasmException  如果 SQL 解析或转换失败
     * @throws IllegalArgumentException 如果参数无效
     */
    public String generatePaginationSql(String originalSql, int page, int pageSize) {
        if (originalSql == null || originalSql.isBlank()) {
            throw new IllegalArgumentException("SQL must not be null or blank");
        }
        if (page < 1) {
            throw new IllegalArgumentException("Page must be >= 1, got: " + page);
        }
        if (pageSize < 1) {
            throw new IllegalArgumentException("Page size must be >= 1, got: " + pageSize);
        }

        log.debug("Generating pagination SQL: page={}, pageSize={}, sql={}",
                page, pageSize, truncateForLog(originalSql));

        try {
            String paginatedSql = pool.execute(engine -> engine.generatePagination(originalSql, page, pageSize));
            log.debug("Generated pagination SQL: {}", truncateForLog(paginatedSql));
            return paginatedSql;
        } catch (WasmException e) {
            throw e;
        } catch (Exception e) {
            throw new WasmException("Failed to generate pagination SQL: " + e.getMessage(), e);
        }
    }

    /**
     * 截断过长的 SQL 用于日志输出。
     */
    private String truncateForLog(String sql) {
        if (sql.length() <= 200) {
            return sql;
        }
        return sql.substring(0, 200) + "...[truncated]";
    }
}
