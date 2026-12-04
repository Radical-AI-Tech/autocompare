//! Folder-tree comparison over any [`Vfs`] pair (LocalFs, Zip, TarGz, `.bcss` snapshots, and `#subpath` URIs).
//!
//! Same verdicts as the path walk in [`crate::folder`]: missing on one
//! side is `LeftOnly`/`RightOnly`, both-dirs walk on, both-files follow
//! the size, then content or mtime rules, mixed kinds are `Different`.
//! Symlinks are never followed and never byte-compared; a child whose
//! stat fails keeps a lenient fallback entry instead of failing the
//! walk, while a failed directory listing is a hard error like the
//! path walk. Depth limiting is honest: a cut directory marks the
//! result truncated only when it really has a child.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use autocompare_vfs::{Vfs, VfsError, VfsPath, VfsPluginRegistry, default_vfs_plugin_registry};

use crate::folder::{FileMasks, glob_match, masks_allow, parse_file_masks};
use crate::{Error, FolderComparison, FolderEntry, FolderOptions, FolderStatus, NodeInfo, Result};

/// Streaming chunk size for VFS byte equality.
const CHUNK: usize = 64 * 1024;

/// Compares two folder paths, archives (`.zip`, `.tar.gz`, `.tgz`, `.tar`),
/// `.bcss` snapshots, or `scheme://target[#subpath]` URIs using the default
/// built-in [`VfsPluginRegistry`].
pub fn compare_folder_uris(
    left: &str,
    right: &str,
    opts: &FolderOptions,
) -> Result<FolderComparison> {
    let vfs_reg = default_vfs_plugin_registry();
    compare_folder_uris_with_vfs(&vfs_reg, left, right, opts, None)
}

/// Compares two folder paths, archives, snapshots, or `scheme://target[#subpath]`
/// URIs using an explicitly injected [`VfsPluginRegistry`].
///
/// Plain local directory pairs take the direct filesystem walk in [`crate::folder`];
/// any archive extension, explicit `scheme://`, or `#subpath` fragment routes
/// both sides through [`VfsPluginRegistry::open_scoped`].
pub fn compare_folder_uris_with_vfs(
    vfs_reg: &VfsPluginRegistry,
    left: &str,
    right: &str,
    opts: &FolderOptions,
    cancel: Option<&AtomicBool>,
) -> Result<FolderComparison> {
    if !vfs_reg.is_virtual_or_scoped_uri(left) && !vfs_reg.is_virtual_or_scoped_uri(right) {
        let lp = Path::new(left);
        let rp = Path::new(right);
        return match cancel {
            Some(c) => crate::folder::compare_folders_cancellable(lp, rp, opts, c),
            None => crate::folder::compare_folders(lp, rp, opts),
        };
    }

    let left_vfs = vfs_reg
        .open_scoped(left)
        .map_err(|e| map_vfs_error(e, left))?;
    let right_vfs = vfs_reg
        .open_scoped(right)
        .map_err(|e| map_vfs_error(e, right))?;
    compare_vfs_folders_cancellable(&*left_vfs, &*right_vfs, opts, cancel)
}

/// Compares two virtual-filesystem trees from their roots.
pub fn compare_vfs_folders(
    left: &dyn Vfs,
    right: &dyn Vfs,
    opts: &FolderOptions,
) -> Result<FolderComparison> {
    compare_vfs_folders_cancellable(left, right, opts, None)
}

