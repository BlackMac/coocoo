//! Network access: the address the daemon listens on, switching between "this computer only"
//! (loopback) and all interfaces at runtime (`system.network`), and the addresses other devices
//! can use to reach it (pairing links).

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use coocoo_proto::error::{ok, params};
use coocoo_proto::{ApiError, ApiResult, Paths};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OnceCell, mpsc, oneshot, watch};

use crate::app::{App, Caller};

/// Why the daemon does not listen on `listen` from `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenOverride {
    /// `coocoo serve --listen ADDR`.
    CommandLine(SocketAddr),
    /// The desktop app found the configured port taken by something else and runs on this
    /// (ephemeral loopback) address instead.
    Fallback(SocketAddr),
}

impl ListenOverride {
    pub fn addr(self) -> SocketAddr {
        match self {
            ListenOverride::CommandLine(addr) | ListenOverride::Fallback(addr) => addr,
        }
    }
}

/// The daemon's listen state, shared by the request handler and the connections.
pub(crate) struct ListenState {
    /// The address the listener is bound to right now.
    pub bound: watch::Sender<SocketAddr>,
    pub overridden: Option<ListenOverride>,
    rebind: mpsc::Sender<Rebind>,
    /// Serialises switches.
    lock: tokio::sync::Mutex<()>,
    /// Fleet links of other daemons to this one: connection id → the address they connected to.
    links: parking_lot::Mutex<HashMap<u64, SocketAddr>>,
}

impl ListenState {
    pub fn new(bound: SocketAddr, overridden: Option<ListenOverride>, rebind: mpsc::Sender<Rebind>) -> ListenState {
        ListenState {
            bound: watch::Sender::new(bound),
            overridden,
            rebind,
            lock: tokio::sync::Mutex::new(()),
            links: parking_lot::Mutex::new(HashMap::new()),
        }
    }

    pub fn current(&self) -> SocketAddr {
        *self.bound.borrow()
    }

    pub fn link_opened(&self, conn: u64, local: SocketAddr) {
        self.links.lock().insert(conn, local);
    }

    pub fn link_closed(&self, conn: u64) {
        self.links.lock().remove(&conn);
    }

    /// Fleet links that a listener on `target` would no longer accept.
    fn links_cut_by(&self, target: SocketAddr) -> usize {
        self.links.lock().values().filter(|local| !covers(target, **local)).count()
    }
}

/// Addresses of an accepted connection.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConnAddr {
    /// The address the client connected to.
    pub local: SocketAddr,
}

impl Connected<IncomingStream<'_, SwapListener>> for ConnAddr {
    fn connect_info(stream: IncomingStream<'_, SwapListener>) -> Self {
        let local = stream.io().local_addr().unwrap_or(*stream.remote_addr());
        ConnAddr { local }
    }
}

/// A request to move the listener to another address.
pub(crate) struct Rebind {
    pub addr: SocketAddr,
    pub reply: oneshot::Sender<io::Result<SocketAddr>>,
}

/// TCP listener that can move to another address while the server runs. Connections accepted
/// before a move are not touched by it.
pub(crate) struct SwapListener {
    listener: Option<TcpListener>,
    /// Last address bound successfully.
    addr: SocketAddr,
    requests: mpsc::Receiver<Rebind>,
}

impl SwapListener {
    pub fn new(listener: TcpListener, requests: mpsc::Receiver<Rebind>) -> io::Result<SwapListener> {
        let addr = listener.local_addr()?;
        Ok(SwapListener { listener: Some(listener), addr, requests })
    }

    async fn rebind(&mut self, addr: SocketAddr) -> io::Result<SocketAddr> {
        // The same port on another interface conflicts with our own socket (`0.0.0.0:P` vs
        // `127.0.0.1:P`), so the old one closes first; on failure it comes back.
        drop(self.listener.take());
        let result = match bind_closed_port(addr).await {
            Ok(listener) => listener.local_addr().map(|bound| (listener, bound)),
            Err(err) => Err(err),
        };
        match result {
            Ok((listener, bound)) => {
                self.listener = Some(listener);
                self.addr = bound;
                Ok(bound)
            }
            Err(err) => {
                self.restore().await;
                Err(err)
            }
        }
    }

