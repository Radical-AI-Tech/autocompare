//! Integration tests for VFS archive `#subpath` stream reads across table, binary/hex,
//! picture, and audio comparisons, plus external `autocompare.formats.toml` loading.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use autocompare_compare::{
    AudioTolerance, HexAlignment, PictureOptions, TableKeyOptions, TableOptions,
    compare_audio_uris_with_vfs, compare_binary_files_aligned, compare_binary_uris_with_vfs,
    compare_picture_uris_with_vfs, compare_table_uris_by_key_with_vfs, compare_table_uris_with_vfs,
    read_effective_formats_toml_from_paths,
};
use autocompare_diff::Op;
use autocompare_vfs::{
    VfsPath, create_tar_gz_archive, create_zip_archive, default_vfs_plugin_registry,
};

/// Minimal valid 1x1 RGB PNG image encoder for test fixtures.
fn encode_1x1_rgb_png(r: u8, g: u8, b: u8) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn write_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &byte in data {
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        (b << 16) | a
    }

    let raw = [0u8, r, g, b];
    let mut zlib = vec![0x78, 0x01, 0x01, 0x04, 0x00, 0xFB, 0xFF];
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let ihdr = [
        0, 0, 0, 1, // width = 1
        0, 0, 0, 1, // height = 1
        8, // bit depth = 8
        2, // color type = RGB
        0, 0, 0,
    ];
    write_chunk(&mut png, b"IHDR", &ihdr);
    write_chunk(&mut png, b"IDAT", &zlib);
    write_chunk(&mut png, b"IEND", &[]);
    png
}

