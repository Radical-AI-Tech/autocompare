//! Domain-level benchmark suite for [`autocompare_sessions::SessionStore`] over
//! [`autocompare_store_api::MemoryStore`].
//!
//! Run with:
//! - `cargo bench --offline -p autocompare-sessions`
//! - `cargo bench --offline -p autocompare-sessions -- --quick`

#![forbid(unsafe_code)]

use std::hint::black_box;
use std::process::ExitCode;
use std::time::Instant;

use autocompare_sessions::{
    AppSettings, SessionDocument, SessionEventKind, SessionEventLog, SessionStore, SessionTab,
    kv_get_in, kv_put_in,
};
use autocompare_store_api::MemoryStore;

fn run_bench(quick: bool) -> Result<(), String> {
    let count: u32 = if quick { 25 } else { 200 };
    let store = SessionStore::new(Box::new(MemoryStore::new()));

    let doc = SessionDocument::with_tabs(vec![
        SessionTab::new_text("t1", "Engine Diff", "/left/lib.rs", "/right/lib.rs"),
        SessionTab::new_folder("t2", "Src Tree", "/left/src", "/right/src"),
    ])
    .with_name("Benchmark Workspace");

    let t_save = Instant::now();
    for i in 0..count {
        let id = format!("sess-{i:04}");
        store
            .save_session(black_box(&id), black_box(&doc))
            .map_err(|e| e.to_string())?;
    }
    let save_us = (t_save.elapsed().as_secs_f64() * 1_000_000.0) / f64::from(count);

    let t_load = Instant::now();
    for i in 0..count {
        let id = format!("sess-{i:04}");
        let loaded = store
            .load_session(black_box(&id))
            .map_err(|e| e.to_string())?;
        black_box(loaded.tabs.len());
    }
    let load_us = (t_load.elapsed().as_secs_f64() * 1_000_000.0) / f64::from(count);

    let list_iters = (count / 5).max(5);
    let t_list = Instant::now();
    for _ in 0..list_iters {
        let entries = store.list_sessions();
        black_box(entries.len());
    }
    let list_us = (t_list.elapsed().as_secs_f64() * 1_000_000.0) / f64::from(list_iters);

    let mut event_log = SessionEventLog::new("sess-0000");
    let t_events = Instant::now();
    for i in 0..count {
        event_log.append(SessionEventKind::PathsChanged {
            left: format!("/left/{i}.rs"),
            right: format!("/right/{i}.rs"),
            base: None,
        });
    }
    store
        .save_event_log(&event_log)
        .map_err(|e| e.to_string())?;
    let replayed = store
        .load_event_log("sess-0000")
        .map_err(|e| e.to_string())?
        .replay();
    black_box(replayed.left);
    let events_us = (t_events.elapsed().as_secs_f64() * 1_000_000.0) / f64::from(count);

    let settings = AppSettings {
        keymap: "vim".to_string(),
        ..AppSettings::default()
    };
    store.save_settings(&settings).map_err(|e| e.to_string())?;

    let t_kv = Instant::now();
    for i in 0..count {
        let key = format!("pref.{i:04}");
        kv_put_in(store.backend(), "ui_prefs", &key, "true").map_err(|e| e.to_string())?;
        let val = kv_get_in(store.backend(), "ui_prefs", &key).map_err(|e| e.to_string())?;
        black_box(val);
    }
    let kv_us = (t_kv.elapsed().as_secs_f64() * 1_000_000.0) / f64::from(count);

    println!(
        "{:<24} {:>8} {:>12}",
        "SessionStore Workload", "Ops", "us/op"
    );
    println!("{:<24} {:>8} {:>12.2}", "save_session", count, save_us);
    println!("{:<24} {:>8} {:>12.2}", "load_session", count, load_us);
    println!(
        "{:<24} {:>8} {:>12.2}",
        "list_sessions", list_iters, list_us
    );
    println!(
        "{:<24} {:>8} {:>12.2}",
        "event_log_roundtrip", count, events_us
    );
    println!("{:<24} {:>8} {:>12.2}", "scoped_kv_put_get", count, kv_us);

    Ok(())
}

fn main() -> ExitCode {
    let quick = std::env::args().any(|a| a == "--quick" || a == "--test");
    match run_bench(quick) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("session_store_bench error: {err}");
            ExitCode::from(1)
        }
    }
}
