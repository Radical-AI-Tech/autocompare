//! Zero-dependency benchmark suite for [`autocompare_store_api::MemoryStore`] and
//! [`autocompare_store_redb::RedbStore`] (in-memory and native disk MVCC B+tree backends).
//!
//! Run with:
//! - `cargo bench --offline -p autocompare-store-redb`
//! - `cargo bench --offline -p autocompare-store-redb -- --quick`

#![forbid(unsafe_code)]

use std::hint::black_box;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use autocompare_store_api::{MemoryStore, Result as StoreResult, StorageBackend, tables};
use autocompare_store_redb::RedbStore;
use tempfile::tempdir;

struct BenchRow {
    backend: &'static str,
    workload: &'static str,
    ops: u32,
    elapsed: Duration,
}

impl BenchRow {
    fn us_per_op(&self) -> f64 {
        if self.ops == 0 {
            return 0.0;
        }
        (self.elapsed.as_secs_f64() * 1_000_000.0) / f64::from(self.ops)
    }

    fn ops_per_sec(&self) -> f64 {
        let secs = self.elapsed.as_secs_f64();
        if secs <= 0.0 {
            return 0.0;
        }
        f64::from(self.ops) / secs
    }
}

fn sample_session_payload(idx: u32) -> Vec<u8> {
    format!(
        r#"{{"schema_version":1,"name":"Bench Session {idx:04}","locked":false,"active_tab_index":0,"tabs":[{{"id":"tab-{idx:04}","title":"Cargo.toml diff","session_type":"text","left_path":"/workspace/left/file_{idx:04}.rs","right_path":"/workspace/right/file_{idx:04}.rs","read_only":false,"locked":false,"options":{{"ignoreWhitespace":false,"ignoreCase":false}}}}]}}"#
    )
    .into_bytes()
}

fn run_backend_suite(
    label: &'static str,
    store: &dyn StorageBackend,
    count: u32,
) -> StoreResult<Vec<BenchRow>> {
    let mut rows = Vec::with_capacity(5);

    // 1. Sequential put of session-sized JSON documents
    let t_put = Instant::now();
    for i in 0..count {
        let key = format!("sess-bench-{i:04}");
        let val = sample_session_payload(i);
        store.put(tables::SESSIONS, black_box(&key), black_box(&val))?;
    }
    rows.push(BenchRow {
        backend: label,
        workload: "put_sessions",
        ops: count,
        elapsed: t_put.elapsed(),
    });

    // 2. Point get across populated B+tree / map
    let t_get = Instant::now();
    for i in 0..count {
        let key = format!("sess-bench-{i:04}");
        let got = store.get(tables::SESSIONS, black_box(&key))?;
        black_box(got);
    }
    rows.push(BenchRow {
        backend: label,
        workload: "get_sessions",
        ops: count,
        elapsed: t_get.elapsed(),
    });

    // 3. Sorted key listing
    let list_iters = (count / 5).max(5);
    let t_list = Instant::now();
    for _ in 0..list_iters {
        let keys = store.list(tables::SESSIONS)?;
        black_box(keys.len());
    }
    rows.push(BenchRow {
        backend: label,
        workload: "list_sessions",
        ops: list_iters,
        elapsed: t_list.elapsed(),
    });

    // 4. Single-key hot update (verifies O(log N) CoW B+tree update vs full rewrite)
    let update_payload = sample_session_payload(9999);
    let t_upd = Instant::now();
    for _ in 0..count {
        store.put(
            tables::UI_PREFS,
            black_box("v2.activeTheme"),
            black_box(&update_payload),
        )?;
    }
    rows.push(BenchRow {
        backend: label,
        workload: "overwrite_hot_key",
        ops: count,
        elapsed: t_upd.elapsed(),
    });

    // 5. Delete half the keys
    let del_ops = (count / 2).max(1);
    let t_del = Instant::now();
    for i in 0..del_ops {
        let key = format!("sess-bench-{i:04}");
        store.del(tables::SESSIONS, black_box(&key))?;
    }
    rows.push(BenchRow {
        backend: label,
        workload: "del_sessions",
        ops: del_ops,
        elapsed: t_del.elapsed(),
    });

    Ok(rows)
}

fn run_all(quick: bool) -> Result<(), String> {
    let mem_count: u32 = if quick { 25 } else { 200 };
    // Native disk commits issue OS fsync per write txn; keep default count fast & realistic
    let disk_count: u32 = if quick { 10 } else { 40 };

    let mut all_rows = Vec::new();

    let mem_store = MemoryStore::new();
    let mem_rows =
        run_backend_suite("MemoryStore", &mem_store, mem_count).map_err(|e| e.to_string())?;
    all_rows.extend(mem_rows);

    let redb_ram = RedbStore::open_in_memory().map_err(|e| e.to_string())?;
    let ram_rows =
        run_backend_suite("RedbStore(RAM)", &redb_ram, mem_count).map_err(|e| e.to_string())?;
    all_rows.extend(ram_rows);

    let dir = tempdir().map_err(|e| e.to_string())?;
    let db_path = dir.path().join("bench-store.redb");
    let redb_disk = RedbStore::open_native(&db_path).map_err(|e| e.to_string())?;
    let disk_rows =
        run_backend_suite("RedbStore(Disk)", &redb_disk, disk_count).map_err(|e| e.to_string())?;
    all_rows.extend(disk_rows);

    println!(
        "{:<18} {:<20} {:>8} {:>12} {:>14}",
        "Backend", "Workload", "Ops", "us/op", "ops/sec"
    );
    for row in &all_rows {
        println!(
            "{:<18} {:<20} {:>8} {:>12.2} {:>14.0}",
            row.backend,
            row.workload,
            row.ops,
            row.us_per_op(),
            row.ops_per_sec()
        );
    }

    Ok(())
}

fn main() -> ExitCode {
    let quick = std::env::args().any(|a| a == "--quick" || a == "--test");
    match run_all(quick) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("store_bench error: {err}");
            ExitCode::from(1)
        }
    }
}