    async fn restore(&mut self) {
        match bind_closed_port(self.addr).await {
            Ok(listener) => self.listener = Some(listener),
            Err(err) => tracing::error!(addr = %self.addr, "cannot bind the listen address again: {err}"),
        }
    }
}

impl Listener for SwapListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            let Some(listener) = &self.listener else {
                // Lost after a failed move: keep trying the last good address.
                tokio::time::sleep(Duration::from_secs(1)).await;
                self.restore().await;
                continue;
            };
            tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((stream, remote)) => {
                        let _ = stream.set_nodelay(true);
                        return (stream, remote);
                    }
                    Err(err) if is_connection_error(&err) => {}
                    Err(err) => {
                        // Like axum's own listener: e.g. too many open files; wait for some to close.
                        tracing::error!("accept error: {err}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                },
                Some(request) = self.requests.recv() => {
                    let result = self.rebind(request.addr).await;
                    let _ = request.reply.send(result);
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.addr)
    }
}

/// Binds a port whose previous listener was just closed. A child process forked meanwhile holds
/// a copy of the old socket until it execs (close-on-exec), so `AddrInUse` is retried briefly.
async fn bind_closed_port(addr: SocketAddr) -> io::Result<TcpListener> {
    let mut attempt = 0;
    loop {
        match TcpListener::bind(addr).await {
            Err(err) if err.kind() == io::ErrorKind::AddrInUse && attempt < 20 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            result => return result,
        }
    }
}

fn is_connection_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
    )
}

/// Whether other devices can connect at all (the address is not loopback).
pub fn is_network(addr: SocketAddr) -> bool {
    !addr.ip().to_canonical().is_loopback()
}

/// Whether a listener bound to `bound` still accepts connections made to `local`.
pub(crate) fn covers(bound: SocketAddr, local: SocketAddr) -> bool {
    if bound.port() != local.port() {
        return false;
    }
    let local_ip = local.ip().to_canonical();
    match bound.ip() {
        // A `[::]` listener is dual-stack (the OS default).
        IpAddr::V6(ip) if ip.is_unspecified() => true,
        IpAddr::V4(ip) if ip.is_unspecified() => local_ip.is_ipv4(),
        ip => ip.to_canonical() == local_ip,
    }
}

/// The address the switch moves to: all interfaces or loopback, same family and port.
pub(crate) fn switch_target(current: SocketAddr, allow_network: bool) -> SocketAddr {
    let ip: IpAddr = match (current.ip().to_canonical(), allow_network) {
        (IpAddr::V4(_), true) => Ipv4Addr::UNSPECIFIED.into(),
        (IpAddr::V4(_), false) => Ipv4Addr::LOCALHOST.into(),
        (IpAddr::V6(_), true) => Ipv6Addr::UNSPECIFIED.into(),
        (IpAddr::V6(_), false) => Ipv6Addr::LOCALHOST.into(),
    };
    SocketAddr::new(ip, current.port())
}

/// Records the bound address in `<data_dir>/listen` for `coocoo pair` and `coocoo status`.
pub(crate) fn record_listen(paths: &Paths, addr: SocketAddr) {
    let file = paths.listen_file();
    if let Err(err) = std::fs::write(&file, addr.to_string()) {
        tracing::warn!(file = %file.display(), "cannot record the listen address: {err}");
    }
}

// ─── Addresses other devices can use ─────────────────────────────────────────────────────────

/// What kind of network an address belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AddressKind {
    /// Private LAN address (RFC 1918, IPv6 unique local).
    Lan,
    /// Tailscale address (100.64.0.0/10, fd7a:115c:a1e0::/48) or MagicDNS name.
    Tailscale,
    /// Anything else (public, link-local, virtual bridges).
    Other,
}

/// One address of this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub ip: IpAddr,
}

/// An address to put into a pairing link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// IP address or host name.
    pub host: String,
    pub kind: AddressKind,
    pub interface: Option<String>,
}

impl Candidate {
    /// `http://host:port/#token=…`.
    pub fn url(&self, port: u16, token: &str) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("http://{host}:{port}/#token={token}")
    }
}

