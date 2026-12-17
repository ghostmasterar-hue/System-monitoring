//! Warn when a disk is nearly full.

use std::ffi::CString;
use std::fs;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub fn use_percent(total: u64, free: u64) -> u64 {
    if total == 0 {
        return 0;
    }
    total.saturating_sub(free) * 100 / total
}

pub fn warning(path: &str, percent: u64) -> Option<String> {
    (percent >= 90).then(|| format!("disk_almost_full:{path}:{percent}%"))
}

fn mounts() -> Vec<String> {
    let Ok(text) = fs::read_to_string("/proc/mounts") else {
        return vec!["/".to_string()];
    };
    let mut paths: Vec<String> = text
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let kind = fields.get(2)?;
            matches!(
                *kind,
                "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "zfs" | "f2fs"
                    | "overlay" | "vfat" | "ntfs"
            )
            .then(|| fields.get(1).copied())
            .flatten()
        })
        .map(|path| path.replace("\\040", " "))
        .filter(|path| Path::new(path).is_dir())
        .collect();
    paths.sort();
    paths.dedup();
    if paths.is_empty() {
        paths.push("/".to_string());
    }
    paths
}

fn stat(path: &Path) -> Option<(u64, u64)> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut data = MaybeUninit::<libc::statvfs>::uninit();
    let result = unsafe { libc::statvfs(c_path.as_ptr(), data.as_mut_ptr()) };
    if result != 0 {
        return None;
    }
    let data = unsafe { data.assume_init() };
    let block = data.f_frsize as u64;
    Some((data.f_blocks as u64 * block, data.f_bavail as u64 * block))
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn run() -> i32 {
    let mut warnings = 0;
    let mut shown = 0;
    for path in mounts() {
        let Some((total, free)) = stat(Path::new(&path)) else {
            continue;
        };
        if total == 0 {
            continue;
        }
        let percent = use_percent(total, free);
        println!(
            "{{\"type\":\"disk_watch\",\"path\":\"{}\",\"use_percent\":{percent},\"free_bytes\":{free}}}",
            escape(&path)
        );
        shown += 1;
        if let Some(warning) = warning(&path, percent) {
            println!(
                "{{\"type\":\"disk_watch\",\"warning\":\"{}\"}}",
                escape(&warning)
            );
            warnings += 1;
        }
    }
    eprintln!("{shown} disks, {warnings} warnings");
    if warnings == 0 { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_is_right() {
        assert_eq!(use_percent(100, 25), 75);
        assert_eq!(use_percent(0, 0), 0);
    }

    #[test]
    fn full_disk_warns() {
        assert!(warning("/", 89).is_none());
        assert_eq!(warning("/", 95).unwrap(), "disk_almost_full:/:95%");
    }
}
