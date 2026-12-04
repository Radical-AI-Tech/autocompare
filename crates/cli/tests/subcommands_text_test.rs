#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Subcommand integration tests covering text, folder, hex, merge, grammar,
//! VFS archive/URI folder comparisons, and FormatPluginRegistry pre-conversion.

use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_autocompare")
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/parity-harness/fixtures")
}

#[test]
fn test_text_subcommand_exit_codes_and_reports() {
    let fx = fixtures_dir();
    let tmp = tempdir().expect("tempdir");

    let html_report = tmp.path().join("report.html");
    let status = Command::new(bin_path())
        .args([
            "text",
            fx.join("t_left.txt").to_str().expect("path"),
            fx.join("t_right.txt").to_str().expect("path"),
            "--report",
            &format!("html:{}", html_report.display()),
        ])
        .status()
        .expect("exec");

    assert_eq!(status.code(), Some(1));
    assert!(html_report.exists());
    let html = std::fs::read_to_string(&html_report).expect("read");
    assert!(html.contains("<!DOCTYPE html>"));
    assert!(html.contains("alpha"));
    assert!(html.contains("beta"));
    assert!(html.contains("BETA"));

    let patch_report = tmp.path().join("diff.patch");
    let status_patch = Command::new(bin_path())
        .args([
            "text",
            fx.join("t_left.txt").to_str().expect("path"),
            fx.join("t_right.txt").to_str().expect("path"),
            "--report",
            &format!("patch:{}", patch_report.display()),
        ])
        .status()
        .expect("exec");
    assert_eq!(status_patch.code(), Some(1));
    assert!(patch_report.exists());
    let patch = std::fs::read_to_string(&patch_report).expect("read");
    assert!(patch.contains("@@ -1,3 +1,3 @@"));

    let txt_report = tmp.path().join("same.txt");
    let status_same = Command::new(bin_path())
        .args([
            "text",
            fx.join("t_same.txt").to_str().expect("path"),
            fx.join("t_same.txt").to_str().expect("path"),
            "--report",
            &format!("text:{}", txt_report.display()),
        ])
        .status()
        .expect("exec");

    assert_eq!(status_same.code(), Some(0));
    assert!(txt_report.exists());
    let txt = std::fs::read_to_string(&txt_report).expect("read");
    assert!(txt.contains("DIFF REPORT:"));

    let status_icase = Command::new(bin_path())
        .args([
            "text",
            fx.join("t_left.txt").to_str().expect("path"),
            fx.join("t_right.txt").to_str().expect("path"),
            "--ignore-case",
        ])
        .status()
        .expect("exec");
    assert_eq!(status_icase.code(), Some(0));
}

#[test]
fn test_folder_subcommand_exit_code_and_report() {
    let fx = fixtures_dir();
    let tmp = tempdir().expect("tempdir");

    let rep_file = tmp.path().join("folder.txt");
    let status = Command::new(bin_path())
        .args([
            "folder",
            fx.join("folder/left").to_str().expect("path"),
            fx.join("folder/right").to_str().expect("path"),
            "--report",
            &format!("text:{}", rep_file.display()),
        ])
        .status()
        .expect("exec");

    assert_eq!(status.code(), Some(1));
    assert!(rep_file.exists());
    let content = std::fs::read_to_string(&rep_file).expect("read");
    assert!(content.contains("extra.txt"));
}

#[test]
fn test_hex_subcommand_exit_code_and_report() {
    let fx = fixtures_dir();
    let tmp = tempdir().expect("tempdir");

    let rep_file = tmp.path().join("hex.txt");
    let status = Command::new(bin_path())
        .args([
            "hex",
            fx.join("h_left.bin").to_str().expect("path"),
            fx.join("h_right.bin").to_str().expect("path"),
            "--report",
            &format!("text:{}", rep_file.display()),
        ])
        .status()
        .expect("exec");

    assert_eq!(status.code(), Some(1));
    assert!(rep_file.exists());
    let content = std::fs::read_to_string(&rep_file).expect("read");
    assert!(content.contains("offset 0x00000001"));

    let status_same = Command::new(bin_path())
        .args([
            "hex",
            fx.join("h_left.bin").to_str().expect("path"),
            fx.join("h_left.bin").to_str().expect("path"),
        ])
        .status()
        .expect("exec");
    assert_eq!(status_same.code(), Some(0));
}

