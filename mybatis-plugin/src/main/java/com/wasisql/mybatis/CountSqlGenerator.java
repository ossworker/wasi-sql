package com.wasisql.mybatis;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * COUNT SQL 生成服务。
 *
 * <p>将原始 SQL 转换为 COUNT 查询，用于分页场景的总数统计。
 * 底层通过 WASM 实例池获取实例执行 SQL 解析和转换。
 *
 * <p>示例:
 * <pre>{@code
 * CountSqlGenerator generator = new CountSqlGenerator(pool);
 * String countSql = generator.generateCountSql("SELECT id, name FROM users WHERE age > 18");
 * // 结果: SELECT COUNT(*) FROM users WHERE age > 18
 * }</pre>
 */
public class CountSqlGenerator {

    private static final Logger log = LoggerFactory.getLogger(CountSqlGenerator.class);

    private final WasmInstancePool pool;

    /**
     * 创建 COUNT SQL 生成器。
     *
     * @param pool WASM 实例池
     */
    public CountSqlGenerator(WasmInstancePool pool) {
        if (pool == null) {
            throw new IllegalArgumentException("WasmInstancePool must not be null");
        }
        this.pool = pool;
    }

    /**
     * 将原始 SQL 转换为 COUNT 查询。
     *
     * <p>智能移除 ORDER BY、LIMIT 等子句，保留 WHERE 条件，
     * 将 SELECT 列表替换为 COUNT(*)。
     *
     * @param originalSql 原始 SELECT SQL 语句
     * @return 对应的 COUNT SQL
     * @throws WasmException  如果 SQL 解析或转换失败
     * @throws IllegalArgumentException 如果输入为 null 或空
     */
    public String generateCountSql(String originalSql) {
        if (originalSql == null || originalSql.isBlank()) {
            throw new IllegalArgumentException("SQL must not be null or blank");
        }

        log.debug("Generating COUNT SQL for: {}", truncateForLog(originalSql));

        try {
            String countSql = pool.execute(engine -> engine.generateCount(originalSql));
            log.debug("Generated COUNT SQL: {}", truncateForLog(countSql));
            return countSql;
        } catch (WasmException e) {
            throw e;
        } catch (Exception e) {
            throw new WasmException("Failed to generate COUNT SQL: " + e.getMessage(), e);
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
