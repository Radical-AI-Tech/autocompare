//! Regression tests ensuring local file reads across compare modalities enforce byte caps.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs::File;

use autocompare_compare::{
    Error, HexAlignment, MAX_VFS_TEXT_FILE_BYTES, PictureOptions, TableOptions, TextOptions,
    compare_audio_files, compare_binary_files_aligned, compare_picture_files, compare_table_files,
    compare_text_files, load_lines,
};
use common::{cleanup, temp_root, write};

#[test]
fn local_modality_file_loads_reject_oversized_files() {
    let dir = temp_root();
    let big = dir.join("oversized.dat");
    let ok = dir.join("small.dat");
    write(&ok, "ok\n");

    let f = File::create(&big).expect("create sparse file");
    f.set_len(MAX_VFS_TEXT_FILE_BYTES + 1)
        .expect("set sparse length");

    assert!(matches!(load_lines(&big), Err(Error::Unsupported { .. })));
    assert!(matches!(
        compare_text_files(&big, &ok, &TextOptions::default()),
        Err(Error::Unsupported { .. })
    ));
    assert!(matches!(
        compare_table_files(&big, &ok, &TableOptions::default()),
        Err(Error::Unsupported { .. })
    ));
    assert!(matches!(
        compare_picture_files(&big, &ok, &PictureOptions::default()),
        Err(Error::Unsupported { .. })
    ));
    assert!(matches!(
        compare_audio_files(&big, &ok),
        Err(Error::Unsupported { .. })
    ));

    let hex_big = dir.join("oversized_hex.bin");
    let hf = File::create(&hex_big).expect("create sparse hex file");
    hf.set_len(16 * 1024 * 1024 + 1)
        .expect("set sparse hex length");
    assert!(matches!(
        compare_binary_files_aligned(&hex_big, &ok, 4, HexAlignment::Fast),
        Err(Error::Unsupported { .. })
    ));

    cleanup(&dir);
}
