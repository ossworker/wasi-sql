use std::alloc::{alloc, dealloc, Layout};
use std::slice;
use std::str;

use serde::Deserialize;
use wasi_sql_core::pagination::{SortField, SortMergeStrategy, SortOrder};

// 使用优化的 WASM 分配器（无锁，适合单线程 WASM 环境）
// Safety: WASM 是单线程执行环境，不存在数据竞争
#[global_allocator]
static ALLOC: lol_alloc::AssumeSingleThreaded<lol_alloc::FreeListAllocator> =
    unsafe { lol_alloc::AssumeSingleThreaded::new(lol_alloc::FreeListAllocator::new()) };

/// 分配内存，供 host 写入输入数据
#[no_mangle]
pub extern "C" fn allocate(size: u32) -> u32 {
    let layout = Layout::from_size_align(size as usize, 1).unwrap();
    unsafe { alloc(layout) as u32 }
}

/// 释放内存
#[no_mangle]
pub extern "C" fn deallocate(ptr: u32, size: u32) {
    let layout = Layout::from_size_align(size as usize, 1).unwrap();
    unsafe { dealloc(ptr as *mut u8, layout) }
}

/// 从指针和长度读取字符串
unsafe fn read_string(ptr: u32, len: u32) -> String {
    let slice = slice::from_raw_parts(ptr as *const u8, len as usize);
    str::from_utf8(slice).unwrap_or_default().to_string()
}

/// 将结果字符串写入内存，返回 (ptr << 32 | len)
fn write_result(result: &str) -> u64 {
    let bytes = result.as_bytes();
    let len = bytes.len() as u32;
    let ptr = allocate(len);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, len as usize);
    }
    ((ptr as u64) << 32) | (len as u64)
}

/// 生成 COUNT 语句 - 支持自定义主键
/// pk 为空字符串时使用 COUNT(1)
/// 返回: 高32位=结果字符串指针, 低32位=结果字符串长度
/// 如果出错, 返回的字符串以 "ERROR:" 前缀开头
#[no_mangle]
pub extern "C" fn generate_count(sql_ptr: u32, sql_len: u32, pk_ptr: u32, pk_len: u32) -> u64 {
    let sql = unsafe { read_string(sql_ptr, sql_len) };
    let pk_str = unsafe { read_string(pk_ptr, pk_len) };
    let pk = if pk_str.is_empty() { None } else { Some(pk_str.as_str()) };

    match wasi_sql_core::count::generate_count_cached_with_pk(&sql, pk) {
        Ok(result) => write_result(&result),
        Err(e) => write_result(&format!("ERROR:{}", e)),
    }
}

/// 生成分页语句 - 简化接口
/// sort 为排序字符串格式（如 "updateTime desc, createTime desc"），空字符串表示不排序
#[no_mangle]
pub extern "C" fn generate_pagination(
    sql_ptr: u32,
    sql_len: u32,
    page: u32,
    page_size: u32,
    sort_ptr: u32,
    sort_len: u32,
) -> u64 {
    let sql = unsafe { read_string(sql_ptr, sql_len) };
    let sort_str = unsafe { read_string(sort_ptr, sort_len) };
    let sort = if sort_str.is_empty() { None } else { Some(sort_str.as_str()) };

    match wasi_sql_core::pagination::generate_page(&sql, page, page_size, sort) {
        Ok(result) => write_result(&result),
        Err(e) => write_result(&format!("ERROR:{}", e)),
    }
}

/// SQL 转 ES DSL
#[no_mangle]
pub extern "C" fn to_es_dsl(sql_ptr: u32, sql_len: u32, config_ptr: u32, config_len: u32) -> u64 {
    let sql = unsafe { read_string(sql_ptr, sql_len) };
    let config = unsafe { read_string(config_ptr, config_len) };
    match wasi_sql_core::es_dsl::to_es_dsl_cached(&sql, &config) {
        Ok(result) => write_result(&result),
        Err(e) => write_result(&format!("ERROR:{}", e)),
    }
}

// ============================================================
// 带排序的分页生成（保留旧接口兼容）
// ============================================================

/// JSON 排序字段反序列化结构
#[derive(Deserialize)]
struct SortFieldJson {
    field: String,
    order: String,
}

/// 带排序的分页生成（旧接口兼容）
/// sort_json 格式: [{"field":"created_at","order":"desc"},{"field":"id","order":"asc"}]
/// strategy: "append" | "replace" | "prepend"
#[no_mangle]
pub extern "C" fn generate_pagination_with_sort(
    sql_ptr: u32,
    sql_len: u32,
    page: u32,
    page_size: u32,
    sort_ptr: u32,
    sort_len: u32,
    strategy_ptr: u32,
    strategy_len: u32,
) -> u64 {
    let sql = unsafe { read_string(sql_ptr, sql_len) };
    let sort_json = unsafe { read_string(sort_ptr, sort_len) };
    let strategy_str = unsafe { read_string(strategy_ptr, strategy_len) };

    // 解析排序字段 JSON
    let sort_fields: Vec<SortField> = match serde_json::from_str::<Vec<SortFieldJson>>(&sort_json) {
        Ok(fields) => fields
            .into_iter()
            .map(|f| SortField {
                field: f.field,
                order: match f.order.to_lowercase().as_str() {
                    "desc" => SortOrder::Desc,
                    _ => SortOrder::Asc,
                },
            })
            .collect(),
        Err(e) => return write_result(&format!("ERROR:Invalid sort JSON: {}", e)),
    };

    // 解析策略
    let strategy = match strategy_str.to_lowercase().as_str() {
        "append" => SortMergeStrategy::Append,
        "prepend" => SortMergeStrategy::Prepend,
        _ => SortMergeStrategy::Replace,
    };

    match wasi_sql_core::pagination::generate_pagination_with_sort(
        &sql, page, page_size, &sort_fields, strategy,
    ) {
        Ok(result) => write_result(&result),
        Err(e) => write_result(&format!("ERROR:{}", e)),
    }
}
