//! What listens on this computer and belongs to a project: processes that run in its folder, and
//! containers with its Compose file or a folder of it. What cannot be told apart is left out.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;

const DOCKER_TIMEOUT: Duration = Duration::from_secs(5);
/// Services that are no web servers, on the ports they are known by: not even asked.
const NO_PAGES: [u16; 20] = [21, 22, 25, 53, 110, 143, 465, 587, 993, 1025, 1433, 3306, 5432, 5672, 6379, 9042, 9092, 11211, 27017, 33060];
/// Browsers and omp listen for whoever steers them.
#[cfg(unix)]
const NO_SERVERS: [&str; 6] = ["chrome", "chromium", "headless_shell", "msedge", "brave", "omp"];

/// Something that listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Listener {
    pub ip: IpAddr,
    pub port: u16,
    /// The process or container, the same for all its ports.
    pub owner: String,
    /// Folders that say to which project it belongs.
    pub folders: Vec<PathBuf>,
    /// Unix ms.
    pub since: i64,
    /// Its process and the ones that started it.
    pub pids: Vec<u32>,
}

/// A process with ports.
#[derive(Debug, Default)]
struct Process {
    ports: Vec<(IpAddr, u16)>,
    folder: Option<PathBuf>,
    since: i64,
    pids: Vec<u32>,
    /// It runs in this container, which has the host's network.
    container: Option<String>,
}

#[derive(Debug, Default)]
struct Container {
    folders: Vec<PathBuf>,
    since: i64,
    /// Published: address and port here.
    ports: Vec<(IpAddr, u16)>,
}

pub(super) async fn listeners() -> Vec<Listener> {
    let (processes, containers) = tokio::join!(processes(), containers());
    let mut all = Vec::new();
    for (pid, p) in processes {
        let inside = p.container.as_ref().map(|id| containers.get(id));
        let (owner, folders, since) = match (inside, p.folder) {
            // Its folder is one inside the container.
            (Some(Some(c)), _) => (p.container.unwrap_or_default(), c.folders.clone(), c.since),
            (Some(None), _) | (None, None) => continue,
            (None, Some(folder)) => (pid.to_string(), vec![folder], p.since),
        };
        all.extend(p.ports.into_iter().map(|(ip, port)| Listener { ip, port, owner: owner.clone(), folders: folders.clone(), since, pids: p.pids.clone() }));
    }
    for (id, c) in containers {
        all.extend(c.ports.iter().map(|&(ip, port)| Listener { ip, port, owner: id.clone(), folders: c.folders.clone(), since: c.since, pids: Vec::new() }));
    }
    all.retain(|l| !l.folders.is_empty() && !NO_PAGES.contains(&l.port));
    // One that listens on IPv4 and IPv6 is one; the widest address counts.
    all.sort_by_key(|l| (l.port, !l.ip.is_unspecified(), l.ip.is_loopback(), l.ip));
    all.dedup_by(|b, a| a.port == b.port && a.owner == b.owner);
    all
}

// ─── containers ──────────────────────────────────────────────────────────────────────────

