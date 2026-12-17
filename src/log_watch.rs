//! Look for worrying lines in a log file.

use std::fs;
use std::path::Path;

const SIGNS: &[(&str, &str)] = &[
    ("failed password", "failed_login"),
    ("authentication failure", "failed_login"),
    ("invalid user", "invalid_user"),
    ("segfault", "segfault"),
    ("out of memory", "out_of_memory"),
    ("kernel panic", "kernel_panic"),
];

pub fn scan(text: &str) -> Vec<(usize, &'static str, String)> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let lower = line.to_lowercase();
        for (needle, warning) in SIGNS {
            if lower.contains(needle) {
                found.push((index + 1, *warning, line.trim().to_string()));
                break;
            }
        }
    }
    found
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn run(path: &Path) -> i32 {
    let Ok(text) = fs::read_to_string(path) else {
        eprintln!("cannot read {}", path.display());
        return 1;
    };
    let found = scan(&text);
    for (line, warning, text) in &found {
        println!(
            "{{\"type\":\"log_watch\",\"line\":{line},\"warning\":\"{warning}\",\"text\":\"{}\"}}",
            escape(text)
        );
    }
    eprintln!("{} worrying lines", found.len());
    if found.is_empty() { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_log_is_quiet() {
        assert!(scan("service started\njob done\n").is_empty());
    }

    #[test]
    fn bad_lines_warn() {
        let found = scan("ok\nFailed password for root\nkernel panic - not syncing\n");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].1, "failed_login");
        assert_eq!(found[1].1, "kernel_panic");
    }
}
