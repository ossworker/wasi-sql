package com.wasisql.mybatis;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Elasticsearch DSL 生成服务。
 *
 * <p>将 SQL 查询转换为 Elasticsearch 的 Query DSL (JSON 格式)。
 * 支持 WHERE 条件、ORDER BY、GROUP BY (聚合)、LIMIT 等转换。
 * 底层通过 WASM 实例池获取实例执行 SQL 解析和转换。
 *
 * <p>示例:
 * <pre>{@code
 * EsDslGenerator generator = new EsDslGenerator(pool);
 * String config = "{\"index\": \"users\", \"type\": \"_doc\"}";
 * String dsl = generator.toEsDsl(
 *     "SELECT name, age FROM users WHERE age > 18 ORDER BY age DESC LIMIT 10",
 *     config);
 * // 结果: {"query":{"range":{"age":{"gt":18}}},"sort":[{"age":"desc"}],"size":10}
 * }</pre>
 */
public class EsDslGenerator {

    private static final Logger log = LoggerFactory.getLogger(EsDslGenerator.class);

    private static final String DEFAULT_CONFIG = "{}";

    private final WasmInstancePool pool;

    /**
     * 创建 ES DSL 生成器。
     *
     * @param pool WASM 实例池
     */
    public EsDslGenerator(WasmInstancePool pool) {
        if (pool == null) {
            throw new IllegalArgumentException("WasmInstancePool must not be null");
        }
        this.pool = pool;
    }

    /**
     * 将 SQL 转换为 Elasticsearch DSL。
     *
     * @param sql    SQL 查询语句
     * @param config JSON 格式配置（如索引映射、字段类型等），可为空字符串或 "{}"
     * @return Elasticsearch Query DSL (JSON 格式)
     * @throws WasmException  如果转换失败
     * @throws IllegalArgumentException 如果 SQL 为 null 或空
     */
    public String toEsDsl(String sql, String config) {
        if (sql == null || sql.isBlank()) {
            throw new IllegalArgumentException("SQL must not be null or blank");
        }
        if (config == null) {
            config = DEFAULT_CONFIG;
        }

        log.debug("Converting SQL to ES DSL: sql={}, config={}",
                truncateForLog(sql), truncateForLog(config));

        try {
            final String finalConfig = config;
            String dsl = pool.execute(engine -> engine.toEsDsl(sql, finalConfig));
            log.debug("Generated ES DSL: {}", truncateForLog(dsl));
            return dsl;
        } catch (WasmException e) {
            throw e;
        } catch (Exception e) {
            throw new WasmException("Failed to convert SQL to ES DSL: " + e.getMessage(), e);
        }
    }

    /**
     * 将 SQL 转换为 Elasticsearch DSL（使用默认配置）。
     *
     * @param sql SQL 查询语句
     * @return Elasticsearch Query DSL (JSON 格式)
     * @throws WasmException  如果转换失败
     * @throws IllegalArgumentException 如果 SQL 为 null 或空
     */
    public String toEsDsl(String sql) {
        return toEsDsl(sql, DEFAULT_CONFIG);
    }

    /**
     * 截断过长的字符串用于日志输出。
     */
    private String truncateForLog(String text) {
        if (text.length() <= 200) {
            return text;
        }
        return text.substring(0, 200) + "...[truncated]";
    }
}