/// Running containers by id; empty without Docker.
async fn containers() -> HashMap<String, Container> {
    let docker = |args: Vec<String>| async move {
        let mut command = Command::new("docker");
        command.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        let out = tokio::time::timeout(DOCKER_TIMEOUT, command.output()).await.ok()?.ok()?;
        // One that ended meanwhile fails the call, not the answer about the others.
        (!out.stdout.is_empty()).then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let Some(ids) = docker(vec!["ps".into(), "-q".into(), "--no-trunc".into()]).await else { return HashMap::new() };
    let args = ["inspect".to_owned()].into_iter().chain(ids.split_whitespace().map(str::to_owned)).collect();
    docker(args).await.map(|json| parse_containers(&json)).unwrap_or_default()
}

fn parse_containers(json: &str) -> HashMap<String, Container> {
    let Ok(Value::Array(all)) = serde_json::from_str(json) else { return HashMap::new() };
    let one = |c: &Value| {
        let compose = c["Config"]["Labels"]["com.docker.compose.project.working_dir"].as_str();
        let binds = c["Mounts"].as_array().into_iter().flatten().filter(|m| m["Type"] == "bind").filter_map(|m| m["Source"].as_str());
        let published = c["NetworkSettings"]["Ports"].as_object().into_iter().flatten().filter_map(|(inside, to)| {
            let port = inside.strip_suffix("/tcp")?.parse::<u16>().ok()?;
            (!NO_PAGES.contains(&port)).then(|| to.as_array())?
        });
        let ports = published.flatten().filter_map(|to| {
            let ip = to["HostIp"].as_str().filter(|ip| !ip.is_empty()).unwrap_or("0.0.0.0");
            Some((ip.parse().ok()?, to["HostPort"].as_str()?.parse().ok()?))
        });
        let since = c["State"]["StartedAt"].as_str().and_then(|at| at.parse::<jiff::Timestamp>().ok()).map_or(0, |at| at.as_millisecond());
        Some((c["Id"].as_str()?.to_owned(), Container { folders: compose.into_iter().chain(binds).map(PathBuf::from).collect(), since, ports: ports.collect() }))
    };
    all.iter().filter_map(one).collect()
}

// ─── processes ───────────────────────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
async fn processes() -> HashMap<u32, Process> {
    tokio::task::spawn_blocking(linux::processes).await.unwrap_or_default()
}

#[cfg(all(unix, not(target_os = "linux")))]
async fn processes() -> HashMap<u32, Process> {
    lsof::processes().await
}

#[cfg(not(unix))]
async fn processes() -> HashMap<u32, Process> {
    HashMap::new()
}

#[cfg(unix)]
fn serves(name: &str) -> bool {
    let name = name.to_lowercase();
    !NO_SERVERS.iter().any(|no| name == *no || (*no != "omp" && name.contains(no)))
}

/// `pid` and what started it, as far as `parent` knows.
#[cfg(unix)]
fn line_of(pid: u32, parent: impl Fn(u32) -> Option<u32>) -> Vec<u32> {
    let mut line = vec![pid];
    while let Some(up) = line.last().and_then(|p| parent(*p)).filter(|p| *p > 1 && line.len() < 64) {
        line.push(up);
    }
    line
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::{Process, line_of, serves};

    /// Those of this user: of others neither ports nor folder can be told.
    pub(super) fn processes() -> HashMap<u32, Process> {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        let sockets: HashMap<u64, (IpAddr, u16)> = parse_tcp(&read("/proc/net/tcp")).into_iter().chain(parse_tcp(&read("/proc/net/tcp6"))).collect();
        let boot = read("/proc/stat").lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse::<i64>().ok()).unwrap_or(0);
        // SAFETY: a plain query.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1);
        let mut found = HashMap::new();
        for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()).filter(|p| *p != std::process::id()) else { continue };
            let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else { continue };
            let inode = |target: std::path::PathBuf| target.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<u64>().ok();
            let mut ports: Vec<_> = fds.flatten().filter_map(|fd| sockets.get(&inode(std::fs::read_link(fd.path()).ok()?)?).copied()).collect();
            if ports.is_empty() || !serves(std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default().trim()) {
                continue;
            }
            ports.sort();
            ports.dedup();
            let stat = |pid: u32| parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?);
            let since = stat(pid).map_or(0, |(_, started)| (boot + started / ticks) * 1000);
            let container = container_of(&std::fs::read_to_string(entry.path().join("cgroup")).unwrap_or_default());
            let folder = std::fs::read_link(entry.path().join("cwd")).ok();
            found.insert(pid, Process { ports, folder, since, pids: line_of(pid, |p| stat(p).map(|(up, _)| up)), container });
        }
        // Workers that share the port of the one that started them.
        let shared = |pid: &u32, p: &Process| p.pids.iter().any(|up| up != pid && found.get(up).is_some_and(|o: &Process| p.ports.iter().all(|port| o.ports.contains(port))));
        let workers: Vec<u32> = found.iter().filter(|(pid, p)| shared(pid, p)).map(|(pid, _)| *pid).collect();
        found.retain(|pid, _| !workers.contains(pid));
        found
    }

    /// Listening sockets of `/proc/net/tcp{,6}` by inode.
    pub(super) fn parse_tcp(text: &str) -> Vec<(u64, (IpAddr, u16))> {
        let one = |line: &str| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.get(3) != Some(&"0A") {
                return None;
            }
            let (ip, port) = fields[1].split_once(':')?;
            // Every 32 bits as the processor keeps them.
            let words: Vec<[u8; 4]> = (0..ip.len()).step_by(8).filter_map(|at| Some(u32::from_str_radix(ip.get(at..at + 8)?, 16).ok()?.to_ne_bytes())).collect();
            let ip = match words[..] {
                [v4] => IpAddr::V4(Ipv4Addr::from(v4)),
                [_, _, _, _] => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(words.concat()).ok()?)).to_canonical(),
                _ => return None,
            };
            Some((fields.get(9)?.parse().ok()?, (ip, u16::from_str_radix(port, 16).ok()?)))
        };
        text.lines().skip(1).filter_map(one).collect()
    }

    /// Parent and start (in ticks since boot) of `/proc/<pid>/stat`; the name in it may hold anything.
    pub(super) fn parse_stat(text: &str) -> Option<(u32, i64)> {
        let fields: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
        Some((fields.get(1)?.parse().ok()?, fields.get(19)?.parse().ok()?))
    }

    /// Id of the container a cgroup belongs to.
    pub(super) fn container_of(cgroup: &str) -> Option<String> {
        cgroup.split(|c: char| !c.is_ascii_alphanumeric()).find(|part| part.len() == 64 && part.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_owned)
    }
}

