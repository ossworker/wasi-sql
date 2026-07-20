package com.wasisql.mybatis;

import run.endive.runtime.ExportFunction;
import run.endive.runtime.ImportValues;
import run.endive.runtime.Instance;
import run.endive.runtime.Memory;
import run.endive.wasm.Parser;
import run.endive.wasm.WasmModule;
import run.endive.wasi.WasiOptions;
import run.endive.wasi.WasiPreview1;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;

/**
 * WASM 引擎封装 - 使用 Endive (Bytecode Alliance) 加载和调用 WASI P1 模块。
 *
 * <p>Endive 是原 Chicory 项目的继承，Maven 坐标从 com.dylibso.chicory 迁移到 run.endive。
 *
 * <p>WASM 实例不是线程安全的，本类设计为单线程使用。
 * 并发安全由外部 {@link WasmInstancePool} 通过实例池模式保证。
 *
 * <p><b>内存优化策略 (Zero-Copy):</b>
 * <ul>
 *   <li>预分配 WASM 线性内存区域，跨调用复用，避免每次 allocate/deallocate 的 WASM 调用开销</li>
 *   <li>实例级 Java byte[] 缓冲区复用，减少 GC 压力（因 WasmEngine 单线程使用，无需 ThreadLocal）</li>
 *   <li>输出侧使用 Memory.readString() 直接从 WASM 线性内存解码字符串，无需中间 byte[] 缓冲</li>
 *   <li>输入侧使用 Memory.write(ptr, buf, offset, len) 写入缓冲区部分内容，避免数组截取拷贝</li>
 * </ul>
 *
 * <p>优化效果对比：
 * <pre>
 * 原始路径（每次调用 4 次 WASM 跨边界 + 2-3 次内存拷贝）:
 *   输入: String → new byte[] → allocate() → write → call → deallocate()
 *   输出: readBytes → new byte[] → new String(bytes) → deallocate()
 *
 * 优化后路径（每次调用 2 次 WASM 跨边界 + 1 次拷贝）:
 *   输入: String → reusable byte[] → write(预分配区域) → call
 *   输出: readString(直接解码) → deallocate()
 * </pre>
 */
public class WasmEngine implements AutoCloseable {

    private static final Logger log = LoggerFactory.getLogger(WasmEngine.class);

    // ========== 内存优化常量 ==========

    /**
     * 预分配 WASM 内存的默认大小 (8KB)。
     * 覆盖绝大多数 SQL 语句长度（典型 SQL 在 200-2000 字节），避免反复 allocate/deallocate。
     */
    private static final int DEFAULT_PREALLOC_SIZE = 8192;

    /**
     * Java 侧输入编码缓冲区初始大小 (4KB)。
     * 大多数 SQL 编码后小于此值，可直接复用无需重新分配。
     */
    private static final int DEFAULT_INPUT_BUFFER_SIZE = 4096;

    // ========== WASM 实例核心引用 ==========

    private final Instance instance;
    private final Memory memory;
    private final ExportFunction allocateFunc;
    private final ExportFunction deallocateFunc;
    private final ExportFunction generateCountFunc;
    private final ExportFunction generatePaginationFunc;
    private final ExportFunction toEsDslFunc;

    // ========== Zero-Copy 优化：预分配 WASM 内存区域 ==========

    /**
     * 预分配的主输入区域指针。用于单参数函数 (generate_count) 及
     * 多参数函数的第一个参数 (sql)。跨调用复用，仅在容量不足时重新分配。
     */
    private int preallocatedInputPtr = -1;
    private int preallocatedInputSize = 0;

    /**
     * 预分配的辅助输入区域指针。用于多参数函数的第二个参数 (如 toEsDsl 的 config)。
     * 仅在需要时分配，跨调用复用。
     */
    private int preallocatedAuxPtr = -1;
    private int preallocatedAuxSize = 0;

    // ========== Zero-Copy 优化：Java 侧缓冲区复用 ==========

    /**
     * 实例级输入编码缓冲区。由于 WasmEngine 是单线程使用（池保证），
     * 无需 ThreadLocal，直接作为实例字段复用。
     * 避免每次 String.getBytes() 都分配新 byte[]。
     */
    private byte[] inputBuffer = new byte[DEFAULT_INPUT_BUFFER_SIZE];

    /**
     * 辅助输入编码缓冲区，用于多参数函数的第二个字符串参数。
     */
    private byte[] auxBuffer = new byte[DEFAULT_INPUT_BUFFER_SIZE];

