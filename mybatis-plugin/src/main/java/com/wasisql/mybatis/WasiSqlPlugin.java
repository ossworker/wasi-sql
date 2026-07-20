package com.wasisql.mybatis;

import org.apache.ibatis.executor.Executor;
import org.apache.ibatis.mapping.BoundSql;
import org.apache.ibatis.mapping.MappedStatement;
import org.apache.ibatis.mapping.SqlSource;
import org.apache.ibatis.plugin.Interceptor;
import org.apache.ibatis.plugin.Intercepts;
import org.apache.ibatis.plugin.Invocation;
import org.apache.ibatis.plugin.Signature;
import org.apache.ibatis.session.ResultHandler;
import org.apache.ibatis.session.RowBounds;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

import java.io.IOException;
import java.lang.reflect.Field;
import java.nio.file.Path;
import java.util.Properties;

/**
 * MyBatis WASI SQL 插件 — 基于 WebAssembly 的 SQL 转换拦截器。
 *
 * <p>本插件在 MyBatis 查询执行前拦截 SQL，通过 WASM 模块完成：
 * <ul>
 *   <li>自动分页 SQL 生成（基于 RowBounds 参数）</li>
 *   <li>COUNT SQL 生成（用于分页总数查询）</li>
 *   <li>SQL 转 Elasticsearch DSL（扩展能力）</li>
 * </ul>
 *
 * <h3>配置方式</h3>
 * 在 mybatis-config.xml 中注册插件：
 * <pre>{@code
 * <plugins>
 *   <plugin interceptor="com.wasisql.mybatis.WasiSqlPlugin">
 *     <property name="wasmPath" value="/path/to/wasi_sql_guest_p1.wasm"/>
 *     <property name="poolSize" value="8"/>
 *     <property name="borrowTimeout" value="5000"/>
 *   </plugin>
 * </plugins>
 * }</pre>
 *
 * <p>或在 Spring Boot 中通过 Java 配置:
 * <pre>{@code
 * @Bean
 * public WasiSqlPlugin wasiSqlPlugin() {
 *     WasiSqlPlugin plugin = new WasiSqlPlugin();
 *     Properties props = new Properties();
 *     props.setProperty("wasmPath", "/path/to/wasi_sql_guest_p1.wasm");
 *     plugin.setProperties(props);
 *     return plugin;
 * }
 * }</pre>
 */
@Intercepts({
    @Signature(
        type = Executor.class,
        method = "query",
        args = {MappedStatement.class, Object.class, RowBounds.class, ResultHandler.class}
    )
})
public class WasiSqlPlugin implements Interceptor {

    private static final Logger log = LoggerFactory.getLogger(WasiSqlPlugin.class);

    private WasmInstancePool pool;
    private CountSqlGenerator countGenerator;
    private PaginationGenerator paginationGenerator;
    private EsDslGenerator esDslGenerator;
    private String wasmPath;

    @Override
    public Object intercept(Invocation invocation) throws Throwable {
        MappedStatement ms = (MappedStatement) invocation.getArgs()[0];
        Object parameter = invocation.getArgs()[1];
        RowBounds rowBounds = (RowBounds) invocation.getArgs()[2];

        // 仅在有分页参数时进行 SQL 改写
        if (rowBounds == null || rowBounds == RowBounds.DEFAULT) {
            return invocation.proceed();
        }

        BoundSql boundSql = ms.getBoundSql(parameter);
        String originalSql = boundSql.getSql();

        log.debug("Intercepted query [{}], applying pagination: offset={}, limit={}",
                ms.getId(), rowBounds.getOffset(), rowBounds.getLimit());

        try {
            // 计算页码（RowBounds 使用 offset/limit, 需要转换为 page/pageSize）
            int pageSize = rowBounds.getLimit();
            int page = (pageSize > 0) ? (rowBounds.getOffset() / pageSize + 1) : 1;

            // 生成分页 SQL
            String paginatedSql = paginationGenerator.generatePaginationSql(originalSql, page, pageSize);

            // 替换 BoundSql 中的 SQL
            MappedStatement newMs = copyMappedStatement(ms, new BoundSqlSource(boundSql, paginatedSql));
            invocation.getArgs()[0] = newMs;

            // 清除 RowBounds，避免 MyBatis 再次做内存分页
            invocation.getArgs()[2] = RowBounds.DEFAULT;

            log.debug("SQL rewritten for pagination: {}", paginatedSql);

        } catch (WasmException e) {
            log.warn("WASM pagination failed for [{}], falling back to original SQL: {}",
                    ms.getId(), e.getMessage());
            // 降级：使用原始 SQL，让 MyBatis 默认的 RowBounds 内存分页生效
        }

        return invocation.proceed();
    }