/// macOS and others without `/proc`. Built for tests on Linux too, where `lsof` says the same.
#[cfg(all(unix, any(test, not(target_os = "linux"))))]
mod lsof {
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr};
    use std::path::PathBuf;
    use std::time::Duration;

    use coocoo_proto::util::now_ms;
    use tokio::process::Command;

    use super::{Process, line_of, serves};

    const TIMEOUT: Duration = Duration::from_secs(10);

    async fn run(program: &str, args: &[&str]) -> String {
        let mut command = Command::new(program);
        command.args(args).env("LC_ALL", "C").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        // `lsof` also fails when only a part of what it was asked for is there.
        let out = tokio::time::timeout(TIMEOUT, command.output()).await.ok().and_then(Result::ok);
        out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }

    pub(super) async fn processes() -> HashMap<u32, Process> {
        let (ports, table) = tokio::join!(run("lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"]), run("ps", &["-axo", "pid=,ppid=,etime=,comm="]));
        let (mut ports, table) = (parse_ports(&ports), parse_table(&table));
        ports.retain(|pid, _| *pid != std::process::id() && table.get(pid).is_some_and(|row| serves(&row.name)));
        if ports.is_empty() {
            return HashMap::new();
        }
        let pids = ports.keys().map(u32::to_string).collect::<Vec<_>>().join(",");
        let folders = parse_folders(&run("lsof", &["-a", "-d", "cwd", "-p", &pids, "-Fpn"]).await);
        let now = now_ms();
        let one = |(pid, ports)| {
            let since = table.get(&pid).map_or(now, |row: &Row| now - row.seconds * 1000);
            (pid, Process { ports, folder: folders.get(&pid).cloned(), since, pids: line_of(pid, |p| table.get(&p).map(|row| row.parent)), container: None })
        };
        ports.into_iter().map(one).collect()
    }

    /// Lines `n…` of `lsof -F` by the process (`p…`) they follow.
    fn names(text: &str) -> impl Iterator<Item = (u32, &str)> {
        let mut pid = 0;
        text.lines().filter_map(move |line| {
            if let Some(p) = line.strip_prefix('p') {
                pid = p.parse().unwrap_or(0);
            }
            line.strip_prefix('n').filter(|_| pid != 0).map(|name| (pid, name))
        })
    }

    pub(super) fn parse_ports(text: &str) -> HashMap<u32, Vec<(IpAddr, u16)>> {
        let mut found: HashMap<u32, Vec<(IpAddr, u16)>> = HashMap::new();
        for (pid, name) in names(text) {
            let Some((ip, port)) = name.rsplit_once(':') else { continue };
            let ip = if ip == "*" { Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED)) } else { ip.trim_matches(['[', ']']).parse::<IpAddr>().ok() };
            if let (Some(ip), Ok(port)) = (ip, port.parse()) {
                let ports = found.entry(pid).or_default();
                if !ports.contains(&(ip.to_canonical(), port)) {
                    ports.push((ip.to_canonical(), port));
                }
            }
        }
        found
    }

    pub(super) fn parse_folders(text: &str) -> HashMap<u32, PathBuf> {
        names(text).filter(|(_, name)| name.starts_with('/')).map(|(pid, name)| (pid, PathBuf::from(name))).collect()
    }

    pub(super) struct Row {
        pub parent: u32,
        pub seconds: i64,
        /// Of the program, without its folder.
        pub name: String,
    }

    pub(super) fn parse_table(text: &str) -> HashMap<u32, Row> {
        let one = |line: &str| {
            let mut fields = line.split_whitespace();
            let (pid, parent, etime) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?, fields.next()?);
            let program = fields.collect::<Vec<_>>().join(" ");
            let name = program.rsplit('/').next().unwrap_or_default().to_owned();
            Some((pid, Row { parent, seconds: elapsed(etime)?, name }))
        };
        text.lines().filter_map(one).collect()
    }

    /// `[[days-]hours:]minutes:seconds`.
    fn elapsed(text: &str) -> Option<i64> {
        let (days, clock) = text.split_once('-').map_or((Some(0), text), |(d, c)| (d.parse::<i64>().ok(), c));
        let clock = clock.split(':').try_fold(0i64, |sum, part| Some(sum * 60 + part.parse::<i64>().ok()?))?;
        Some(days? * 86_400 + clock)
    }
}