/// Compares two virtual-filesystem trees with cancellation support.
pub fn compare_vfs_folders_cancellable(
    left: &dyn Vfs,
    right: &dyn Vfs,
    opts: &FolderOptions,
    cancel: Option<&AtomicBool>,
) -> Result<FolderComparison> {
    require_vfs_dir(left, "left")?;
    require_vfs_dir(right, "right")?;

    let mut entries: Vec<FolderEntry> = Vec::new();
    let mut truncated = false;
    let masks = parse_file_masks(opts.masks.as_deref());
    let mut stack: Vec<WalkNode> = Vec::new();
    stack.push(WalkNode {
        rel: VfsPath::root(),
        left: true,
        right: true,
        depth: 0,
    });

    while let Some(node) = stack.pop() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Error::Cancelled);
        }
        let child_depth = match node.depth.checked_add(1) {
            Some(cd) if cd <= opts.depth_limit => cd,
            _ => {
                if has_any_vfs_child(left, &node, true)? || has_any_vfs_child(right, &node, false)?
                {
                    truncated = true;
                }
                continue;
            }
        };

        let left_children = match node.left {
            true => Some(list_vfs_children(left, &node.rel, opts)?),
            false => None,
        };
        let right_children = match node.right {
            true => Some(list_vfs_children(right, &node.rel, opts)?),
            false => None,
        };

        match (left_children, right_children) {
            (Some(lc), Some(rc)) => {
                let (pairs, left_only, right_only) =
                    pair_vfs_children(&lc, &rc, opts.case_insensitive);
                for (lchild, rchild) in pairs {
                    let rel = join_child(&node.rel, &lchild.name);
                    classify_vfs_pair(
                        left,
                        right,
                        lchild,
                        rchild,
                        rel,
                        child_depth,
                        opts,
                        &masks,
                        &mut entries,
                        &mut stack,
                        cancel,
                    )?;
                }
                for child in left_only {
                    let rel = join_child(&node.rel, &child.name);
                    one_sided_vfs(
                        child,
                        true,
                        rel,
                        child_depth,
                        opts,
                        &masks,
                        &mut entries,
                        &mut stack,
                    );
                }
                for child in right_only {
                    let rel = join_child(&node.rel, &child.name);
                    one_sided_vfs(
                        child,
                        false,
                        rel,
                        child_depth,
                        opts,
                        &masks,
                        &mut entries,
                        &mut stack,
                    );
                }
            }
            (Some(lc), None) => {
                for child in &lc {
                    let rel = join_child(&node.rel, &child.name);
                    one_sided_vfs(
                        child,
                        true,
                        rel,
                        child_depth,
                        opts,
                        &masks,
                        &mut entries,
                        &mut stack,
                    );
                }
            }
            (None, Some(rc)) => {
                for child in &rc {
                    let rel = join_child(&node.rel, &child.name);
                    one_sided_vfs(
                        child,
                        false,
                        rel,
                        child_depth,
                        opts,
                        &masks,
                        &mut entries,
                        &mut stack,
                    );
                }
            }
            (None, None) => {}
        }
    }

    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(FolderComparison { entries, truncated })
}

/// A directory pair (or one-sided directory) pending the walk.
struct WalkNode {
    /// Virtual path of the directory; root for the compared roots.
    rel: VfsPath,
    /// Whether the directory exists on the left side.
    left: bool,
    /// Whether the directory exists on the right side.
    right: bool,
    depth: usize,
}

/// A named child seen through one VFS.
struct VfsChild {
    name: String,
    path: VfsPath,
    is_dir: bool,
    is_symlink: bool,
    info: NodeInfo,
    /// The real mtime when the VFS provides one.
    mtime: Option<SystemTime>,
    /// Optional pre-computed CRC32 checksum (used for metadata-only snapshots like `.bcss`).
    crc32: Option<u32>,
}

/// Metadata summary reused from a listed child without a second stat.
fn child_summary(entry: &autocompare_vfs::VfsEntry) -> VfsChild {
    let meta = &entry.meta;
    VfsChild {
        name: entry.name.clone(),
        path: entry.path.clone(),
        is_dir: meta.is_dir,
        is_symlink: meta.is_symlink,
        info: NodeInfo {
            size: if meta.is_dir { 0 } else { meta.len },
            modified: meta.modified.unwrap_or(UNIX_EPOCH),
        },
        mtime: meta.modified,
        crc32: meta.crc32,
    }
}

/// Verifies that a VFS root exists and is a directory.
fn require_vfs_dir(fs: &dyn Vfs, side: &str) -> Result<()> {
    match fs.stat(&VfsPath::root()) {
        Ok(meta) if meta.is_dir => Ok(()),
        Ok(_) => Err(Error::Missing {
            path: side.to_owned(),
        }),
        Err(e) => Err(map_vfs_error(e, side)),
    }
}