/// Addresses through which a daemon bound to `bound` can be reached, most likely first:
/// private LAN IPv4 (the interface of the default route first), Tailscale, other addresses;
/// virtual/bridge interfaces and link-local addresses only when nothing else exists. Empty
/// while the daemon listens on loopback.
pub fn candidates(interfaces: &[Interface], route: Option<IpAddr>, bound: SocketAddr) -> Vec<Candidate> {
    let bound_ip = bound.ip().to_canonical();
    if bound_ip.is_loopback() {
        return Vec::new();
    }
    if !bound_ip.is_unspecified() {
        let name = interfaces.iter().find(|i| i.ip.to_canonical() == bound_ip).map(|i| i.name.clone());
        let (_, kind) = rank(name.as_deref().unwrap_or_default(), bound_ip);
        return vec![Candidate { host: bound_ip.to_string(), kind, interface: name }];
    }
    // A `0.0.0.0` listener takes IPv4 only; `[::]` is dual-stack.
    let v6 = bound_ip.is_ipv6();
    let mut ranked: Vec<(u8, bool, usize, &Interface, IpAddr, AddressKind)> = Vec::new();
    let mut v6_interfaces: Vec<&str> = Vec::new();
    for (index, iface) in interfaces.iter().enumerate() {
        let ip = iface.ip.to_canonical();
        // IPv6 link-local addresses need a zone id, which browsers do not take in URLs.
        let v6_link_local = matches!(ip, IpAddr::V6(ip) if ip.segments()[0] & 0xffc0 == 0xfe80);
        if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || (ip.is_ipv6() && !v6) || v6_link_local {
            continue;
        }
        if ranked.iter().any(|r| r.4 == ip) {
            continue;
        }
        if ip.is_ipv6() {
            // One IPv6 address per interface (hosts often carry several temporary ones).
            if v6_interfaces.contains(&iface.name.as_str()) {
                continue;
            }
            v6_interfaces.push(&iface.name);
        }
        let (group, kind) = rank(&iface.name, ip);
        ranked.push((group, Some(ip) != route, index, iface, ip, kind));
    }
    ranked.sort_by_key(|r| (r.0, r.4.is_ipv6(), r.1, r.2));
    if ranked.iter().any(|r| r.0 < GROUP_VIRTUAL) {
        ranked.retain(|r| r.0 < GROUP_VIRTUAL);
    }
    ranked
        .into_iter()
        .map(|(_, _, _, iface, ip, kind)| Candidate { host: ip.to_string(), kind, interface: Some(iface.name.clone()) })
        .collect()
}

const GROUP_VIRTUAL: u8 = 4;

/// Sort group and kind of one address.
fn rank(interface: &str, ip: IpAddr) -> (u8, AddressKind) {
    if is_tailscale(ip) {
        return (1, AddressKind::Tailscale);
    }
    let private = match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.segments()[0] & 0xfe00 == 0xfc00,
    };
    let link_local = match ip {
        IpAddr::V4(ip) => ip.is_link_local(),
        IpAddr::V6(ip) => ip.segments()[0] & 0xffc0 == 0xfe80,
    };
    let kind = if private { AddressKind::Lan } else { AddressKind::Other };
    if link_local {
        (5, AddressKind::Other)
    } else if is_virtual(interface) {
        (GROUP_VIRTUAL, kind)
    } else if private && ip.is_ipv4() {
        (0, kind)
    } else if private {
        (2, kind)
    } else {
        (3, kind)
    }
}

fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            a == 100 && (64..128).contains(&b)
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// Container, VM and system bridges that other devices cannot reach.
fn is_virtual(interface: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "docker", "br-", "virbr", "veth", "vmnet", "vboxnet", "lxc", "lxd", "cni", "flannel", "cali", "podman",
        "bridge", "vnic", "awdl", "llw", "anpi", "ap1", "ham", "zt",
    ];
    PREFIXES.iter().any(|p| interface.starts_with(p))
}

/// The machine's interface addresses (up and running).
#[cfg(unix)]
pub fn interfaces() -> Vec<Interface> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list we free below.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return out;
    }
    let up = (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_uint;
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: `cur` is a node of the list returned by getifaddrs, valid until freeifaddrs.
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_addr.is_null() || ifa.ifa_flags & up != up {
            continue;
        }
        // SAFETY: `ifa_addr` is non-null; its family says which sockaddr it is.
        let ip = unsafe {
            match i32::from((*ifa.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let sin = &*ifa.ifa_addr.cast::<libc::sockaddr_in>();
                    IpAddr::V4(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)))
                }
                libc::AF_INET6 => {
                    let sin6 = &*ifa.ifa_addr.cast::<libc::sockaddr_in6>();
                    IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr))
                }
                _ => continue,
            }
        };
        // SAFETY: `ifa_name` is a NUL-terminated string owned by the list.
        let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
        out.push(Interface { name, ip });
    }
    // SAFETY: `head` came from getifaddrs and is freed once.
    unsafe { libc::freeifaddrs(head) };
    out
}