    /**
     * 从指定路径加载 WASM P1 模块并实例化。
     *
     * @param wasmPath WASM 文件路径
     * @throws IOException 如果文件读取失败
     * @throws IllegalStateException 如果必要的导出函数不存在
     */
    public WasmEngine(Path wasmPath) throws IOException {
        log.info("Loading WASM module from: {}", wasmPath);

        if (!Files.exists(wasmPath)) {
            throw new IOException("WASM file not found: " + wasmPath);
        }

        byte[] wasmBytes = Files.readAllBytes(wasmPath);
        log.debug("WASM module size: {} bytes", wasmBytes.length);

        // 解析 WASM 模块（Endive 1.0.1 使用 Parser.parse）
        WasmModule module = Parser.parse(wasmBytes);

        // 配置 WASI Preview 1 环境（guest-p1 模块编译目标为 wasm32-wasi，需要 WASI 支持）
        WasiOptions wasiOptions = WasiOptions.builder().build();
        WasiPreview1 wasi = WasiPreview1.builder()
                .withOptions(wasiOptions)
                .build();

        // 构建导入值（WASI 宿主函数）
        ImportValues importValues = ImportValues.builder()
                .addFunction(wasi.toHostFunctions())
                .build();

        // 实例化模块
        this.instance = Instance.builder(module)
                .withImportValues(importValues)
                .build();
        this.memory = instance.memory();

        // 获取导出函数引用
        this.allocateFunc = requireExport("allocate");
        this.deallocateFunc = requireExport("deallocate");
        this.generateCountFunc = requireExport("generate_count");
        this.generatePaginationFunc = requireExport("generate_pagination");
        this.toEsDslFunc = requireExport("to_es_dsl");

        // 预分配 WASM 输入内存区域（启动时一次性分配，后续复用）
        this.preallocatedInputPtr = allocateMemory(DEFAULT_PREALLOC_SIZE);
        this.preallocatedInputSize = DEFAULT_PREALLOC_SIZE;

        log.info("WASM module loaded successfully, all exports resolved, input buffer pre-allocated ({}B)",
                DEFAULT_PREALLOC_SIZE);
    }

    /**
     * 生成 COUNT SQL。
     *
     * <p>优化：复用预分配的 WASM 输入内存和 Java 侧编码缓冲区，
     * 避免每次调用都触发 allocate/deallocate 和 new byte[]。
     *
     * @param sql 原始 SQL
     * @return 生成的 COUNT SQL
     * @throws WasmException 如果 WASM 执行失败
     */
    public String generateCount(String sql) {
        // 优化：编码到复用缓冲区（避免每次 getBytes 创建新数组）
        int inputLen = encodeToInputBuffer(sql);
        // 优化：使用预分配 WASM 内存区域（避免 allocate/deallocate WASM 调用）
        ensurePreallocatedInput(inputLen);
        // 优化：使用 write(ptr, buf, 0, len) 直接写入缓冲区前 len 字节（避免数组截取）
        writeToMemory(preallocatedInputPtr, inputBuffer, inputLen);

        // 调用 WASM 函数（输入区域复用，不释放）
        long[] rawResult = generateCountFunc.apply(preallocatedInputPtr, inputLen);
        long result = rawResult[0];

        return readResult(result, "generate_count");
    }

    /**
     * 生成分页 SQL。
     *
     * <p>优化：SQL 参数使用预分配内存区域，跳过 allocate/deallocate 循环。
     *
     * @param sql      原始 SQL
     * @param page     页码（从 1 开始）
     * @param pageSize 每页大小
     * @return 分页 SQL
     * @throws WasmException 如果 WASM 执行失败
     */
    public String generatePagination(String sql, int page, int pageSize) {
        int sqlLen = encodeToInputBuffer(sql);
        ensurePreallocatedInput(sqlLen);
        writeToMemory(preallocatedInputPtr, inputBuffer, sqlLen);

        // generate_pagination(sql_ptr, sql_len, page, page_size) -> i64
        long[] rawResult = generatePaginationFunc.apply(
                preallocatedInputPtr, sqlLen, page, pageSize
        );
        long result = rawResult[0];

        return readResult(result, "generate_pagination");
    }