#[test]
fn test_merge_subcommand_exit_code_and_report() {
    let fx = fixtures_dir();
    let tmp = tempdir().expect("tempdir");

    let rep_file = tmp.path().join("merge.xml");
    let out_file = tmp.path().join("merged.txt");
    let status = Command::new(bin_path())
        .args([
            "merge",
            fx.join("m_base.txt").to_str().expect("path"),
            fx.join("m_left.txt").to_str().expect("path"),
            fx.join("m_right.txt").to_str().expect("path"),
            "--output",
            out_file.to_str().expect("path"),
            "--report",
            &format!("xml:{}", rep_file.display()),
        ])
        .status()
        .expect("exec");

    assert_eq!(status.code(), Some(1));
    assert!(rep_file.exists());
    assert!(out_file.exists());
    let xml = std::fs::read_to_string(&rep_file).expect("read");
    assert!(xml.contains("<?xml"));
    assert!(xml.contains("diff-report"));

    let status_clean = Command::new(bin_path())
        .args([
            "merge",
            fx.join("m_base.txt").to_str().expect("path"),
            fx.join("m_base.txt").to_str().expect("path"),
            fx.join("m_base.txt").to_str().expect("path"),
        ])
        .status()
        .expect("exec");
    assert_eq!(status_clean.code(), Some(0));
}

#[test]
fn test_text_subcommand_grammar_and_ignore_comments_flags() {
    let tmp = tempdir().expect("tempdir");

    let left_rs = tmp.path().join("left.rs");
    let right_rs = tmp.path().join("right.rs");
    std::fs::write(
        &left_rs,
        "pub fn compute() -> i32 {\n    let base = 42; // original comment\n    /* outer /* nested old */ end */\n    base\n}\n",
    )
    .expect("write left.rs");
    std::fs::write(
        &right_rs,
        "pub fn compute() -> i32 {\n    let base = 42; // updated comment\n    /* outer /* nested new */ end */\n    base\n}\n",
    )
    .expect("write right.rs");

    let status_raw = Command::new(bin_path())
        .args([
            "text",
            left_rs.to_str().expect("path"),
            right_rs.to_str().expect("path"),
        ])
        .status()
        .expect("exec raw");
    assert_eq!(status_raw.code(), Some(1));

    let status_auto_ignored = Command::new(bin_path())
        .args([
            "text",
            left_rs.to_str().expect("path"),
            right_rs.to_str().expect("path"),
            "--ignore-comments",
        ])
        .status()
        .expect("exec --ignore-comments");
    assert_eq!(status_auto_ignored.code(), Some(0));

    let left_sql_txt = tmp.path().join("query_left.txt");
    let right_sql_txt = tmp.path().join("query_right.txt");
    std::fs::write(
        &left_sql_txt,
        "SELECT id, total FROM orders -- v1 query\nWHERE active = 1; /* old hint */\n",
    )
    .expect("write query_left.txt");
    std::fs::write(
        &right_sql_txt,
        "SELECT id, total FROM orders -- v2 query\nWHERE active = 1; /* new hint */\n",
    )
    .expect("write query_right.txt");

    let status_txt_no_grammar = Command::new(bin_path())
        .args([
            "text",
            left_sql_txt.to_str().expect("path"),
            right_sql_txt.to_str().expect("path"),
            "--ignore-comments",
        ])
        .status()
        .expect("exec txt without grammar");
    assert_eq!(status_txt_no_grammar.code(), Some(1));

    let status_sql_grammar = Command::new(bin_path())
        .args([
            "text",
            left_sql_txt.to_str().expect("path"),
            right_sql_txt.to_str().expect("path"),
            "-g",
            "sql",
            "--ignore-comments",
        ])
        .status()
        .expect("exec -g sql --ignore-comments");
    assert_eq!(status_sql_grammar.code(), Some(0));

    let status_unknown = Command::new(bin_path())
        .args([
            "text",
            left_rs.to_str().expect("path"),
            right_rs.to_str().expect("path"),
            "--grammar",
            "nonexistent-lang",
            "--ignore-comments",
        ])
        .status()
        .expect("exec unknown grammar");
    assert_eq!(status_unknown.code(), Some(2));
}

