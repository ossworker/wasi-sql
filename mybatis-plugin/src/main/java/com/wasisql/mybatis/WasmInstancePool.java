package com.wasisql.mybatis;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

import java.io.IOException;
import java.nio.file.Path;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * WASM 实例池 - 管理多个 WASM 实例支持并发调用。
 *
 * <p>每个 WASM 实例拥有独立线性内存，互不干扰。
 * 线程从池中借用实例，用完归还；池满时新请求阻塞等待（带超时）。
 *
 * <p>当实例执行异常时，池会自动替换损坏实例，保证池内实例健康。
 *
 * <h3>使用方式</h3>
 * <pre>{@code
 * WasmInstancePool pool = new WasmInstancePool(wasmPath, 8, 5000);
 *
 * // 方式一：自动借用/归还
 * String result = pool.execute(engine -> engine.generateCount(sql));
 *
 * // 方式二：手动借用/归还
 * WasmEngine engine = pool.borrow();
 * try {
 *     String result = engine.generateCount(sql);
 * } finally {
 *     pool.release(engine);
 * }
 * }</pre>
 */
public class WasmInstancePool implements AutoCloseable {

    private static final Logger log = LoggerFactory.getLogger(WasmInstancePool.class);

    private final BlockingQueue<WasmEngine> pool;
    private final Path wasmPath;
    private final int maxSize;
    private final long borrowTimeoutMs;
    private final AtomicInteger totalCreated = new AtomicInteger(0);
    private final AtomicInteger activeCount = new AtomicInteger(0);
    private volatile boolean shutdown = false;

    /**
     * 创建 WASM 实例池。
     *
     * @param wasmPath        WASM 文件路径
     * @param poolSize        池大小（预创建实例数）
     * @param borrowTimeoutMs 借用超时时间（毫秒）
     * @throws IOException 如果 WASM 文件加载失败
     */
    public WasmInstancePool(Path wasmPath, int poolSize, long borrowTimeoutMs) throws IOException {
        if (wasmPath == null) {
            throw new IllegalArgumentException("wasmPath must not be null");
        }
        if (poolSize < 1) {
            throw new IllegalArgumentException("poolSize must be >= 1, got: " + poolSize);
        }
        if (borrowTimeoutMs < 0) {
            throw new IllegalArgumentException("borrowTimeoutMs must be >= 0, got: " + borrowTimeoutMs);
        }

        this.wasmPath = wasmPath;
        this.maxSize = poolSize;
        this.borrowTimeoutMs = borrowTimeoutMs;
        this.pool = new LinkedBlockingQueue<>(poolSize);

        // 预热：创建所有实例
        log.info("Initializing WASM instance pool: size={}, timeout={}ms, wasm={}",
                poolSize, borrowTimeoutMs, wasmPath);

        for (int i = 0; i < poolSize; i++) {
            pool.offer(createInstance());
        }

        log.info("WASM instance pool initialized successfully with {} instances", poolSize);
    }

    /**
     * 从池中借用一个 WASM 实例（带超时）。
     *
     * <p>调用方必须在使用完毕后调用 {@link #release(WasmEngine)} 归还实例，
     * 或使用 {@link #execute(WasmFunction)} 自动管理借还。
     *
     * @return 可用的 WASM 引擎实例
     * @throws WasmException 如果池已关闭或等待超时
     * @throws InterruptedException 如果等待期间线程被中断
     */
    public WasmEngine borrow() throws InterruptedException {
        if (shutdown) {
            throw new WasmException("WASM instance pool has been shut down");
        }

        WasmEngine engine = pool.poll(borrowTimeoutMs, TimeUnit.MILLISECONDS);
        if (engine == null) {
            throw new WasmException(
                    "Timeout waiting for WASM instance from pool after " + borrowTimeoutMs
                            + "ms (pool size=" + maxSize + ", active=" + activeCount.get() + ")");
        }

        activeCount.incrementAndGet();
        return engine;
    }

    /**
     * 归还 WASM 实例到池中。
     *
     * @param engine 要归还的实例（允许为 null，会被忽略）
     */
    public void release(WasmEngine engine) {
        if (engine == null) {
            return;
        }

        activeCount.decrementAndGet();

        if (shutdown) {
            engine.close();
            return;
        }

        if (!pool.offer(engine)) {
            // 池已满（不应发生），关闭多余实例
            log.warn("Pool is full, discarding WASM instance");
            engine.close();
        }
    }

    /**
     * 执行操作（自动借用和归还）。
     *
     * <p>这是推荐的使用方式，保证实例一定会被归还。
     * 当执行过程中发生异常时，会自动替换可能损坏的实例。
     *
     * @param function 要执行的操作
     * @param <T>      返回值类型
     * @return 操作结果
     * @throws Exception 如果操作执行失败
     */
    public <T> T execute(WasmFunction<T> function) throws Exception {
        WasmEngine engine = borrow();
        try {
            T result = function.apply(engine);
            release(engine);
            return result;
        } catch (WasmException e) {
            // WASM 异常可能意味着实例状态损坏，替换实例
            log.warn("WASM instance may be corrupted after exception, replacing: {}", e.getMessage());
            activeCount.decrementAndGet();
            replaceInstance(engine);
            throw e;
        } catch (Exception e) {
            // 非 WASM 异常，实例可能仍然健康，归还
            release(engine);
            throw e;
        }
    }

    /**
     * WASM 操作函数接口。
     *
     * @param <T> 返回值类型
     */
    @FunctionalInterface
    public interface WasmFunction<T> {
        T apply(WasmEngine engine) throws Exception;
    }

    /**
     * 获取当前正在被使用的实例数。
     */
    public int getActiveCount() {
        return activeCount.get();
    }

    /**
     * 获取当前空闲的实例数。
     */
    public int getIdleCount() {
        return pool.size();
    }

    /**
     * 获取池的最大容量。
     */
    public int getMaxSize() {
        return maxSize;
    }

    /**
     * 获取累计创建的实例总数（包含因异常替换的实例）。
     */
    public int getTotalCreated() {
        return totalCreated.get();
    }

    /**
     * 池是否已关闭。
     */
    public boolean isShutdown() {
        return shutdown;
    }

    /**
     * 优雅关闭池，释放所有实例。
     */
    @Override
    public void close() {
        if (shutdown) {
            return;
        }
        shutdown = true;
        log.info("Shutting down WASM instance pool (active={}, idle={})",
                activeCount.get(), pool.size());

        WasmEngine engine;
        while ((engine = pool.poll()) != null) {
            engine.close();
        }

        log.info("WASM instance pool shut down, total instances created: {}", totalCreated.get());
    }

    // ========== 内部方法 ==========

    /**
     * 创建新的 WASM 实例。
     */
    private WasmEngine createInstance() throws IOException {
        WasmEngine engine = new WasmEngine(wasmPath);
        totalCreated.incrementAndGet();
        return engine;
    }

    /**
     * 替换损坏的实例：关闭旧实例，创建新实例放回池中。
     */
    private void replaceInstance(WasmEngine damaged) {
        try {
            damaged.close();
        } catch (Exception e) {
            log.debug("Error closing damaged WASM instance: {}", e.getMessage());
        }

        if (!shutdown) {
            try {
                WasmEngine replacement = createInstance();
                if (!pool.offer(replacement)) {
                    replacement.close();
                }
                log.debug("Replaced damaged WASM instance with new one");
            } catch (IOException e) {
                log.error("Failed to create replacement WASM instance: {}", e.getMessage());
                // 池中将少一个实例，但不会导致死锁（只是减少了容量）
            }
        }
    }
}
