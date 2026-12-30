//! Server list and the Minecraft status protocol.

use crate::{
    Res,
    store::{self, HOME},
    util::*,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

pub fn parse_address(s: &str) -> Res<(String, u16)> {
    let s = s.trim();
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, p.parse().map_err(|_| "The port must be a number from 1 to 65535.")?),
        _ => (s, 25565),
    };
    // Also keeps the address from being read as a command-line option.
    if host.is_empty() || host.starts_with('-') || port == 0 || !host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c)) {
        return Err("Enter a valid server address, for example play.example.com.".into());
    }
    Ok((host.into(), port))
}

fn file() -> std::path::PathBuf {
    HOME.join("servers.json")
}

pub fn all() -> Vec<Value> {
    store::read_json(&file()).and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

pub fn save(s: &Value) -> Res<Value> {
    let (name, address) = (text(s, "name")?.trim(), text(s, "address")?.trim());
    parse_address(address)?;
    let id = s["id"].as_str().map_or_else(|| format!("{:x}", now_ms()), Into::into);
    let entry = json!({"id": id, "name": if name.is_empty() { address } else { name }, "address": address, "favorite": s["favorite"] == true, "profile": s["profile"].as_str().unwrap_or("")});
    let mut l = all();
    match l.iter_mut().find(|x| x["id"] == id.as_str()) {
        Some(x) => *x = entry,
        None => l.push(entry),
    }
    store::write_json(&file(), &json!(l))?;
    Ok(json!(l))
}

pub fn remove(id: &str) -> Res<Value> {
    let mut l = all();
    l.retain(|x| x["id"] != id);
    store::write_json(&file(), &json!(l))?;
    Ok(json!(l))
}

/// Many servers publish their real address as an SRV record.
fn srv(host: &str) -> Option<(String, u16)> {
    use windows_sys::Win32::NetworkManagement::Dns::{DNS_QUERY_STANDARD, DNS_RECORDW, DNS_TYPE_SRV, DnsFree, DnsFreeRecordList, DnsQuery_W};
    let name: Vec<u16> = format!("_minecraft._tcp.{host}").encode_utf16().chain([0]).collect();
    let mut first: *mut DNS_RECORDW = std::ptr::null_mut();
    // SAFETY: Windows allocates the list; it is read before being freed, and only SRV records are read as SRV.
    unsafe {
        let r = DnsQuery_W(name.as_ptr(), DNS_TYPE_SRV, DNS_QUERY_STANDARD, std::ptr::null_mut(), (&raw mut first).cast(), std::ptr::null_mut());
        if r != 0 {
            return None;
        }
        let (mut p, mut out) = (first, None);
        while !p.is_null() && out.is_none() {
            if (*p).wType == DNS_TYPE_SRV {
                let d = (*p).Data.SRV;
                let target = d.pNameTarget;
                let len = (0..256).take_while(|i| *target.add(*i) != 0).count();
                out = Some((String::from_utf16_lossy(std::slice::from_raw_parts(target, len)), d.wPort));
            }
            p = (*p).pNext;
        }
        DnsFree(first.cast(), DnsFreeRecordList);
        out
    }
}

fn varint(mut v: u32) -> Vec<u8> {
    let mut o = Vec::new();
    while v >= 0x80 {
        o.push(v as u8 | 0x80);
        v >>= 7;
    }
    o.push(v as u8);
    o
}

fn read_varint(s: &mut impl Read) -> Res<u32> {
    let mut out = 0;
    for i in 0..5 {
        let mut b = [0];
        s.read_exact(&mut b)?;
        out |= ((b[0] & 0x7f) as u32) << (7 * i);
        if b[0] & 0x80 == 0 {
            return Ok(out);
        }
    }
    Err("invalid answer".into())
}

fn packet(id: u8, body: &[u8]) -> Vec<u8> {
    let mut p = varint(body.len() as u32 + 1);
    p.push(id);
    p.extend(body);
    p
}

/// Flattens a chat component to text with § color codes.
fn motd(v: &Value) -> String {
    const COLORS: &[(&str, char)] = &[
        ("black", '0'), ("dark_blue", '1'), ("dark_green", '2'), ("dark_aqua", '3'), ("dark_red", '4'), ("dark_purple", '5'), ("gold", '6'), ("gray", '7'),
        ("dark_gray", '8'), ("blue", '9'), ("green", 'a'), ("aqua", 'b'), ("red", 'c'), ("light_purple", 'd'), ("yellow", 'e'), ("white", 'f'),
    ];
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(motd).collect(),
        Value::Object(o) => {
            let color = o.get("color").and_then(Value::as_str).and_then(|c| COLORS.iter().find(|x| x.0 == c)).map(|x| format!("§{}", x.1)).unwrap_or_default();
            let bold = if o.get("bold") == Some(&Value::Bool(true)) { "§l" } else { "" };
            let text = o.get("text").and_then(Value::as_str).unwrap_or("");
            format!("{color}{bold}{text}{}", o.get("extra").map(motd).unwrap_or_default())
        }
        _ => String::new(),
    }
}