/// Maps a VFS error to a comparison error, keeping plain-English text.
fn map_vfs_error(err: autocompare_vfs::VfsError, path: &str) -> Error {
    use autocompare_vfs::VfsError as E;
    match err {
        E::NotFound(_) => Error::Missing {
            path: path.to_owned(),
        },
        E::NotADirectory(_) => Error::Missing {
            path: path.to_owned(),
        },
        E::Io(source) => Error::Io {
            path: path.to_owned(),
            source,
        },
        other => Error::Io {
            path: path.to_owned(),
            source: std::io::Error::other(other.to_string()),
        },
    }
}

/// Lists the direct children of `dir`, applying include/exclude name
/// filters and sorting by name for determinism.
fn list_vfs_children(fs: &dyn Vfs, dir: &VfsPath, opts: &FolderOptions) -> Result<Vec<VfsChild>> {
    let shown = if dir.is_root() {
        "/".to_owned()
    } else {
        dir.as_str().to_owned()
    };
    let listed = fs.list_dir(dir).map_err(|e| map_vfs_error(e, &shown))?;
    let mut children = Vec::new();
    for entry in &listed {
        if let Some(pattern) = opts.exclude.as_deref()
            && glob_match(&entry.name, pattern)
        {
            continue;
        }
        if let Some(pattern) = opts.include.as_deref()
            && !glob_match(&entry.name, pattern)
        {
            continue;
        }
        children.push(child_summary(entry));
    }
    children.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(children)
}

/// Pairs children of the two sides by name: an exact-name pass first,
/// then a lowercased pass when `case_insensitive` is set.
fn pair_vfs_children<'a>(
    left: &'a [VfsChild],
    right: &'a [VfsChild],
    case_insensitive: bool,
) -> (
    Vec<(&'a VfsChild, &'a VfsChild)>,
    Vec<&'a VfsChild>,
    Vec<&'a VfsChild>,
) {
    let mut pairs: Vec<(&'a VfsChild, &'a VfsChild)> = Vec::new();
    let mut left_matched: BTreeSet<usize> = BTreeSet::new();

    let mut right_exact: BTreeMap<&str, VecDeque<&'a VfsChild>> = BTreeMap::new();
    for child in right {
        right_exact
            .entry(child.name.as_str())
            .or_default()
            .push_back(child);
    }

    for (i, lc) in left.iter().enumerate() {
        if let Some(rc) = right_exact
            .get_mut(lc.name.as_str())
            .and_then(VecDeque::pop_front)
        {
            pairs.push((lc, rc));
            left_matched.insert(i);
        }
    }

    let mut right_ci: BTreeMap<String, VecDeque<&'a VfsChild>> = BTreeMap::new();
    let mut right_only: Vec<&'a VfsChild> = Vec::new();
    for (_, queue) in right_exact {
        for rc in queue {
            if case_insensitive {
                right_ci
                    .entry(rc.name.to_lowercase())
                    .or_default()
                    .push_back(rc);
            } else {
                right_only.push(rc);
            }
        }
    }

    if case_insensitive {
        for (i, lc) in left.iter().enumerate() {
            if left_matched.contains(&i) {
                continue;
            }
            let key = lc.name.to_lowercase();
            if let Some(rc) = right_ci.get_mut(&key).and_then(VecDeque::pop_front) {
                pairs.push((lc, rc));
                left_matched.insert(i);
            }
        }
        for (_, queue) in right_ci {
            right_only.extend(queue);
        }
    }

    let mut left_only: Vec<&'a VfsChild> = Vec::new();
    for (i, lc) in left.iter().enumerate() {
        if !left_matched.contains(&i) {
            left_only.push(lc);
        }
    }

    (pairs, left_only, right_only)
}