    @Override
    public void setProperties(Properties properties) {
        this.wasmPath = properties.getProperty("wasmPath");
        if (this.wasmPath == null || this.wasmPath.isBlank()) {
            throw new IllegalArgumentException(
                    "Plugin property 'wasmPath' is required. "
                            + "Set the path to the WASI P1 .wasm file.");
        }

        int poolSize = Integer.parseInt(properties.getProperty("poolSize", "8"));
        long borrowTimeout = Long.parseLong(properties.getProperty("borrowTimeout", "5000"));

        try {
            this.pool = new WasmInstancePool(Path.of(this.wasmPath), poolSize, borrowTimeout);
            this.countGenerator = new CountSqlGenerator(pool);
            this.paginationGenerator = new PaginationGenerator(pool);
            this.esDslGenerator = new EsDslGenerator(pool);
            log.info("WasiSqlPlugin initialized with WASM instance pool: path={}, poolSize={}, timeout={}ms",
                    this.wasmPath, poolSize, borrowTimeout);
        } catch (IOException e) {
            throw new RuntimeException("Failed to initialize WasmInstancePool from: " + this.wasmPath, e);
        }
    }

    /**
     * 获取 COUNT SQL 生成器（供外部直接调用）。
     */
    public CountSqlGenerator getCountGenerator() {
        return countGenerator;
    }

    /**
     * 获取分页 SQL 生成器（供外部直接调用）。
     */
    public PaginationGenerator getPaginationGenerator() {
        return paginationGenerator;
    }

    /**
     * 获取 ES DSL 生成器（供外部直接调用）。
     */
    public EsDslGenerator getEsDslGenerator() {
        return esDslGenerator;
    }

    /**
     * 获取 WASM 实例池（供监控或直接使用）。
     */
    public WasmInstancePool getPool() {
        return pool;
    }

    // ========== 内部辅助 ==========

    /**
     * 复制 MappedStatement 并替换 SqlSource。
     */
    private MappedStatement copyMappedStatement(MappedStatement ms, SqlSource newSqlSource) {
        MappedStatement.Builder builder = new MappedStatement.Builder(
                ms.getConfiguration(), ms.getId(), newSqlSource, ms.getSqlCommandType());
        builder.resource(ms.getResource());
        builder.parameterMap(ms.getParameterMap());
        builder.resultMaps(ms.getResultMaps());
        builder.fetchSize(ms.getFetchSize());
        builder.timeout(ms.getTimeout());
        builder.statementType(ms.getStatementType());
        builder.resultSetType(ms.getResultSetType());
        builder.cache(ms.getCache());
        builder.flushCacheRequired(ms.isFlushCacheRequired());
        builder.useCache(ms.isUseCache());
        return builder.build();
    }

    /**
     * 包装 BoundSql 并替换其中的 SQL 文本。
     */
    private static class BoundSqlSource implements SqlSource {

        private final BoundSql originalBoundSql;
        private final String newSql;

        BoundSqlSource(BoundSql originalBoundSql, String newSql) {
            this.originalBoundSql = originalBoundSql;
            this.newSql = newSql;
        }

        @Override
        public BoundSql getBoundSql(Object parameterObject) {
            // 通过反射替换 BoundSql 中的 sql 字段
            try {
                Field sqlField = BoundSql.class.getDeclaredField("sql");
                sqlField.setAccessible(true);

                // 创建新的 BoundSql 实例会丢失参数映射，因此直接修改原始对象
                BoundSql boundSql = new BoundSql(
                        originalBoundSql.getParameterMappings().isEmpty()
                                ? null : originalBoundSql.getParameterMappings().get(0).getConfiguration(),
                        newSql,
                        originalBoundSql.getParameterMappings(),
                        parameterObject
                );

                // 复制额外参数
                copyAdditionalParameters(originalBoundSql, boundSql);

                return boundSql;
            } catch (NoSuchFieldException e) {
                throw new RuntimeException("Failed to create BoundSql with new SQL", e);
            }
        }

        private void copyAdditionalParameters(BoundSql source, BoundSql target) {
            try {
                Field additionalParamsField = BoundSql.class.getDeclaredField("additionalParameters");
                additionalParamsField.setAccessible(true);
                @SuppressWarnings("unchecked")
                var params = (java.util.Map<String, Object>) additionalParamsField.get(source);
                if (params != null) {
                    for (var entry : params.entrySet()) {
                        target.setAdditionalParameter(entry.getKey(), entry.getValue());
                    }
                }
            } catch (Exception e) {
                log.debug("Could not copy additional parameters: {}", e.getMessage());
            }
        }
    }
}