#[test]
fn test_folder_subcommand_vfs_archives_snapshots_and_subpath_uris() {
    let tmp = tempdir().expect("tempdir");
    let p_same = autocompare_vfs::VfsPath::new("pkg/same.txt").expect("same path");
    let p_extra = autocompare_vfs::VfsPath::new("pkg/extra.txt").expect("extra path");

    let left_zip = tmp.path().join("left.zip");
    let right_tgz = tmp.path().join("right.tar.gz");
    let same_tgz = tmp.path().join("same.tar.gz");

    let z1 = autocompare_vfs::create_zip_archive(&[(&p_same, b"v1\n" as &[u8])]).expect("zip");
    let tgz_diff = autocompare_vfs::create_tar_gz_archive(&[
        (&p_same, b"v1\n" as &[u8]),
        (&p_extra, b"added\n" as &[u8]),
    ])
    .expect("tgz diff");
    let tgz_same =
        autocompare_vfs::create_tar_gz_archive(&[(&p_same, b"v1\n" as &[u8])]).expect("tgz same");

    std::fs::write(&left_zip, z1).expect("write zip");
    std::fs::write(&right_tgz, tgz_diff).expect("write right tgz");
    std::fs::write(&same_tgz, tgz_same).expect("write same tgz");

    // 1. Zip vs identical Tar.gz with --content -> exit code 0
    let status_equal = Command::new(bin_path())
        .args([
            "folder",
            left_zip.to_str().expect("path"),
            same_tgz.to_str().expect("path"),
            "--content",
        ])
        .status()
        .expect("exec zip vs same tgz");
    assert_eq!(status_equal.code(), Some(0));

    // 2. Scoped zip://...#pkg vs tar://...#pkg with extra file -> exit code 1
    let rep_path = tmp.path().join("vfs-folder.txt");
    let status_diff = Command::new(bin_path())
        .args([
            "folder",
            &format!("zip://{}#pkg", left_zip.display()),
            &format!("tar://{}#pkg", right_tgz.display()),
            "--content",
            "--report",
            &format!("text:{}", rep_path.display()),
        ])
        .status()
        .expect("exec scoped zip vs tgz");
    assert_eq!(status_diff.code(), Some(1));
    let rep_text = std::fs::read_to_string(&rep_path).expect("read report");
    assert!(rep_text.contains("extra.txt"));

    // 3. With `--masks "-extra.txt"`, extra.txt is masked out -> exit code 0
    let status_masked = Command::new(bin_path())
        .args([
            "folder",
            &format!("zip://{}#pkg", left_zip.display()),
            &format!("tar://{}#pkg", right_tgz.display()),
            "--content",
            "--masks",
            "-extra.txt",
        ])
        .status()
        .expect("exec masked");
    assert_eq!(status_masked.code(), Some(0));

    // 4. Snapshot (.bcss) vs local directory comparison
    let src_dir = tmp.path().join("src_dir");
    std::fs::create_dir_all(&src_dir).expect("create src_dir");
    std::fs::write(src_dir.join("same.txt"), b"v1\n").expect("write same.txt");
    let local_fs = autocompare_vfs::LocalFs::new(&src_dir).expect("local fs");
    let doc =
        autocompare_vfs::create_snapshot(&local_fs, &autocompare_vfs::VfsPath::root(), "src", None)
            .expect("capture bcss");
    let snap = autocompare_vfs::SnapshotFs::new(doc).expect("snapshot fs");
    let bcss_path = tmp.path().join("snap.bcss");
    snap.save_compressed_file(&bcss_path).expect("save bcss");

    let status_bcss = Command::new(bin_path())
        .args([
            "folder",
            bcss_path.to_str().expect("bcss"),
            src_dir.to_str().expect("dir"),
            "--content",
        ])
        .status()
        .expect("exec bcss vs dir");
    assert_eq!(status_bcss.code(), Some(0));
}

#[test]
fn test_text_subcommand_convert_and_formats_config_flags() {
    let tmp = tempdir().expect("tempdir");

    let left_json = tmp.path().join("left.json");
    let right_json = tmp.path().join("right.json");
    std::fs::write(&left_json, "{\"z\":1,\"a\":{\"y\":2,\"x\":3}}\n").expect("write left json");
    std::fs::write(
        &right_json,
        "{\n  \"a\": {\n    \"x\": 3,\n    \"y\": 2\n  },\n  \"z\": 1\n}\n",
    )
    .expect("write right json");

    // Without --convert, raw JSON lines differ -> exit code 1
    let raw_status = Command::new(bin_path())
        .args([
            "text",
            left_json.to_str().expect("left"),
            right_json.to_str().expect("right"),
        ])
        .status()
        .expect("exec raw json");
    assert_eq!(raw_status.code(), Some(1));

    // With `-c` (`--convert`), CanonicalJsonPlugin normalizes key order & formatting -> exit code 0
    let converted_status = Command::new(bin_path())
        .args([
            "text",
            left_json.to_str().expect("left"),
            right_json.to_str().expect("right"),
            "-c",
        ])
        .status()
        .expect("exec -c json");
    assert_eq!(converted_status.code(), Some(0));

    // Custom TOML format rule via `--formats-config` on `.arb` files
    let cfg_toml = tmp.path().join("formats.toml");
    std::fs::write(
        &cfg_toml,
        "[[format]]\nname = \"ARB Bundle\"\nextensions = [\"arb\"]\nkind = \"canonical_json\"\n",
    )
    .expect("write formats.toml");
    let left_arb = tmp.path().join("en.arb");
    let right_arb = tmp.path().join("en_copy.arb");
    std::fs::write(&left_arb, "{\"title\":\"Hello\",\"app\":\"AutoCompare\"}\n")
        .expect("write left arb");
    std::fs::write(
        &right_arb,
        "{\"app\":\"AutoCompare\",\"title\":\"Hello\"}\n",
    )
    .expect("write right arb");

    let arb_status = Command::new(bin_path())
        .args([
            "text",
            left_arb.to_str().expect("left arb"),
            right_arb.to_str().expect("right arb"),
            "--convert",
            "--formats-config",
            cfg_toml.to_str().expect("cfg"),
        ])
        .status()
        .expect("exec --formats-config");
    assert_eq!(arb_status.code(), Some(0));
}