pub fn ping(address: &str) -> Res<Value> {
    let (host, port) = parse_address(address)?;
    let (real, real_port) = if address.contains(':') { None } else { srv(&host) }.unwrap_or((host.clone(), port));
    let wait = Duration::from_secs(5);
    let addr = (real.as_str(), real_port).to_socket_addrs().map_err(|_| "Server not found")?.next().ok_or("Server not found")?;
    let mut s = TcpStream::connect_timeout(&addr, wait).map_err(|_| "Offline")?;
    s.set_read_timeout(Some(wait))?;
    s.set_write_timeout(Some(wait))?;
    s.set_nodelay(true)?;
    let mut hello = varint(767);
    hello.extend(varint(host.len() as u32));
    hello.extend(host.as_bytes());
    hello.extend(real_port.to_be_bytes());
    hello.push(1);
    s.write_all(&[packet(0, &hello), packet(0, &[])].concat())?;
    let _len = read_varint(&mut s)?;
    let _id = read_varint(&mut s)?;
    let n = read_varint(&mut s)?;
    if n > 2 << 20 {
        return Err("invalid answer".into());
    }
    let mut data = vec![0; n as usize];
    s.read_exact(&mut data)?;
    let v: Value = serde_json::from_slice(&data)?;
    let t = Instant::now();
    s.write_all(&packet(1, &now_ms().to_be_bytes()))?;
    let ms = s.read_exact(&mut [0; 10]).map(|_| t.elapsed().as_millis() as u64).ok();
    Ok(json!({"online": true, "motd": motd(&v["description"]), "players": v["players"]["online"], "max": v["players"]["max"], "version": v["version"]["name"],
        "ping": ms, "icon": v["favicon"].as_str().filter(|i| i.starts_with("data:image/png;base64,"))}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(parse_address("play.example.com").unwrap(), ("play.example.com".into(), 25565));
        assert_eq!(parse_address(" 127.0.0.1:1234 ").unwrap().1, 1234);
        for bad in ["", "a b", "--demo", "x:99999", "x:0", "a\"b"] {
            assert!(parse_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn protocol_helpers() {
        assert_eq!(varint(300), [0xac, 2]);
        assert_eq!(read_varint(&mut &varint(25565)[..]).unwrap(), 25565);
        assert_eq!(motd(&json!({"text": "Hi ", "color": "gold", "extra": [{"text": "you", "bold": true}, "!"]})), "§6Hi §lyou!");
    }

    /// A tiny local server that answers like Minecraft.
    #[test]
    fn pings_a_server() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            for _ in 0..2 {
                let n = read_varint(&mut s).unwrap();
                s.read_exact(&mut vec![0; n as usize]).unwrap();
            }
            let j = r#"{"description":"Test","players":{"online":3,"max":10},"version":{"name":"1.21.11"}}"#;
            s.write_all(&packet(0, &[varint(j.len() as u32), j.as_bytes().to_vec()].concat())).unwrap();
            let mut ping = [0; 10];
            s.read_exact(&mut ping).unwrap();
            s.write_all(&ping).unwrap();
        });
        let v = ping(&format!("127.0.0.1:{port}")).unwrap();
        assert_eq!((v["players"].as_u64(), v["motd"].as_str()), (Some(3), Some("Test")));
        assert!(v["ping"].is_u64());
    }
}