/// Classifies a paired node: both directories walk children, both
/// non-directories follow the file rules (size, then content or
/// mtime), mixed kinds are `Different`. File masks apply before any
/// verdict: a masked file pair is dropped, while a directory on either
/// side still descends so nested matches are not lost.
#[allow(clippy::too_many_arguments)]
fn classify_vfs_pair(
    left: &dyn Vfs,
    right: &dyn Vfs,
    lc: &VfsChild,
    rc: &VfsChild,
    rel: VfsPath,
    child_depth: usize,
    opts: &FolderOptions,
    masks: &FileMasks,
    entries: &mut Vec<FolderEntry>,
    stack: &mut Vec<WalkNode>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    let rel_path = rel.as_str().to_owned();
    // A masked file pair is dropped; a directory on either side still
    // descends so nested matches are not lost.
    let masked_out = (!lc.is_dir || !rc.is_dir)
        && !masks_allow(masks, &lc.name, &rel_path, opts.case_insensitive);
    if masked_out {
        if lc.is_dir {
            stack.push(WalkNode {
                rel: rel.clone(),
                left: true,
                right: false,
                depth: child_depth,
            });
        }
        if rc.is_dir {
            stack.push(WalkNode {
                rel,
                left: false,
                right: true,
                depth: child_depth,
            });
        }
        return Ok(());
    }
    let mut walk: Option<WalkNode> = None;
    let status;

    if lc.is_dir && rc.is_dir {
        status = newer_status(lc.mtime, rc.mtime);
        walk = Some(WalkNode {
            rel,
            left: true,
            right: true,
            depth: child_depth,
        });
    } else if !lc.is_dir && !rc.is_dir {
        if lc.info.size != rc.info.size {
            status = FolderStatus::Different;
        } else if opts.content_compare && !lc.is_symlink && !rc.is_symlink {
            status = match vfs_files_equal_status(left, lc, right, rc, cancel)? {
                Some(true) => FolderStatus::Same,
                Some(false) => FolderStatus::Different,
                None => newer_status(lc.mtime, rc.mtime),
            };
        } else {
            status = newer_status(lc.mtime, rc.mtime);
        }
    } else {
        status = FolderStatus::Different;
    }

    entries.push(FolderEntry {
        rel_path,
        is_dir: lc.is_dir,
        left: Some(lc.info),
        right: Some(rc.info),
        status,
    });
    if let Some(node) = walk {
        stack.push(node);
    }
    Ok(())
}

/// Records a one-sided node and walks it when it is a directory.
/// File masks apply before the entry is recorded: masked files are
/// dropped, while directories always pass so their matching children
/// still surface.
#[allow(clippy::too_many_arguments)]
fn one_sided_vfs(
    child: &VfsChild,
    on_left: bool,
    rel: VfsPath,
    child_depth: usize,
    opts: &FolderOptions,
    masks: &FileMasks,
    entries: &mut Vec<FolderEntry>,
    stack: &mut Vec<WalkNode>,
) {
    if !child.is_dir && !masks_allow(masks, &child.name, rel.as_str(), opts.case_insensitive) {
        return;
    }
    let rel_path = rel.as_str().to_owned();
    let (left_info, right_info, status) = if on_left {
        (Some(child.info), None, FolderStatus::LeftOnly)
    } else {
        (None, Some(child.info), FolderStatus::RightOnly)
    };
    if child.is_dir {
        stack.push(WalkNode {
            rel,
            left: on_left,
            right: !on_left,
            depth: child_depth,
        });
    }
    entries.push(FolderEntry {
        rel_path,
        is_dir: child.is_dir,
        left: left_info,
        right: right_info,
        status,
    });
}

fn update_crc32_ieee(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

fn resolve_vfs_crc32(
    fs: &dyn Vfs,
    child: &VfsChild,
    cancel: Option<&AtomicBool>,
) -> Result<Option<u32>> {
    if let Some(crc) = child.crc32 {
        return Ok(Some(crc));
    }
    let shown = child.path.as_str().to_owned();
    let mut reader = match fs.read_stream(&child.path, u64::MAX) {
        Ok(r) => r,
        Err(VfsError::UnsupportedFormat(_)) => return Ok(None),
        Err(e) => return Err(map_vfs_error(e, &shown)),
    };
    let mut buf = vec![0u8; CHUNK];
    let mut state: u32 = 0xFFFF_FFFF;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Error::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|e| Error::Io {
            path: shown.clone(),
            source: e,
        })?;
        if n == 0 {
            return Ok(Some(!state));
        }
        if let Some(slice) = buf.get(..n) {
            state = update_crc32_ieee(state, slice);
        }
    }
}