    /**
     * 将 SQL 转换为 Elasticsearch DSL。
     *
     * <p>优化：两个字符串参数分别使用主/辅助预分配内存区域，
     * 避免每次调用都进行两次 allocate + 两次 deallocate（省 4 次 WASM 跨边界调用）。
     *
     * @param sql    SQL 查询
     * @param config JSON 格式配置（索引映射等）
     * @return ES DSL JSON 字符串
     * @throws WasmException 如果 WASM 执行失败
     */
    public String toEsDsl(String sql, String config) {
        // SQL 参数：主缓冲区 + 主预分配区域
        int sqlLen = encodeToInputBuffer(sql);
        ensurePreallocatedInput(sqlLen);
        writeToMemory(preallocatedInputPtr, inputBuffer, sqlLen);

        // Config 参数：辅助缓冲区 + 辅助预分配区域
        int configLen = encodeToAuxBuffer(config);
        ensurePreallocatedAux(configLen);
        writeToMemory(preallocatedAuxPtr, auxBuffer, configLen);

        // to_es_dsl(sql_ptr, sql_len, config_ptr, config_len) -> i64
        long[] rawResult = toEsDslFunc.apply(
                preallocatedInputPtr, sqlLen, preallocatedAuxPtr, configLen
        );
        long result = rawResult[0];

        return readResult(result, "to_es_dsl");
    }

    @Override
    public void close() {
        // 释放预分配的 WASM 内存区域
        if (preallocatedInputPtr != -1) {
            deallocateMemory(preallocatedInputPtr, preallocatedInputSize);
            preallocatedInputPtr = -1;
            preallocatedInputSize = 0;
        }
        if (preallocatedAuxPtr != -1) {
            deallocateMemory(preallocatedAuxPtr, preallocatedAuxSize);
            preallocatedAuxPtr = -1;
            preallocatedAuxSize = 0;
        }

        log.info("WasmEngine closed, pre-allocated memory released");
        // Endive Instance 会随 GC 回收，无需显式关闭
    }

    // ========== Zero-Copy 优化：编码缓冲区管理 ==========

    /**
     * 将字符串编码到主输入缓冲区（复用 byte[]，减少 GC 压力）。
     *
     * <p>优化原理：String.getBytes(UTF_8) 每次调用都会在内部分配一个新的 byte[]。
     * 对于高频调用（每次 SQL 查询都经过），产生大量短生命周期对象，增加 Minor GC 频率。
     * 此方法将编码结果复制到可复用的实例级缓冲区中。虽然无法避免 getBytes 内部的分配，
     * 但后续写入 WASM 内存时可直接使用缓冲区引用，避免进一步的数组截取或拷贝。
     *
     * @param input 要编码的字符串
     * @return 编码后的字节长度
     */
    private int encodeToInputBuffer(String input) {
        byte[] encoded = input.getBytes(StandardCharsets.UTF_8);
        int len = encoded.length;
        if (inputBuffer.length < len) {
            // 缓冲区容量不足，扩容（保留新缓冲区供后续调用复用）
            inputBuffer = new byte[len + (len >> 1)]; // 1.5x 增长，减少后续扩容概率
        }
        System.arraycopy(encoded, 0, inputBuffer, 0, len);
        return len;
    }

    /**
     * 将字符串编码到辅助缓冲区（用于多参数函数的第二个字符串参数）。
     *
     * @param input 要编码的字符串
     * @return 编码后的字节长度
     */
    private int encodeToAuxBuffer(String input) {
        byte[] encoded = input.getBytes(StandardCharsets.UTF_8);
        int len = encoded.length;
        if (auxBuffer.length < len) {
            auxBuffer = new byte[len + (len >> 1)];
        }
        System.arraycopy(encoded, 0, auxBuffer, 0, len);
        return len;
    }

    // ========== Zero-Copy 优化：WASM 预分配内存管理 ==========

    /**
     * 确保主输入预分配区域足够容纳所需大小。
     *
     * <p>优化原理：常规流程每次调用 WASM 函数都需要:
     * <pre>allocate(WASM调用) → write → call → deallocate(WASM调用)</pre>
     * 其中 allocate/deallocate 本身也是跨边界的 WASM 函数调用，有固定开销。
     * 预分配策略下，对于常见大小的输入仅需:
     * <pre>write → call</pre>
     * 省去了两次 WASM 函数调用的开销。仅当输入超过预分配容量时才触发重新分配。
     *
     * @param requiredSize 所需的最小容量（字节）
     */
    private void ensurePreallocatedInput(int requiredSize) {
        if (preallocatedInputSize >= requiredSize) {
            return; // 快速路径：当前容量足够（绝大多数情况）
        }
        // 慢速路径：释放旧区域，分配更大的新区域
        if (preallocatedInputPtr != -1) {
            deallocateMemory(preallocatedInputPtr, preallocatedInputSize);
        }
        // 分配 requiredSize 的 1.5 倍（减少后续再分配概率），但不小于默认值
        int newSize = Math.max(requiredSize + (requiredSize >> 1), DEFAULT_PREALLOC_SIZE);
        preallocatedInputPtr = allocateMemory(newSize);
        preallocatedInputSize = newSize;
        log.debug("Re-allocated input region: {} bytes (requested: {})", newSize, requiredSize);
    }

