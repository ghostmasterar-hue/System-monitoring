//! Warn when free memory gets low.

use std::fs;

#[derive(Debug, Default)]
pub struct Memory {
    pub total_kb: u64,
    pub available_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
}

pub fn parse(text: &str) -> Memory {
    let mut memory = Memory::default();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let value = rest
            .split_whitespace()
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        match name {
            "MemTotal" => memory.total_kb = value,
            "MemAvailable" => memory.available_kb = value,
            "SwapTotal" => memory.swap_total_kb = value,
            "SwapFree" => memory.swap_free_kb = value,
            _ => {}
        }
    }
    memory
}

pub fn warnings(memory: &Memory) -> Vec<String> {
    let mut out = Vec::new();
    if memory.total_kb > 0 {
        let free = memory.available_kb * 100 / memory.total_kb;
        if free < 10 {
            out.push(format!("low_memory:{free}%"));
        }
    }
    if memory.swap_total_kb > 0 {
        let used = (memory.swap_total_kb - memory.swap_free_kb) * 100
            / memory.swap_total_kb;
        if used >= 50 {
            out.push(format!("high_swap_use:{used}%"));
        }
    }
    out
}

pub fn run() -> i32 {
    let Ok(text) = fs::read_to_string("/proc/meminfo") else {
        eprintln!("cannot read /proc/meminfo");
        return 1;
    };
    let memory = parse(&text);
    let found = warnings(&memory);
    println!(
        "{{\"type\":\"memory_watch\",\"total_kb\":{},\"available_kb\":{},\"swap_total_kb\":{},\"swap_free_kb\":{}}}",
        memory.total_kb,
        memory.available_kb,
        memory.swap_total_kb,
        memory.swap_free_kb
    );
    for warning in &found {
        println!("{{\"type\":\"memory_watch\",\"warning\":\"{warning}\"}}");
    }
    eprintln!("{} warnings", found.len());
    if found.is_empty() { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healthy_memory_is_quiet() {
        let memory = parse("MemTotal: 1000 kB\nMemAvailable: 500 kB\nSwapTotal: 100 kB\nSwapFree: 90 kB\n");
        assert!(warnings(&memory).is_empty());
    }

    #[test]
    fn low_memory_warns() {
        let memory = parse("MemTotal: 1000 kB\nMemAvailable: 50 kB\nSwapTotal: 100 kB\nSwapFree: 20 kB\n");
        assert_eq!(warnings(&memory).len(), 2);
    }
}