/// The folder of `roots` that holds `path` most closely.
pub(super) fn closest<'a, T>(roots: &'a [(PathBuf, T)], path: &Path) -> Option<&'a (PathBuf, T)> {
    roots.iter().filter(|(root, _)| path.starts_with(root)).max_by_key(|(root, _)| root.components().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_tell_folders_and_published_ports() {
        let json = r#"[{ "Id": "c1", "State": { "StartedAt": "2026-12-28T10:00:00.5Z" },
            "Config": { "Labels": { "com.docker.compose.project.working_dir": "/srv/shop" } },
            "Mounts": [{ "Type": "bind", "Source": "/srv/shop/public" }, { "Type": "volume", "Source": "/var/lib/docker/volumes/x" }],
            "NetworkSettings": { "Ports": { "80/tcp": [{ "HostIp": "0.0.0.0", "HostPort": "8105" }, { "HostIp": "::", "HostPort": "8105" }], "5432/tcp": [{ "HostIp": "127.0.0.1", "HostPort": "5460" }], "443/tcp": null, "53/udp": [{ "HostIp": "", "HostPort": "53" }] } } },
          { "Id": "c2", "Config": { "Labels": null }, "Mounts": [], "NetworkSettings": {} }]"#;
        let all = parse_containers(json);
        assert_eq!(all["c1"].folders, [PathBuf::from("/srv/shop"), PathBuf::from("/srv/shop/public")]);
        assert_eq!(all["c1"].ports.iter().map(|p| p.1).collect::<Vec<_>>(), [8105, 8105], "no database");
        assert_eq!(all["c1"].since, 1_798_452_000_500);
        assert!(all["c2"].folders.is_empty() && all["c2"].ports.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_is_read() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 77 1 0 100 0 0 10 0\n\
            1: 0100007F:1F91 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 78 1 0 100 0 0 10 0\n\
            2: 00000000000000000000000001000000:1435 00000000000000000000000000000000:0000 0A 0:0 00:0 0 1000 0 79 1\n";
        assert_eq!(linux::parse_tcp(tcp), [(77, ("127.0.0.1".parse().unwrap(), 8080)), (79, ("::1".parse().unwrap(), 5173))]);
        assert_eq!(linux::parse_stat("12 (a (b) c) S 7 1 1 0 -1 4 0 0 0 0 0 0 0 0 20 0 1 0 5000 0"), Some((7, 5000)));
        let id = "ab".repeat(32);
        assert_eq!(linux::container_of(&format!("0::/system.slice/docker-{id}.scope\n")), Some(id));
        assert_eq!(linux::container_of("0::/user.slice/user-1000.slice\n"), None);
    }

    #[cfg(unix)]
    #[test]
    fn lsof_and_ps_are_read() {
        let ports = lsof::parse_ports("p10\nf5\nn*:8080\nf6\nn*:8080\np11\nf7\nn127.0.0.1:5173\nf8\nn[::1]:5173\n");
        assert_eq!(ports[&10], [("0.0.0.0".parse().unwrap(), 8080)]);
        assert_eq!(ports[&11], [("127.0.0.1".parse().unwrap(), 5173), ("::1".parse().unwrap(), 5173)]);
        assert_eq!(lsof::parse_folders("p10\nfcwd\nn/Users/me/My Shop\n")[&10], PathBuf::from("/Users/me/My Shop"));
        let table = lsof::parse_table("   10     1 02-03:04:05 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n   11    10    01:05 node\n");
        assert_eq!((table[&10].parent, table[&10].seconds, table[&10].name.as_str()), (1, 183_845, "Google Chrome"));
        assert_eq!((table[&11].parent, table[&11].seconds), (10, 65));
        assert!(!serves(&table[&10].name) && !serves("omp") && serves("node") && serves("compressor"));
    }

    /// Both ways to look see a server that runs.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_server_is_found_with_its_folder() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let mut server = std::process::Command::new("python3")
            .args(["-uc", "import socket,time; s=socket.socket(); s.bind(('127.0.0.1',0)); s.listen(); print(s.getsockname()[1]); time.sleep(60)"])
            .current_dir(&dir)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut port = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(server.stdout.take().unwrap()), &mut port).unwrap();
        let want = vec![("127.0.0.1".parse::<IpAddr>().unwrap(), port.trim().parse::<u16>().unwrap())];
        let mut found = vec![processes().await];
        if std::process::Command::new("lsof").arg("-v").output().is_ok() {
            found.push(lsof::processes().await);
        }
        server.kill().unwrap();
        server.wait().unwrap();
        for all in found {
            let p = &all[&server.id()];
            assert_eq!((&p.ports, p.folder.as_deref()), (&want, Some(dir.as_path())));
            assert!(p.pids.contains(&std::process::id()) && (coocoo_proto::util::now_ms() - p.since).abs() < 30_000, "{p:?}");
        }
    }

    #[test]
    fn the_closest_folder_counts() {
        let roots = [(PathBuf::from("/a"), 1), (PathBuf::from("/a/b"), 2)];
        assert_eq!(closest(&roots, Path::new("/a/b/c")).unwrap().1, 2);
        assert_eq!(closest(&roots, Path::new("/a/bc")).unwrap().1, 1);
        assert!(closest(&roots, Path::new("/x")).is_none());
    }
}
