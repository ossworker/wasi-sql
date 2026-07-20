package com.wasisql.mybatis;

/**
 * WASM 执行过程中产生的异常。
 *
 * <p>当 WASM 模块返回以 "ERROR:" 前缀开头的字符串，
 * 或内存分配失败等情况时抛出此异常。
 */
public class WasmException extends RuntimeException {

    public WasmException(String message) {
        super(message);
    }

    public WasmException(String message, Throwable cause) {
        super(message, cause);
    }
}