/// Streams two VFS files in chunks and reports byte equality (`Some(true)` / `Some(false)`).
///
/// When either side is a metadata-only container that returns
/// [`VfsError::UnsupportedFormat`] on `read_stream` (such as `.bcss` snapshots),
/// resolves CRC32 checksums on both sides (streaming the readable side if needed),
/// or returns `None` so the caller can fall back to modification-time comparison.
fn vfs_files_equal_status(
    left: &dyn Vfs,
    lc: &VfsChild,
    right: &dyn Vfs,
    rc: &VfsChild,
    cancel: Option<&AtomicBool>,
) -> Result<Option<bool>> {
    let shown_l = lc.path.as_str().to_owned();
    let shown_r = rc.path.as_str().to_owned();
    let mut lreader = match left.read_stream(&lc.path, u64::MAX) {
        Ok(r) => r,
        Err(VfsError::UnsupportedFormat(_)) => {
            let l_crc = resolve_vfs_crc32(left, lc, cancel)?;
            let r_crc = resolve_vfs_crc32(right, rc, cancel)?;
            return Ok(l_crc.zip(r_crc).map(|(a, b)| a == b));
        }
        Err(e) => return Err(map_vfs_error(e, &shown_l)),
    };
    let mut rreader = match right.read_stream(&rc.path, u64::MAX) {
        Ok(r) => r,
        Err(VfsError::UnsupportedFormat(_)) => {
            let l_crc = resolve_vfs_crc32(left, lc, cancel)?;
            let r_crc = resolve_vfs_crc32(right, rc, cancel)?;
            return Ok(l_crc.zip(r_crc).map(|(a, b)| a == b));
        }
        Err(e) => return Err(map_vfs_error(e, &shown_r)),
    };
    let mut lbuf = vec![0u8; CHUNK];
    let mut rbuf = vec![0u8; CHUNK];
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Error::Cancelled);
        }
        let llen = lreader.read(&mut lbuf).map_err(|e| Error::Io {
            path: shown_l.clone(),
            source: e,
        })?;
        let rlen = rreader.read(&mut rbuf).map_err(|e| Error::Io {
            path: shown_r.clone(),
            source: e,
        })?;
        if llen != rlen {
            return Ok(Some(false));
        }
        if llen == 0 {
            return Ok(Some(true));
        }
        if lbuf.get(..llen) != rbuf.get(..rlen) {
            return Ok(Some(false));
        }
    }
}

/// Whether the existing sides of a node have any child at all,
/// without walking deeper. Used at the depth cut.
fn has_any_vfs_child(fs: &dyn Vfs, node: &WalkNode, is_left: bool) -> Result<bool> {
    if (is_left && !node.left) || (!is_left && !node.right) {
        return Ok(false);
    }
    let shown = if node.rel.is_root() {
        "/".to_owned()
    } else {
        node.rel.as_str().to_owned()
    };
    let listed = fs
        .list_dir(&node.rel)
        .map_err(|e| map_vfs_error(e, &shown))?;
    Ok(!listed.is_empty())
}

/// Joins a child name onto a virtual directory path.
fn join_child(parent: &VfsPath, name: &str) -> VfsPath {
    if parent.is_root() {
        VfsPath::new(name).unwrap_or_else(|_| VfsPath::root())
    } else {
        parent.join(name).unwrap_or_else(|_| VfsPath::root())
    }
}