#[cfg(not(unix))]
pub fn interfaces() -> Vec<Interface> {
    route_ipv4().map(|ip| vec![Interface { name: String::new(), ip }]).unwrap_or_default()
}

/// The IPv4 source address of the default route (a UDP "connect" sends no packets).
pub fn route_ipv4() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// This machine's Tailscale MagicDNS name (`box.tailnet.ts.net`), asked once.
async fn tailscale_name() -> Option<String> {
    static NAME: OnceCell<Option<String>> = OnceCell::const_new();
    NAME.get_or_init(|| async {
        for cli in ["tailscale", "/Applications/Tailscale.app/Contents/MacOS/Tailscale"] {
            let mut cmd = tokio::process::Command::new(cli);
            cmd.args(["status", "--json", "--peers=false"])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(3), cmd.output()).await else { continue };
            if !out.status.success() {
                continue;
            }
            let status: Value = serde_json::from_slice(&out.stdout).ok()?;
            let name = status.pointer("/Self/DNSName")?.as_str()?.trim_end_matches('.');
            return (!name.is_empty()).then(|| name.to_owned());
        }
        None
    })
    .await
    .clone()
}

/// [`candidates`] for this machine, with the Tailscale name before the Tailscale addresses.
pub async fn reachable_addresses(bound: SocketAddr) -> Vec<Candidate> {
    let mut list = candidates(&interfaces(), route_ipv4(), bound);
    if let Some(pos) = list.iter().position(|c| c.kind == AddressKind::Tailscale)
        && let Some(name) = tailscale_name().await
    {
        list.insert(pos, Candidate { host: name, kind: AddressKind::Tailscale, interface: None });
    }
    list
}

/// SVG QR code for a pairing link.
fn qr_svg(text: &str) -> Option<String> {
    let qr = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let svg = qr.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).quiet_zone(true).build();
    // Drop the XML declaration; the UI shows it as an image.
    Some(svg.find("<svg").map_or(svg.clone(), |start| svg[start..].to_owned()))
}

// ─── `system.network` ────────────────────────────────────────────────────────────────────────

/// `system.network` result.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NetworkInfo {
    /// Address the daemon listens on now.
    bound: SocketAddr,
    /// `listen` in `config.toml`.
    configured: SocketAddr,
    /// Other devices can connect (the bound address is not loopback).
    allow_network: bool,
    /// `"commandLine"` (`--listen`) or `"fallback"` (desktop app on a temporary port).
    #[serde(skip_serializing_if = "Option::is_none")]
    overridden: Option<&'static str>,
    /// How the asking connection reached this daemon: `"local"` (loopback), `"network"` (a
    /// client over the network), `"fleetLink"` (a peer daemon's link over the network).
    connection: &'static str,
    /// Fleet links of other daemons that reach this one over the network (switching off cuts them).
    network_links: usize,
    /// Links for other devices, most likely first; empty while loopback-only.
    links: Vec<Link>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    host: String,
    kind: AddressKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    interface: Option<String>,
    /// The asking client reached the daemon through this address.
    proven: bool,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    qr_svg: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct NetworkParams {
    allow_network: Option<bool>,
    /// Switch even though the asking client loses its connection.
    #[serde(default)]
    force: bool,
}

impl App {
    pub(crate) async fn network_method(self: &Arc<Self>, caller: &Caller, p: Value) -> ApiResult<Value> {
        let p: NetworkParams = if p.is_null() { NetworkParams::default() } else { params(p)? };
        let conn = caller.conn.as_ref().and_then(|c| Some((c.addr?, c.peer.load(Ordering::Relaxed))));
        if let Some(allow) = p.allow_network {
            self.switch_network(allow, p.force, conn).await?;
        }
        ok(self.network_info(conn).await)
    }

