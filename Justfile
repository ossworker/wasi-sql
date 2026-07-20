# WASI SQL Plugin 构建命令

# 完整构建（含优化）
build:
    ./build.sh

# 仅编译（不优化）
compile:
    cargo build --target wasm32-wasip1 --release -p wasi-sql-guest-p1

# 运行测试
test:
    cargo test -p wasi-sql-core

# 运行基准测试
bench:
    cargo bench -p wasi-sql-core

# 检查所有 crate
check:
    cargo check --workspace

# 清理
clean:
    cargo clean