/// Strictly-newer comparison; equal times or missing information on
/// either side classify as `Same`.
fn newer_status(left: Option<SystemTime>, right: Option<SystemTime>) -> FolderStatus {
    match (left, right) {
        (Some(lt), Some(rt)) if lt > rt => FolderStatus::NewerLeft,
        (Some(lt), Some(rt)) if rt > lt => FolderStatus::NewerRight,
        _ => FolderStatus::Same,
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use autocompare_vfs::{
        LocalFs, SnapshotFs, create_snapshot, create_tar_gz_archive, create_zip_archive,
    };

    #[test]
    fn compare_folder_uris_supports_tar_gz_bcss_and_subpath_fragments() {
        let base = std::env::temp_dir().join(format!(
            "autocompare-vfs-uris-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).expect("create temp base");

        let p_same = VfsPath::new("nested/same.txt").expect("same path");
        let p_diff = VfsPath::new("nested/diff.txt").expect("diff path");
        let p_extra = VfsPath::new("nested/extra.txt").expect("extra path");

        // 1. Tar.gz vs Tar.gz comparison
        let left_tgz = base.join("left.tar.gz");
        let right_tgz = base.join("right.tar.gz");
        let tgz1 = create_tar_gz_archive(&[
            (&p_same, b"hello\n" as &[u8]),
            (&p_diff, b"aaaa\n" as &[u8]),
        ])
        .expect("tgz1");
        let tgz2 = create_tar_gz_archive(&[
            (&p_same, b"hello\n" as &[u8]),
            (&p_diff, b"bbbb\n" as &[u8]),
            (&p_extra, b"extra\n" as &[u8]),
        ])
        .expect("tgz2");
        std::fs::write(&left_tgz, tgz1).expect("write left tgz");
        std::fs::write(&right_tgz, tgz2).expect("write right tgz");

        let opts = FolderOptions {
            content_compare: true,
            ..FolderOptions::default()
        };
        let tgz_cmp = compare_folder_uris(
            &left_tgz.display().to_string(),
            &right_tgz.display().to_string(),
            &opts,
        )
        .expect("compare tar.gz archives");
        assert!(
            tgz_cmp
                .entries
                .iter()
                .any(|e| e.rel_path == "nested/same.txt" && e.status == FolderStatus::Same)
        );
        assert!(
            tgz_cmp
                .entries
                .iter()
                .any(|e| e.rel_path == "nested/diff.txt" && e.status == FolderStatus::Different)
        );
        assert!(
            tgz_cmp
                .entries
                .iter()
                .any(|e| e.rel_path == "nested/extra.txt" && e.status == FolderStatus::RightOnly)
        );

        // 2. Scoped zip://...#nested vs tar://...#nested URI comparison
        let left_zip = base.join("left.zip");
        let zbytes = create_zip_archive(&[
            (&p_same, b"hello\n" as &[u8]),
            (&p_diff, b"aaaa\n" as &[u8]),
        ])
        .expect("zip");
        std::fs::write(&left_zip, zbytes).expect("write zip");

        let scoped_cmp = compare_folder_uris(
            &format!("zip://{}#nested", left_zip.display()),
            &format!("tar://{}#nested", right_tgz.display()),
            &opts,
        )
        .expect("compare scoped archive subpaths");
        assert!(
            scoped_cmp
                .entries
                .iter()
                .any(|e| e.rel_path == "same.txt" && e.status == FolderStatus::Same)
        );
        assert!(
            scoped_cmp
                .entries
                .iter()
                .any(|e| e.rel_path == "diff.txt" && e.status == FolderStatus::Different)
        );

        // 3. Snapshot (.bcss) vs Snapshot (.bcss) with CRC32 content_compare
        let snap_dir_l = base.join("snap_src_l");
        let snap_dir_r = base.join("snap_src_r");
        std::fs::create_dir_all(&snap_dir_l).expect("dir l");
        std::fs::create_dir_all(&snap_dir_r).expect("dir r");
        std::fs::write(snap_dir_l.join("item.bin"), b"1234").expect("write item l");
        std::fs::write(snap_dir_r.join("item.bin"), b"5678").expect("write item r");
        let l_fs = LocalFs::new(&snap_dir_l).expect("local l");
        let r_fs = LocalFs::new(&snap_dir_r).expect("local r");
        let doc_l = create_snapshot(&l_fs, &VfsPath::root(), "left", None).expect("doc l");
        let doc_r = create_snapshot(&r_fs, &VfsPath::root(), "right", None).expect("doc r");
        let snap_l = SnapshotFs::new(doc_l).expect("snap l");
        let snap_r = SnapshotFs::new(doc_r).expect("snap r");
        let bcss_l = base.join("left.bcss");
        let bcss_r = base.join("right.bcss");
        snap_l.save_compressed_file(&bcss_l).expect("save bcss l");
        snap_r.save_compressed_file(&bcss_r).expect("save bcss r");

        let bcss_cmp = compare_folder_uris(
            &bcss_l.display().to_string(),
            &bcss_r.display().to_string(),
            &opts,
        )
        .expect("compare .bcss snapshots");
        assert_eq!(bcss_cmp.entries.len(), 1);
        assert_eq!(bcss_cmp.entries[0].rel_path, "item.bin");
        assert_eq!(bcss_cmp.entries[0].status, FolderStatus::Different);

        let _ = std::fs::remove_dir_all(&base);
    }
}