    async fn switch_network(&self, allow: bool, force: bool, conn: Option<(ConnAddr, bool)>) -> ApiResult<()> {
        let _guard = self.listen.lock.lock().await;
        match self.listen.overridden {
            Some(ListenOverride::CommandLine(addr)) => Err(ApiError::conflict(format!(
                "the listen address is set with `--listen {addr}`; restart the daemon without it to change it here"
            ))),
            Some(ListenOverride::Fallback(_)) => {
                // The desktop app runs on a temporary port: only the stored setting changes.
                let changed = {
                    let mut config = self.config.lock();
                    let changed = is_network(config.listen) != allow;
                    if changed {
                        config.listen = switch_target(config.listen, allow);
                    }
                    changed
                };
                if changed {
                    self.save_config();
                }
                Ok(())
            }
            None => {
                let bound = self.listen.current();
                if is_network(bound) == allow {
                    return Ok(());
                }
                let target = switch_target(bound, allow);
                if let Some((addr, peer)) = conn
                    && !covers(target, addr.local)
                {
                    if peer {
                        return Err(ApiError::new(
                            "forbidden",
                            format!(
                                "the fleet reaches this host over the network ({}); limiting it to this computer would cut that link — link it over SSH first",
                                addr.local
                            ),
                        ));
                    }
                    if !force {
                        return Err(ApiError::conflict(format!(
                            "this client is connected through {} and would lose its connection",
                            addr.local
                        )));
                    }
                }
                let cut = self.listen.links_cut_by(target);
                if cut > 0 && !force {
                    return Err(ApiError::conflict(format!(
                        "{cut} fleet link(s) of other hosts reach this daemon over the network and would be cut"
                    )));
                }
                let (reply, answer) = oneshot::channel();
                let gone = || ApiError::unavailable("daemon is shutting down");
                self.listen.rebind.send(Rebind { addr: target, reply }).await.map_err(|_| gone())?;
                let new = answer.await.map_err(|_| gone())?.map_err(|err| bind_error(target, err))?;
                self.listen.bound.send_replace(new);
                record_listen(&self.paths, new);
                self.config.lock().listen = new;
                self.save_config();
                tracing::info!(%new, "listen address changed");
                Ok(())
            }
        }
    }

    async fn network_info(&self, conn: Option<(ConnAddr, bool)>) -> NetworkInfo {
        let bound = self.listen.current();
        let port = bound.port();
        let token = self.token.as_str();
        let connection = match conn {
            Some((addr, peer)) if is_network(addr.local) => {
                if peer {
                    "fleetLink"
                } else {
                    "network"
                }
            }
            _ => "local",
        };
        let mut candidates = if is_network(bound) { reachable_addresses(bound).await } else { Vec::new() };
        // The address the asking client used is known to work.
        let proven = conn
            .map(|(addr, _)| addr.local)
            .filter(|local| is_network(*local) && covers(bound, *local))
            .map(|local| local.ip().to_canonical().to_string());
        if let Some(proven) = &proven {
            let found = candidates.iter().position(|c| &c.host == proven);
            let candidate = match found {
                Some(pos) => candidates.remove(pos),
                None => {
                    let ip: IpAddr = proven.parse().unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
                    Candidate { host: proven.clone(), kind: rank("", ip).1, interface: None }
                }
            };
            candidates.insert(0, candidate);
        }
        let links = candidates
            .into_iter()
            .map(|c| {
                let url = c.url(port, token);
                Link {
                    proven: proven.as_ref() == Some(&c.host),
                    qr_svg: qr_svg(&url),
                    host: c.host,
                    kind: c.kind,
                    interface: c.interface,
                    url,
                }
            })
            .collect();
        NetworkInfo {
            bound,
            configured: self.config.lock().listen,
            allow_network: is_network(bound),
            overridden: self.listen.overridden.map(|o| match o {
                ListenOverride::CommandLine(_) => "commandLine",
                ListenOverride::Fallback(_) => "fallback",
            }),
            connection,
            network_links: self.listen.links_cut_by(switch_target(bound, false)),
            links,
        }
    }
}

