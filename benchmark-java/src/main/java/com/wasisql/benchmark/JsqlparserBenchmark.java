package com.wasisql.benchmark;

import net.sf.jsqlparser.parser.CCJSqlParserUtil;
import net.sf.jsqlparser.statement.Statement;
import net.sf.jsqlparser.statement.select.*;
import net.sf.jsqlparser.expression.*;
import net.sf.jsqlparser.expression.operators.relational.ExpressionList;
import net.sf.jsqlparser.schema.*;
import org.openjdk.jmh.annotations.*;
import org.openjdk.jmh.runner.Runner;
import org.openjdk.jmh.runner.options.Options;
import org.openjdk.jmh.runner.options.OptionsBuilder;

import java.util.Collections;
import java.util.concurrent.TimeUnit;

@BenchmarkMode(Mode.AverageTime)
@OutputTimeUnit(TimeUnit.NANOSECONDS)
@State(Scope.Thread)
@Warmup(iterations = 5, time = 1)
@Measurement(iterations = 10, time = 1)
@Fork(2)
public class JsqlparserBenchmark {

    private static final String SIMPLE_SQL = "SELECT id, name FROM users WHERE age > 18";
    private static final String MEDIUM_SQL = "SELECT u.id, u.name, o.total FROM users u INNER JOIN orders o ON u.id = o.user_id WHERE u.status = 'active' ORDER BY u.created_at DESC";
    private static final String COMPLEX_SQL = "SELECT u.id, u.name, o.total, p.name AS product_name FROM users u INNER JOIN orders o ON u.id = o.user_id LEFT JOIN products p ON o.product_id = p.id WHERE u.age > 18 AND o.status = 'paid' GROUP BY u.id ORDER BY o.created_at DESC LIMIT 100";

    // ===== COUNT 生成 =====

    @Benchmark
    public String count_simple() throws Exception {
        return generateCount(SIMPLE_SQL);
    }

    @Benchmark
    public String count_medium() throws Exception {
        return generateCount(MEDIUM_SQL);
    }

    @Benchmark
    public String count_complex() throws Exception {
        return generateCount(COMPLEX_SQL);
    }

    // ===== 分页生成 =====

    @Benchmark
    public String pagination_simple() throws Exception {
        return generatePagination(SIMPLE_SQL, 1, 10);
    }

    @Benchmark
    public String pagination_medium() throws Exception {
        return generatePagination(MEDIUM_SQL, 2, 20);
    }

    @Benchmark
    public String pagination_complex() throws Exception {
        return generatePagination(COMPLEX_SQL, 3, 15);
    }

    // ===== 辅助方法：COUNT 生成 =====

    private String generateCount(String sql) throws Exception {
        Statement stmt = CCJSqlParserUtil.parse(sql);
        if (stmt instanceof Select select) {
            PlainSelect plainSelect = (PlainSelect) select.getPlainSelect();

            // 替换 SELECT 为 COUNT(1)
            Function countFunc = new Function();
            countFunc.setName("COUNT");
            countFunc.setParameters(new ExpressionList<>(new LongValue(1)));
            plainSelect.setSelectItems(Collections.singletonList(new SelectItem<>(countFunc)));

            // 移除 ORDER BY
            plainSelect.setOrderByElements(null);

            // 移除 LIMIT
            plainSelect.setLimit(null);
            plainSelect.setOffset(null);

            return plainSelect.toString();
        }
        return sql;
    }

    // ===== 辅助方法：分页生成 =====

    private String generatePagination(String sql, int page, int pageSize) throws Exception {
        Statement stmt = CCJSqlParserUtil.parse(sql);
        if (stmt instanceof Select select) {
            PlainSelect plainSelect = (PlainSelect) select.getPlainSelect();

            // 设置 LIMIT
            Limit limit = new Limit();
            limit.setRowCount(new LongValue(pageSize));
            plainSelect.setLimit(limit);

            // 设置 OFFSET
            Offset offset = new Offset();
            offset.setOffset(new LongValue((long) (page - 1) * pageSize));
            plainSelect.setOffset(offset);

            return plainSelect.toString();
        }
        return sql;
    }

    public static void main(String[] args) throws Exception {
        Options opt = new OptionsBuilder()
                .include(JsqlparserBenchmark.class.getSimpleName())
                .build();
        new Runner(opt).run();
    }
}
