use wasmtime::*;
use wasmtime_wasi::p1::WasiP1Ctx;
use wasmtime_wasi::WasiCtxBuilder;
use anyhow::Result;

fn main() -> Result<()> {
    // 1. 创建 Engine + Store (with WASI context)
    let engine = Engine::default();
    let wasi_ctx = WasiCtxBuilder::new()
        .inherit_stdio()
        .build_p1();
    let mut store = Store::new(&engine, wasi_ctx);

    // 2. 加载 P1 guest wasm
    let wasm_path = std::env::args().nth(1)
        .unwrap_or_else(|| "../target/wasm32-wasip1/release/wasi_sql_guest_p1.wasm".to_string());

    let module = Module::from_file(&engine, &wasm_path)?;

    // 3. 创建 Linker 并添加 WASI 函数
    let mut linker = Linker::<WasiP1Ctx>::new(&engine);
    wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |ctx| ctx)?;
    let instance = linker.instantiate(&mut store, &module)?;

    // 4. 获取导出函数
    let allocate = instance.get_typed_func::<u32, u32>(&mut store, "allocate")?;
    let generate_count = instance.get_typed_func::<(u32, u32, u32, u32), u64>(&mut store, "generate_count")?;
    let generate_pagination = instance.get_typed_func::<(u32, u32, u32, u32, u32, u32), u64>(&mut store, "generate_pagination")?;
    let to_es_dsl = instance.get_typed_func::<(u32, u32, u32, u32), u64>(&mut store, "to_es_dsl")?;
    let memory = instance.get_memory(&mut store, "memory").expect("memory export not found");

    // 辅助函数：写入字符串到 wasm 内存，返回 (ptr, len)
    let write_string = |store: &mut Store<WasiP1Ctx>, allocate: &TypedFunc<u32, u32>, memory: &Memory, s: &str| -> Result<(u32, u32)> {
        let bytes = s.as_bytes();
        let len = bytes.len() as u32;
        let ptr = allocate.call(&mut *store, len)?;
        memory.write(&mut *store, ptr as usize, bytes)?;
        Ok((ptr, len))
    };

    // 辅助函数：从 wasm 内存读取结果
    let read_result = |store: &Store<WasiP1Ctx>, memory: &Memory, packed: u64| -> Result<String> {
        let ptr = (packed >> 32) as u32;
        let len = (packed & 0xFFFFFFFF) as u32;
        let mut buf = vec![0u8; len as usize];
        memory.read(store, ptr as usize, &mut buf)?;
        Ok(String::from_utf8(buf)?)
    };

    println!("=== WASI P1 Guest Test ===\n");

    // 4. 测试 generate_count
    {
        let test_sql = "SELECT * FROM users WHERE age > 18 ORDER BY id LIMIT 10";
        let (ptr, len) = write_string(&mut store, &allocate, &memory, test_sql)?;
        let pk = "";  // 空字符串表示使用 COUNT(1)
        let (pk_ptr, pk_len) = write_string(&mut store, &allocate, &memory, pk)?;
        let result = generate_count.call(&mut store, (ptr, len, pk_ptr, pk_len))?;
        let result_str = read_result(&store, &memory, result)?;

        println!("[generate_count] pk=\"{}\"", pk);
        println!("  Input:  {}", test_sql);
        println!("  Output: {}", result_str);
        println!();
    }

    // 4b. 测试 generate_count with pk
    {
        let test_sql = "SELECT * FROM users WHERE age > 18 ORDER BY id LIMIT 10";
        let (ptr, len) = write_string(&mut store, &allocate, &memory, test_sql)?;
        let pk = "id";
        let (pk_ptr, pk_len) = write_string(&mut store, &allocate, &memory, pk)?;
        let result = generate_count.call(&mut store, (ptr, len, pk_ptr, pk_len))?;
        let result_str = read_result(&store, &memory, result)?;

        println!("[generate_count] pk=\"{}\"", pk);
        println!("  Input:  {}", test_sql);
        println!("  Output: {}", result_str);
        println!();
    }

    // 5. 测试 generate_pagination
    {
        let test_sql = "SELECT id, name FROM orders WHERE status = 'active'";
        let (ptr, len) = write_string(&mut store, &allocate, &memory, test_sql)?;
        let sort = "created_at desc";
        let (sort_ptr, sort_len) = write_string(&mut store, &allocate, &memory, sort)?;
        let result = generate_pagination.call(&mut store, (ptr, len, 2, 20, sort_ptr, sort_len))?;
        let result_str = read_result(&store, &memory, result)?;

        println!("[generate_pagination] page=2, page_size=20, sort=\"{}\"", sort);
        println!("  Input:  {}", test_sql);
        println!("  Output: {}", result_str);
        println!();
    }

    // 6. 测试 to_es_dsl
    {
        let test_sql = "SELECT name, age FROM users WHERE age > 18 AND status = 'active' ORDER BY age DESC LIMIT 10";
        let config = "{}";
        let (sql_ptr, sql_len) = write_string(&mut store, &allocate, &memory, test_sql)?;
        let (cfg_ptr, cfg_len) = write_string(&mut store, &allocate, &memory, config)?;
        let result = to_es_dsl.call(&mut store, (sql_ptr, sql_len, cfg_ptr, cfg_len))?;
        let result_str = read_result(&store, &memory, result)?;

        println!("[to_es_dsl]");
        println!("  Input:  {}", test_sql);
        println!("  Output: {}", result_str);
        println!();
    }

    println!("=== All tests passed! ===");
    Ok(())
}
