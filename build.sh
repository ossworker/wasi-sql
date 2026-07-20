#!/bin/bash
set -e

echo "=== Building WASI SQL Plugin ==="

# 1. 编译 guest-p1
echo "[1/3] Compiling guest-p1 (wasm32-wasip1)..."
cargo build --target wasm32-wasip1 --release -p wasi-sql-guest-p1

WASM_FILE="target/wasm32-wasip1/release/wasi_sql_guest_p1.wasm"
WASM_OPT_FILE="target/wasm32-wasip1/release/wasi_sql_guest_p1.opt.wasm"

echo "    Raw size: $(du -h $WASM_FILE | cut -f1)"

# 2. wasm-opt 优化
echo "[2/3] Optimizing with wasm-opt..."
if command -v wasm-opt &> /dev/null; then
    wasm-opt -Os \
        --enable-simd \
        --enable-bulk-memory \
        --strip-debug \
        --strip-producers \
        --zero-filled-memory \
        --converge \
        --vacuum \
        --remove-unused-module-elements \
        -o "$WASM_OPT_FILE" \
        "$WASM_FILE"
    echo "    Optimized size: $(du -h $WASM_OPT_FILE | cut -f1)"
    # 替换原文件
    cp "$WASM_OPT_FILE" "$WASM_FILE"
    rm -f "$WASM_OPT_FILE"
else
    echo "    WARNING: wasm-opt not found, skipping optimization"
    echo "    Install with: brew install binaryen"
fi

# 3. 运行测试确保功能正确
echo "[3/3] Running tests..."
cargo test -p wasi-sql-core --quiet

echo ""
echo "=== Build complete ==="
echo "Output: $WASM_FILE"
echo "Final size: $(du -h $WASM_FILE | cut -f1)"