    /**
     * 确保辅助预分配区域足够容纳所需大小（用于 toEsDsl 的 config 参数等）。
     *
     * @param requiredSize 所需的最小容量（字节）
     */
    private void ensurePreallocatedAux(int requiredSize) {
        if (preallocatedAuxSize >= requiredSize) {
            return; // 快速路径
        }
        if (preallocatedAuxPtr != -1) {
            deallocateMemory(preallocatedAuxPtr, preallocatedAuxSize);
        }
        int newSize = Math.max(requiredSize + (requiredSize >> 1), DEFAULT_PREALLOC_SIZE);
        preallocatedAuxPtr = allocateMemory(newSize);
        preallocatedAuxSize = newSize;
        log.debug("Re-allocated aux region: {} bytes (requested: {})", newSize, requiredSize);
    }

    // ========== 内部方法 ==========

    /**
     * 解析 WASM 函数返回值，从内存中读取结果字符串。
     *
     * <p>返回值 i64 编码: 高32位=结果指针, 低32位=结果长度
     *
     * <p><b>输出零拷贝优化</b>：使用 {@code Memory.readString(ptr, len, charset)} 直接从
     * WASM 线性内存解码字符串，跳过了中间 byte[] 分配。Endive 内部实现会直接对
     * 底层内存（ByteBuffer 或 byte[]）应用 CharsetDecoder，无需额外的内存拷贝。
     */
    private String readResult(long packedResult, String funcName) {
        int resultPtr = (int) (packedResult >>> 32);
        int resultLen = (int) (packedResult & 0xFFFFFFFFL);

        if (resultLen == 0) {
            throw new WasmException(funcName + " returned empty result");
        }

        // 零拷贝输出：直接从 WASM 线性内存解码为 String
        // Memory.readString 内部直接对 linear memory 的底层 byte[]/ByteBuffer 执行 UTF-8 解码，
        // 避免了先 readBytes → new byte[] → new String(bytes) 的两步拷贝路径
        String resultStr = memory.readString(resultPtr, resultLen, StandardCharsets.UTF_8);

        // 释放 WASM 侧分配的输出内存（输出由 WASM guest 的 allocate 分配，必须释放）
        deallocateMemory(resultPtr, resultLen);

        // 检查错误标记
        if (resultStr.startsWith("ERROR:")) {
            String errorMsg = resultStr.substring(6);
            log.error("WASM function '{}' returned error: {}", funcName, errorMsg);
            throw new WasmException("WASM function '" + funcName + "' error: " + errorMsg);
        }

        log.debug("WASM function '{}' executed successfully, result length: {}",
                funcName, resultStr.length());
        return resultStr;
    }

    /**
     * 在 WASM 线性内存中分配空间。
     */
    private int allocateMemory(int size) {
        long[] result = allocateFunc.apply(size);
        int ptr = (int) result[0];
        if (ptr == 0) {
            throw new WasmException("WASM memory allocation failed for size: " + size);
        }
        return ptr;
    }

    /**
     * 释放 WASM 线性内存。
     */
    private void deallocateMemory(int ptr, int size) {
        if (ptr != 0 && size > 0) {
            deallocateFunc.apply(ptr, size);
        }
    }

    /**
     * 将缓冲区中指定长度的数据写入 WASM 线性内存。
     *
     * <p><b>输入零拷贝优化</b>：使用 {@code Memory.write(ptr, buffer, 0, length)} 直接写入
     * 缓冲区的前 length 字节到 WASM 内存。Endive 的 Memory.write(int, byte[], int, int)
     * 接口支持偏移量和长度参数，避免了将缓冲区截取为精确大小数组的额外拷贝。
     *
     * @param ptr    WASM 线性内存目标地址
     * @param buffer 源缓冲区（可能比实际数据更大）
     * @param length 要写入的实际字节数
     */
    private void writeToMemory(int ptr, byte[] buffer, int length) {
        // 使用 Memory.write(offset, data, dataOffset, dataLength) 避免数组截取
        // 当 length == buffer.length 时等价于 write(ptr, buffer)，无额外开销
        memory.write(ptr, buffer, 0, length);
    }

    /**
     * 获取导出函数，不存在则抛出异常。
     */
    private ExportFunction requireExport(String name) {
        ExportFunction func = instance.export(name);
        if (func == null) {
            throw new IllegalStateException(
                    "Required WASM export function not found: '" + name + "'. "
                            + "Ensure the WASM module exports: allocate, deallocate, "
                            + "generate_count, generate_pagination, to_es_dsl");
        }
        return func;
    }
}
