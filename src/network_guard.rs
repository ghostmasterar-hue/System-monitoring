//! List listening sockets and warn about public listeners.

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Socket {
    pub protocol: &'static str,
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: IpAddr,
    pub remote_port: u16,
    pub state: &'static str,
    pub inode: u64,
}

fn parse_ipv4(hex: &str) -> Option<IpAddr> {
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(IpAddr::V4(Ipv4Addr::from(value.to_le_bytes())))
}

fn parse_ipv6(hex: &str) -> Option<IpAddr> {
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for word in 0..4 {
        let value = u32::from_str_radix(&hex[word * 8..word * 8 + 8], 16).ok()?;
        bytes[word * 4..word * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    Some(IpAddr::V6(Ipv6Addr::from(bytes)))
}

fn parse_address(text: &str, ipv6: bool) -> Option<(IpAddr, u16)> {
    let (address, port) = text.split_once(':')?;
    let ip = if ipv6 {
        parse_ipv6(address)?
    } else {
        parse_ipv4(address)?
    };
    Some((ip, u16::from_str_radix(port, 16).ok()?))
}

fn state_name(protocol: &str, code: &str) -> &'static str {
    if protocol.starts_with("udp") {
        return if code == "07" { "bound" } else { "other" };
    }
    match code {
        "01" => "established",
        "02" => "syn_sent",
        "03" => "syn_recv",
        "04" => "fin_wait1",
        "05" => "fin_wait2",
        "06" => "time_wait",
        "07" => "close",
        "08" => "close_wait",
        "09" => "last_ack",
        "0A" => "listen",
        "0B" => "closing",
        _ => "other",
    }
}

pub fn parse_table(text: &str, protocol: &'static str) -> Vec<Socket> {
    let ipv6 = protocol.ends_with('6');
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 10 {
                return None;
            }
            let (local, local_port) = parse_address(fields[1], ipv6)?;
            let (remote, remote_port) = parse_address(fields[2], ipv6)?;
            Some(Socket {
                protocol,
                local,
                local_port,
                remote,
                remote_port,
                state: state_name(protocol, fields[3]),
                inode: fields[9].parse().ok()?,
            })
        })
        .collect()
}

pub fn is_listener(socket: &Socket) -> bool {
    socket.state == "listen" || socket.state == "bound"
}

pub fn warnings(socket: &Socket, allowed_ports: &[u16]) -> Vec<String> {
    let mut warnings = Vec::new();
    if is_listener(socket)
        && socket.local.is_unspecified()
        && !allowed_ports.contains(&socket.local_port)
    {
        warnings.push(format!("public_listener:{}", socket.local_port));
    }
    warnings
}

fn owners() -> HashMap<u64, (u32, String)> {
    let mut map = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        let comm = fs::read_to_string(entry.path().join("comm"))
            .map(|text| text.trim().to_string())
            .unwrap_or_default();
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                if let Some(inode) = target
                    .to_str()
                    .and_then(|text| text.strip_prefix("socket:["))
                    .and_then(|text| text.strip_suffix(']'))
                    .and_then(|text| text.parse::<u64>().ok())
                {
                    map.entry(inode).or_insert_with(|| (pid, comm.clone()));
                }
            }
        }
    }
    map
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn run(allowed_ports: &[u16], show_all: bool) -> i32 {
    let mut sockets = Vec::new();
    for (path, protocol) in [
        ("/proc/net/tcp", "tcp"),
        ("/proc/net/tcp6", "tcp6"),
        ("/proc/net/udp", "udp"),
        ("/proc/net/udp6", "udp6"),
    ] {
        if let Ok(text) = fs::read_to_string(path) {
            sockets.extend(parse_table(&text, protocol));
        }
    }
    if sockets.is_empty() {
        eprintln!("cannot read network tables");
        return 1;
    }
    sockets.sort_by_key(|socket| (socket.local_port, socket.protocol));
    let owners = owners();
    let mut warning_count = 0;
    let mut shown = 0;
    for socket in &sockets {
        if !show_all && !is_listener(socket) {
            continue;
        }
        shown += 1;
        let found = warnings(socket, allowed_ports);
        warning_count += found.len();
        let (pid, comm) = owners
            .get(&socket.inode)
            .map(|(pid, comm)| (pid.to_string(), comm.clone()))
            .unwrap_or_else(|| ("null".to_string(), String::new()));
        let warning_json = found
            .iter()
            .map(|warning| format!("\"{warning}\""))
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{{\"type\":\"network_guard\",\"protocol\":\"{}\",\"local\":\"{}\",\"local_port\":{},\"remote\":\"{}\",\"remote_port\":{},\"state\":\"{}\",\"pid\":{},\"comm\":\"{}\",\"warnings\":[{}]}}",
            socket.protocol,
            socket.local,
            socket.local_port,
            socket.remote,
            socket.remote_port,
            socket.state,
            pid,
            escape(&comm),
            warning_json
        );
    }
    eprintln!("shown {shown} sockets, {warning_count} warnings");
    if warning_count == 0 { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345\n   1: 0100007F:0035 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12346\n";

    #[test]
    fn parses_listeners() {
        let sockets = parse_table(TCP, "tcp");
        assert_eq!(sockets.len(), 2);
        assert_eq!(sockets[0].local_port, 8080);
        assert_eq!(sockets[0].state, "listen");
        assert_eq!(sockets[1].local.to_string(), "127.0.0.1");
        assert_eq!(sockets[1].local_port, 53);
    }

    #[test]
    fn public_listener_warns_unless_allowed() {
        let sockets = parse_table(TCP, "tcp");
        assert_eq!(warnings(&sockets[0], &[]), vec!["public_listener:8080"]);
        assert!(warnings(&sockets[0], &[8080]).is_empty());
        assert!(warnings(&sockets[1], &[]).is_empty());
    }

    #[test]
    fn parses_ipv6_loopback() {
        let text = "header\n 0: 00000000000000000000000001000000:01BB 00000000000000000000000000000000:0000 0A 0:0 00:0 0 0 0 999\n";
        let sockets = parse_table(text, "tcp6");
        assert_eq!(sockets[0].local.to_string(), "::1");
        assert_eq!(sockets[0].local_port, 443);
    }
}
