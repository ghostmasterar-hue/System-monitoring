//! List loaded kernel modules and warn when the list changes.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub size: u64,
    pub used_by: u64,
    pub state: String,
}

pub fn parse_modules(text: &str) -> Vec<Module> {
    let mut modules: Vec<Module> = text
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 5 {
                return None;
            }
            Some(Module {
                name: fields[0].to_string(),
                size: fields[1].parse().ok()?,
                used_by: fields[2].parse().ok()?,
                state: fields[4].to_string(),
            })
        })
        .collect();
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    modules
}

pub fn changes(baseline: &BTreeSet<String>, current: &BTreeSet<String>) -> Vec<(String, &'static str)> {
    let mut found = Vec::new();
    for name in current.difference(baseline) {
        found.push((name.clone(), "module_added"));
    }
    for name in baseline.difference(current) {
        found.push((name.clone(), "module_removed"));
    }
    found.sort();
    found
}

fn read_modules() -> Option<Vec<Module>> {
    let text = fs::read_to_string("/proc/modules").ok()?;
    Some(parse_modules(&text))
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn list() -> i32 {
    let Some(modules) = read_modules() else {
        eprintln!("cannot read /proc/modules");
        return 1;
    };
    for module in &modules {
        println!(
            "{{\"type\":\"kernel_module\",\"name\":\"{}\",\"size\":{},\"used_by\":{},\"state\":\"{}\",\"warnings\":[]}}",
            escape(&module.name),
            module.size,
            module.used_by,
            escape(&module.state)
        );
    }
    eprintln!("shown {} modules, 0 warnings", modules.len());
    0
}

pub fn init(baseline_path: &Path) -> i32 {
    let Some(modules) = read_modules() else {
        eprintln!("cannot read /proc/modules");
        return 1;
    };
    let names: Vec<&str> = modules.iter().map(|module| module.name.as_str()).collect();
    if let Err(error) = fs::write(baseline_path, names.join("\n") + "\n") {
        eprintln!("cannot write baseline: {error}");
        return 1;
    }
    eprintln!("saved {} modules", modules.len());
    0
}

pub fn check(baseline_path: &Path) -> i32 {
    let Ok(text) = fs::read_to_string(baseline_path) else {
        eprintln!("cannot read baseline");
        return 1;
    };
    let baseline: BTreeSet<String> = text
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    let Some(modules) = read_modules() else {
        eprintln!("cannot read /proc/modules");
        return 1;
    };
    let current: BTreeSet<String> = modules.iter().map(|module| module.name.clone()).collect();
    let found = changes(&baseline, &current);
    for (name, warning) in &found {
        println!(
            "{{\"type\":\"kernel_module\",\"name\":\"{}\",\"warnings\":[\"{}\"]}}",
            escape(name),
            warning
        );
    }
    eprintln!("checked {} modules, {} warnings", current.len(), found.len());
    if found.is_empty() { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODULES: &str = "snd_hda_intel 61440 2 snd_hda_codec, Live 0xffffffffc0a00000\n\
                           nvidia 12345678 42 - Live 0xffffffffc1000000\n\
                           bad line\n";

    #[test]
    fn parses_and_sorts_modules() {
        let modules = parse_modules(MODULES);
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0].name, "nvidia");
        assert_eq!(modules[0].used_by, 42);
        assert_eq!(modules[1].state, "Live");
    }

    #[test]
    fn added_and_removed_modules_warn() {
        let baseline: BTreeSet<String> = ["nvidia".into(), "old_mod".into()].into();
        let current: BTreeSet<String> = ["nvidia".into(), "new_mod".into()].into();
        assert_eq!(
            changes(&baseline, &current),
            vec![
                ("new_mod".to_string(), "module_added"),
                ("old_mod".to_string(), "module_removed"),
            ]
        );
    }

    #[test]
    fn same_list_stays_quiet() {
        let names: BTreeSet<String> = ["nvidia".into()].into();
        assert!(changes(&names, &names).is_empty());
    }
}