fn bind_error(addr: SocketAddr, err: io::Error) -> ApiError {
    match err.kind() {
        io::ErrorKind::AddrInUse => {
            ApiError::conflict(format!("cannot listen on {addr}: port {} is used by another program", addr.port()))
        }
        _ => ApiError::unavailable(format!("cannot listen on {addr}: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(name: &str, ip: &str) -> Interface {
        Interface { name: name.into(), ip: ip.parse().unwrap() }
    }

    fn hosts(list: &[Candidate]) -> Vec<&str> {
        list.iter().map(|c| c.host.as_str()).collect()
    }

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn candidates_order_and_filter() {
        let ifaces = [
            iface("lo", "127.0.0.1"),
            iface("lo", "::1"),
            iface("docker0", "172.17.0.1"),
            iface("br-1ca7d91141c8", "172.27.0.1"),
            iface("tailscale0", "100.101.102.103"),
            iface("tailscale0", "fd7a:115c:a1e0::1234"),
            iface("wlan0", "10.0.0.7"),
            iface("en0", "192.168.178.45"),
            iface("en0", "fe80::1"),
            iface("en0", "fdb0:84c5::1"),
            iface("en0", "fdb0:84c5::2"),
            iface("en5", "169.254.10.20"),
        ];
        let route = Some("192.168.178.45".parse().unwrap());
        // Loopback-only: nothing to offer to other devices.
        assert!(candidates(&ifaces, route, addr("127.0.0.1:7421")).is_empty());
        assert!(candidates(&ifaces, route, addr("[::1]:7421")).is_empty());
        // 0.0.0.0: IPv4 only; default-route LAN first, then other LAN, then Tailscale; no
        // bridges, no link-local.
        let v4 = candidates(&ifaces, route, addr("0.0.0.0:7421"));
        assert_eq!(hosts(&v4), ["192.168.178.45", "10.0.0.7", "100.101.102.103"]);
        assert_eq!(v4[0].kind, AddressKind::Lan);
        assert_eq!(v4[0].interface.as_deref(), Some("en0"));
        assert_eq!(v4[2].kind, AddressKind::Tailscale);
        // [::]: IPv6 too, after IPv4 of the same group, one per interface, no link-local.
        let all = candidates(&ifaces, route, addr("[::]:7421"));
        assert_eq!(
            hosts(&all),
            ["192.168.178.45", "10.0.0.7", "100.101.102.103", "fd7a:115c:a1e0::1234", "fdb0:84c5::1"]
        );
        assert_eq!(all[4].url(7421, "t"), "http://[fdb0:84c5::1]:7421/#token=t");
    }

    #[test]
    fn candidates_fall_back_to_virtual_and_link_local() {
        let ifaces = [iface("lo", "127.0.0.1"), iface("en5", "169.254.10.20"), iface("bridge100", "192.168.64.1")];
        assert_eq!(hosts(&candidates(&ifaces, None, addr("0.0.0.0:7421"))), ["192.168.64.1", "169.254.10.20"]);
    }

    #[test]
    fn candidates_for_a_specific_address() {
        let ifaces = [iface("en0", "192.168.1.5"), iface("tailscale0", "100.64.0.9")];
        let list = candidates(&ifaces, None, addr("100.64.0.9:9000"));
        assert_eq!(list, [Candidate { host: "100.64.0.9".into(), kind: AddressKind::Tailscale, interface: Some("tailscale0".into()) }]);
        assert_eq!(list[0].url(9000, "abc"), "http://100.64.0.9:9000/#token=abc");
    }

    #[test]
    fn coverage_and_targets() {
        assert!(covers(addr("0.0.0.0:7421"), addr("127.0.0.1:7421")));
        assert!(covers(addr("0.0.0.0:7421"), addr("192.168.1.5:7421")));
        assert!(!covers(addr("0.0.0.0:7421"), addr("192.168.1.5:7422")));
        assert!(!covers(addr("127.0.0.1:7421"), addr("192.168.1.5:7421")));
        assert!(covers(addr("[::]:7421"), addr("[::ffff:192.168.1.5]:7421")));
        assert!(covers(addr("192.168.1.5:7421"), addr("[::ffff:192.168.1.5]:7421")));
        assert_eq!(switch_target(addr("127.0.0.1:7421"), true), addr("0.0.0.0:7421"));
        assert_eq!(switch_target(addr("192.168.1.5:9000"), false), addr("127.0.0.1:9000"));
        assert_eq!(switch_target(addr("[::1]:7421"), true), addr("[::]:7421"));
        assert!(!is_network(addr("127.0.0.1:1")) && is_network(addr("0.0.0.0:1")));
    }
}