/// Minimal valid 16-bit mono PCM WAV encoder for test fixtures.
fn encode_pcm16_mono_wav(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let data_bytes_len = (samples.len() * 2) as u32;
    let riff_len = 36u32 + data_bytes_len;
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity((44 + data_bytes_len) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes_len.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[test]
fn vfs_streams_csv_binary_png_and_wav_across_zip_and_tar_gz_archives() {
    let dir = std::env::temp_dir().join(format!("vfs-multi-stream-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");

    let csv_vp = VfsPath::new("data/metrics.csv").expect("csv path");
    let bin_vp = VfsPath::new("bin/firmware.bin").expect("bin path");
    let png_vp = VfsPath::new("img/icon.png").expect("png path");
    let wav_vp = VfsPath::new("audio/tone.wav").expect("wav path");

    let left_bin = vec![0xAAu8; 70_000];
    let mut right_bin = left_bin.clone();
    right_bin[65_540] = 0x55;

    let left_png = encode_1x1_rgb_png(10, 20, 30);
    let right_png = encode_1x1_rgb_png(250, 20, 30);

    let left_wav = encode_pcm16_mono_wav(8_000, &[0, 1000, -1000, 500]);
    let right_wav = encode_pcm16_mono_wav(8_000, &[0, 1002, -1000, 500]);

    let zip_path = dir.join("left_bundle.zip");
    let zip_bytes = create_zip_archive(&[
        (&csv_vp, b"id,score\nalpha,10\nbeta,20\n"),
        (&bin_vp, &left_bin),
        (&png_vp, &left_png),
        (&wav_vp, &left_wav),
    ])
    .expect("create zip");
    std::fs::write(&zip_path, zip_bytes).expect("write zip");

    let tar_path = dir.join("right_bundle.tar.gz");
    let tar_bytes = create_tar_gz_archive(&[
        (&csv_vp, b"id,score\nalpha,10\nbeta,25\n"),
        (&bin_vp, &right_bin),
        (&png_vp, &right_png),
        (&wav_vp, &right_wav),
    ])
    .expect("create tar.gz");
    std::fs::write(&tar_path, tar_bytes).expect("write tar.gz");

    let vfs = default_vfs_plugin_registry();

    // 1. Table compare (plain + key-aligned) over zip:// and tar://
    let left_csv_uri = format!("zip://{}#data/metrics.csv", zip_path.display());
    let right_csv_uri = format!("tar://{}#data/metrics.csv", tar_path.display());
    let tbl_cmp = compare_table_uris_with_vfs(
        &vfs,
        &left_csv_uri,
        &right_csv_uri,
        &TableOptions::default(),
    )
    .expect("table vfs compare");
    assert_eq!(
        tbl_cmp.header_l,
        vec!["id".to_string(), "score".to_string()]
    );
    assert!(
        !tbl_cmp
            .script
            .ops
            .iter()
            .all(|op| matches!(op, Op::Equal { .. }))
    );

    let key_cmp = compare_table_uris_by_key_with_vfs(
        &vfs,
        &left_csv_uri,
        &right_csv_uri,
        &TableOptions::default(),
        &TableKeyOptions {
            key_columns: vec![0],
            ignore_case: true,
            trim_space: true,
            numeric_tolerance: Some(10.0),
        },
    )
    .expect("table key vfs compare");
    assert_eq!(key_cmp.diff.row_diffs.len(), 2);

    // 2. Binary / Hex compare (64 KiB+ forward stream + aligned mode)
    let left_bin_uri = format!("{}#bin/firmware.bin", zip_path.display());
    let right_bin_uri = format!("tar://{}#bin/firmware.bin", tar_path.display());
    let bin_cmp = compare_binary_uris_with_vfs(&vfs, &left_bin_uri, &right_bin_uri, 8)
        .expect("binary vfs compare");
    assert_eq!(bin_cmp.left_size, 70_000);
    assert_eq!(bin_cmp.first_diff, Some(65_540));
    assert_eq!(bin_cmp.hunks.len(), 1);
    assert_eq!(bin_cmp.hunks[0].offset, 65_540);

    let aligned_cmp = compare_binary_files_aligned(
        std::path::Path::new(&left_bin_uri),
        std::path::Path::new(&right_bin_uri),
        8,
        HexAlignment::Fast,
    )
    .expect("aligned binary vfs compare");
    assert_eq!(aligned_cmp.first_diff, Some(65_540));

    // 3. Picture compare over zip:// and tar://
    let left_png_uri = format!("zip://{}#img/icon.png", zip_path.display());
    let right_png_uri = format!("tar://{}#img/icon.png", tar_path.display());
    let pic_cmp = compare_picture_uris_with_vfs(
        &vfs,
        &left_png_uri,
        &right_png_uri,
        &PictureOptions::default(),
    )
    .expect("picture vfs compare");
    assert_eq!(pic_cmp.diff.width_l, 1);
    assert_eq!(pic_cmp.diff.height_l, 1);
    assert_eq!(pic_cmp.diff.differing, 1);

    // 4. Audio compare over zip:// and tar://
    let left_wav_uri = format!("zip://{}#audio/tone.wav", zip_path.display());
    let right_wav_uri = format!("tar://{}#audio/tone.wav", tar_path.display());
    let aud_strict = compare_audio_uris_with_vfs(
        &vfs,
        &left_wav_uri,
        &right_wav_uri,
        &AudioTolerance::default(),
    )
    .expect("audio strict vfs compare");
    assert!(!aud_strict.diff.config_mismatch);
    assert!(!aud_strict.diff.identical);

    let aud_tolerant = compare_audio_uris_with_vfs(
        &vfs,
        &left_wav_uri,
        &right_wav_uri,
        &AudioTolerance {
            amplitude_tolerance: 0.001,
        },
    )
    .expect("audio tolerant vfs compare");
    assert!(aud_tolerant.diff.identical);

    // 5. External autocompare.formats.toml reader precedence + invalid fallback warning
    let low_toml = dir.join("low.formats.toml");
    let high_toml = dir.join("high.formats.toml");
    std::fs::write(
        &low_toml,
        "[[format]]\nname = \"Low Rule\"\nextensions = [\"cfg\"]\nkind = \"normalize_eol\"\nstrip_trailing_whitespace = true\n",
    )
    .expect("write low toml");
    std::fs::write(&high_toml, "not_before_header = true\n").expect("write broken high toml");

    let (loaded, warnings) =
        read_effective_formats_toml_from_paths(&[low_toml.clone(), high_toml.clone()]);
    assert_eq!(warnings.len(), 1);
    let (source_path, raw_toml) = loaded.expect("fallback valid toml");
    assert_eq!(source_path, low_toml);
    assert!(raw_toml.contains("Low Rule"));

    let _ = std::fs::remove_dir_all(&dir);
}
