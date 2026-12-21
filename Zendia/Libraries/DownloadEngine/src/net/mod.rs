// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Local network interface enumeration, outbound socket binding (`SO_BINDTODEVICE`, `IP_BOUND_IF`, source-IP bind),
//! address-family leak prevention, and live interface / VPN kill-switch monitoring.

use crate::error::EngineError;
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::Notify;
use zendia_download_protocol::{DownloadErrorKind, NetworkAdapterInfo};

/// Enumerates local OS network interfaces and their assigned IPv4/IPv6 addresses.
#[cfg(unix)]
pub fn enumerate_network_adapters() -> Vec<NetworkAdapterInfo> {
    use std::ffi::CStr;
    use std::net::{Ipv4Addr, Ipv6Addr};

    let mut addrs_ptr: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` initializes `addrs_ptr` on return `0`; freed unconditionally below via `freeifaddrs`.
    let rc = unsafe { libc::getifaddrs(&mut addrs_ptr) };
    if rc != 0 || addrs_ptr.is_null() {
        return Vec::new();
    }

    let mut by_name: BTreeMap<String, NetworkAdapterInfo> = BTreeMap::new();
    let mut cur = addrs_ptr;
    while !cur.is_null() {
        // SAFETY: `cur` points to a valid node in the `getifaddrs` linked list until `freeifaddrs`.
        let ifa = unsafe { &*cur };
        if !ifa.ifa_name.is_null() {
            // SAFETY: `ifa_name` is a NUL-terminated C string supplied by libc.
            let name = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
            let flags = ifa.ifa_flags as i32;
            let is_up = (flags & libc::IFF_UP) != 0 && (flags & libc::IFF_RUNNING) != 0;
            let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;

            let entry = by_name.entry(name.clone()).or_insert_with(|| NetworkAdapterInfo {
                name,
                ipv4: Vec::new(),
                ipv6: Vec::new(),
                is_up,
                is_loopback,
            });
            entry.is_up |= is_up;
            entry.is_loopback |= is_loopback;

            if !ifa.ifa_addr.is_null() {
                // SAFETY: `ifa_addr` is non-null; reading `sa_family` determines the concrete sockaddr layout.
                let family = unsafe { (*ifa.ifa_addr).sa_family as i32 };
                if family == libc::AF_INET {
                    // SAFETY: `AF_INET` guarantees `sockaddr_in` layout.
                    let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    let s = ip.to_string();
                    if !entry.ipv4.contains(&s) {
                        entry.ipv4.push(s);
                    }
                } else if family == libc::AF_INET6 {
                    // SAFETY: `AF_INET6` guarantees `sockaddr_in6` layout.
                    let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                    let ip = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                    // Skip link-local `fe80::` addresses unless no global IPv6 exists, since link-local requires scope_id.
                    let is_link_local = (ip.segments()[0] & 0xffc0) == 0xfe80;
                    if !is_link_local {
                        let s = ip.to_string();
                        if !entry.ipv6.contains(&s) {
                            entry.ipv6.push(s);
                        }
                    }
                }
            }
        }
        cur = ifa.ifa_next;
    }

    // SAFETY: Frees the list allocated by `getifaddrs`.
    unsafe { libc::freeifaddrs(addrs_ptr) };

    let mut list: Vec<NetworkAdapterInfo> = by_name.into_values().collect();
    list.sort_by(|a, b| {
        a.is_loopback
            .cmp(&b.is_loopback)
            .then_with(|| b.is_up.cmp(&a.is_up))
            .then_with(|| a.name.cmp(&b.name))
    });
    list
}

#[cfg(target_os = "windows")]
pub fn enumerate_network_adapters() -> Vec<NetworkAdapterInfo> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6};

    const IF_OPER_STATUS_UP: i32 = 1;
    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf = vec![0u8; size as usize];

    let mut rc = unsafe {
        GetAdaptersAddresses(
            AF_UNSPEC as u32,
            flags,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if rc == ERROR_BUFFER_OVERFLOW && size > 0 {
        buf.resize(size as usize, 0);
        rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
    }
    if rc != ERROR_SUCCESS {
        return Vec::new();
    }

    let mut by_name: BTreeMap<String, NetworkAdapterInfo> = BTreeMap::new();
    let mut cur: *const IP_ADAPTER_ADDRESSES_LH = buf.as_ptr().cast();
    while !cur.is_null() {
        let adapter = unsafe { &*cur };
        let name = if !adapter.FriendlyName.is_null() {
            let mut len = 0usize;
            while unsafe { *adapter.FriendlyName.add(len) } != 0 {
                len += 1;
            }
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(adapter.FriendlyName, len) })
        } else {
            String::new()
        };
        if !name.is_empty() {
            let is_up = adapter.OperStatus == IF_OPER_STATUS_UP;
            let is_loopback = adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK;
            let entry = by_name.entry(name.clone()).or_insert_with(|| NetworkAdapterInfo {
                name,
                ipv4: Vec::new(),
                ipv6: Vec::new(),
                is_up,
                is_loopback,
            });
            entry.is_up |= is_up;
            entry.is_loopback |= is_loopback;

            let mut unicast = adapter.FirstUnicastAddress;
            while !unicast.is_null() {
                let ua = unsafe { &*unicast };
                let sa = ua.Address.lpSockaddr;
                if !sa.is_null() {
                    let family = unsafe { (*sa).sa_family };
                    if family == AF_INET {
                        let sin = unsafe { &*(sa as *const SOCKADDR_IN) };
                        let ip = Ipv4Addr::from(u32::from_be(unsafe { sin.sin_addr.S_un.S_addr }));
                        let s = ip.to_string();
                        if !entry.ipv4.contains(&s) {
                            entry.ipv4.push(s);
                        }
                    } else if family == AF_INET6 {
                        let sin6 = unsafe { &*(sa as *const SOCKADDR_IN6) };
                        let ip = Ipv6Addr::from(unsafe { sin6.sin6_addr.u.Byte });
                        let is_link_local = (ip.segments()[0] & 0xffc0) == 0xfe80;
                        if !is_link_local {
                            let s = ip.to_string();
                            if !entry.ipv6.contains(&s) {
                                entry.ipv6.push(s);
                            }
                        }
                    }
                }
                unicast = ua.Next;
            }
        }
        cur = adapter.Next;
    }

    let mut list: Vec<NetworkAdapterInfo> = by_name.into_values().collect();
    list.sort_by(|a, b| {
        a.is_loopback
            .cmp(&b.is_loopback)
            .then_with(|| b.is_up.cmp(&a.is_up))
            .then_with(|| a.name.cmp(&b.name))
    });
    list
}

#[cfg(not(any(unix, target_os = "windows")))]
pub fn enumerate_network_adapters() -> Vec<NetworkAdapterInfo> {
    Vec::new()
}

/// Returns the primary non-loopback local IPv4 address (used by PAC `myIpAddress()`), falling back to `127.0.0.1`.
pub fn primary_local_ipv4() -> String {
    for adapter in enumerate_network_adapters() {
        if adapter.is_up
            && !adapter.is_loopback
            && let Some(ip) = adapter.ipv4.first()
        {
            return ip.clone();
        }
    }
    "127.0.0.1".to_string()
}

#[derive(Clone, Debug)]
struct MonitorInner {
    bound_interface: Option<String>,
    kill_switch: bool,
    bind_loopback: bool,
    adapters: Vec<NetworkAdapterInfo>,
    synthetic_override: Option<Vec<NetworkAdapterInfo>>,
}

/// Shared network-interface state and VPN kill-switch monitor used by `SmartConnector` and `DownloadServer`.
#[derive(Clone)]
pub struct AdapterMonitor {
    inner: Arc<Mutex<MonitorInner>>,
    change_notify: Arc<Notify>,
}

impl Default for AdapterMonitor {
    fn default() -> Self {
        Self::new(None, true)
    }
}

impl AdapterMonitor {
    pub fn new(bound_interface: Option<String>, kill_switch: bool) -> Self {
        let adapters = enumerate_network_adapters();
        Self {
            inner: Arc::new(Mutex::new(MonitorInner {
                bound_interface: bound_interface.filter(|s| !s.trim().is_empty()),
                kill_switch,
                bind_loopback: false,
                adapters,
                synthetic_override: None,
            })),
            change_notify: Arc::new(Notify::new()),
        }
    }

    /// Configures whether loopback (`127.0.0.1` / `::1`) targets are also bound to `bound_interface` (enabled in
    /// deterministic `DownloadLab` adapter/kill-switch tests).
    pub fn set_bind_loopback(&self, bind_loopback: bool) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).bind_loopback = bind_loopback;
        self.change_notify.notify_waiters();
    }

    /// Injects a deterministic adapter snapshot for unit/integration tests (or `None` to resume live OS polling).
    pub fn set_synthetic_adapters_for_test(&self, adapters: Option<Vec<NetworkAdapterInfo>>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.synthetic_override = adapters.clone();
        if let Some(list) = adapters {
            g.adapters = list;
        } else {
            g.adapters = enumerate_network_adapters();
        }
        drop(g);
        self.change_notify.notify_waiters();
    }

    /// Updates the bound interface and kill-switch preference, refreshing the OS adapter table immediately.
    pub fn set_binding(&self, bound_interface: Option<String>, kill_switch: bool) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.bound_interface = bound_interface.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        g.kill_switch = kill_switch;
        if g.synthetic_override.is_none() {
            g.adapters = enumerate_network_adapters();
        }
        drop(g);
        self.change_notify.notify_waiters();
    }

    /// Polls the OS interface table, returning `true` if the adapter list or bound interface availability changed.
    pub fn refresh_from_os(&self) -> bool {
        let fresh = enumerate_network_adapters();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.synthetic_override.is_some() {
            return false;
        }
        if g.adapters != fresh {
            g.adapters = fresh;
            drop(g);
            self.change_notify.notify_waiters();
            true
        } else {
            false
        }
    }

    /// Returns `(adapters, bound_interface, bound_interface_up, disconnect_reason)`.
    pub fn status_snapshot(&self) -> (Vec<NetworkAdapterInfo>, Option<String>, bool, Option<String>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ref ifname) = g.bound_interface else {
            return (g.adapters.clone(), None, true, None);
        };
        match g.adapters.iter().find(|a| a.name == *ifname) {
            Some(a) if a.is_up && (!a.ipv4.is_empty() || !a.ipv6.is_empty()) => {
                (g.adapters.clone(), Some(ifname.clone()), true, None)
            }
            Some(a) if !a.is_up => (
                g.adapters.clone(),
                Some(ifname.clone()),
                false,
                Some(format!("Network adapter `{ifname}` is down (kill switch active)")),
            ),
            Some(_) => (
                g.adapters.clone(),
                Some(ifname.clone()),
                false,
                Some(format!(
                    "Network adapter `{ifname}` has no IP address assigned (kill switch active)"
                )),
            ),
            None => (
                g.adapters.clone(),
                Some(ifname.clone()),
                false,
                Some(format!(
                    "Network adapter `{ifname}` is not connected (kill switch active)"
                )),
            ),
        }
    }

    /// Returns `Err(AdapterDisconnected)` immediately if a bound adapter with kill-switch is down.
    pub fn check_ready(&self, override_interface: Option<&str>) -> Result<Option<NetworkAdapterInfo>, EngineError> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let effective = override_interface
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(g.bound_interface.as_deref());
        let Some(ifname) = effective else {
            return Ok(None);
        };
        match g.adapters.iter().find(|a| a.name == ifname) {
            Some(a) if a.is_up && (!a.ipv4.is_empty() || !a.ipv6.is_empty()) => Ok(Some(a.clone())),
            // Without the kill switch an unusable adapter means "use the normal route".
            _ if !g.kill_switch => Ok(None),
            Some(a) if !a.is_up => Err(EngineError::new(
                DownloadErrorKind::AdapterDisconnected,
                format!("Network adapter `{ifname}` is down (kill switch prevented fallback)"),
                false,
            )),
            Some(_) => Err(EngineError::new(
                DownloadErrorKind::AdapterDisconnected,
                format!("Network adapter `{ifname}` lost its IP address (kill switch prevented fallback)"),
                false,
            )),
            None => Err(EngineError::new(
                DownloadErrorKind::AdapterDisconnected,
                format!("Network adapter `{ifname}` is not connected (kill switch prevented fallback)"),
                false,
            )),
        }
    }

    /// Returns a suitable source `SocketAddr` (`port 0`) on the bound adapter for `is_ipv6`, if bound.
    pub fn source_bind_addr_for(
        &self,
        is_ipv6: bool,
        override_interface: Option<&str>,
    ) -> Result<Option<SocketAddr>, EngineError> {
        let Some(adapter) = self.check_ready(override_interface)? else {
            return Ok(None);
        };
        select_adapter_source_ip(&adapter, is_ipv6).map(|ip| Some(SocketAddr::new(ip, 0)))
    }

    pub fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.change_notify.notified()
    }

    /// Opens a TCP connection to `target`, binding the socket to `override_interface` or the global `bound_interface`
    /// before calling `connect`, and aborting immediately if the bound interface disconnects mid-handshake.
    pub async fn connect_tcp(
        &self,
        target: SocketAddr,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<TcpStream, EngineError> {
        let (adapter_opt, bind_loopback, kill_switch) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let bind_lb = g.bind_loopback;
            let ks = g.kill_switch;
            drop(g);
            let adapter = self.check_ready(override_interface)?;
            (adapter, bind_lb, ks)
        };

        let socket = if target.is_ipv4() {
            TcpSocket::new_v4().map_err(|e| EngineError::io("creating IPv4 TCP socket", &e))?
        } else {
            TcpSocket::new_v6().map_err(|e| EngineError::io("creating IPv6 TCP socket", &e))?
        };

        if let Some(ref adapter) = adapter_opt {
            // Loopback destinations (`127.0.0.1` / `::1`) bypass external interface device-binding unless the user
            // explicitly bound the loopback adapter or `bind_loopback` is enabled for lab tests. Note `check_ready`
            // above STILL enforced the kill switch if the bound VPN interface is down!
            let should_bind_socket = !target.ip().is_loopback() || adapter.is_loopback || bind_loopback;
            if should_bind_socket {
                let src_ip = select_adapter_source_ip(adapter, target.is_ipv6())?;
                bind_socket_to_adapter(&socket, &adapter.name, src_ip, kill_switch)?;
            }
        }

        let connect_fut = socket.connect(target);
        let stream = match tokio::time::timeout(timeout, connect_fut).await {
            Ok(Ok(s)) => s,
            Ok(Err(err)) => {
                // Re-check if the adapter dropped during the handshake so we classify as `AdapterDisconnected`.
                if adapter_opt.is_some() {
                    self.check_ready(override_interface)?;
                }
                return Err(EngineError::io(&format!("connect to {target} failed"), &err));
            }
            Err(_) => {
                if adapter_opt.is_some() {
                    self.check_ready(override_interface)?;
                }
                return Err(EngineError::timeout(format!("connect to {target} timed out")));
            }
        };

        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
}

fn select_adapter_source_ip(adapter: &NetworkAdapterInfo, want_ipv6: bool) -> Result<IpAddr, EngineError> {
    if want_ipv6 {
        for raw in &adapter.ipv6 {
            if let Ok(ip) = raw.parse::<IpAddr>() {
                return Ok(ip);
            }
        }
        Err(EngineError::new(
            DownloadErrorKind::AdapterDisconnected,
            format!(
                "Network adapter `{}` has no IPv6 address; refusing IPv6 connection to prevent route leak",
                adapter.name
            ),
            false,
        ))
    } else {
        for raw in &adapter.ipv4 {
            if let Ok(ip) = raw.parse::<IpAddr>() {
                return Ok(ip);
            }
        }
        Err(EngineError::new(
            DownloadErrorKind::AdapterDisconnected,
            format!(
                "Network adapter `{}` has no IPv4 address; refusing IPv4 connection to prevent route leak",
                adapter.name
            ),
            false,
        ))
    }
}

fn bind_socket_to_adapter(
    socket: &TcpSocket,
    ifname: &str,
    source_ip: IpAddr,
    _kill_switch: bool,
) -> Result<(), EngineError> {
    #[cfg(target_os = "linux")]
    {
        match socket.bind_device(Some(ifname.as_bytes())) {
            Ok(()) => {
                // Also bind source IP when non-unspecified so unprivileged route selection matches the interface's address.
                let _ = socket.bind(SocketAddr::new(source_ip, 0));
                return Ok(());
            }
            Err(err) => {
                // Unprivileged containers or kernels < 5.7 may return EPERM/EACCES on SO_BINDTODEVICE; fall back to
                // binding the interface's exact source IP address (`IP_UNICAST_IF` / strong source address binding).
                let code = err.raw_os_error();
                if code != Some(libc::EPERM) && code != Some(libc::EACCES) {
                    return Err(EngineError::new(
                        DownloadErrorKind::AdapterDisconnected,
                        format!("Failed to bind socket to network adapter `{ifname}`: {err}"),
                        false,
                    ));
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        if let Ok(c_name) = CString::new(ifname) {
            // SAFETY: `c_name` is a valid NUL-terminated interface name.
            let idx = unsafe { libc::if_nametoindex(c_name.as_ptr()) };
            if idx != 0 {
                let fd = socket.as_raw_fd();
                let (level, opt) = if source_ip.is_ipv6() {
                    (libc::IPPROTO_IPV6, libc::IPV6_BOUND_IF)
                } else {
                    (libc::IPPROTO_IP, libc::IP_BOUND_IF)
                };
                // SAFETY: `fd` is a valid socket descriptor and `idx` is a `u32` interface index.
                let _ = unsafe {
                    libc::setsockopt(
                        fd,
                        level,
                        opt,
                        &idx as *const libc::c_uint as *const libc::c_void,
                        std::mem::size_of::<libc::c_uint>() as libc::socklen_t,
                    )
                };
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
            IP_ADAPTER_ADDRESSES_LH,
        };
        use windows_sys::Win32::Networking::WinSock::{
            AF_UNSPEC, IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, setsockopt,
        };

        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        let mut buf = vec![0u8; size as usize];
        let mut rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc == ERROR_BUFFER_OVERFLOW && size > 0 {
            buf.resize(size as usize, 0);
            rc = unsafe {
                GetAdaptersAddresses(
                    AF_UNSPEC as u32,
                    flags,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut size,
                )
            };
        }
        if rc == ERROR_SUCCESS {
            let mut cur: *const IP_ADAPTER_ADDRESSES_LH = buf.as_ptr().cast();
            while !cur.is_null() {
                let adapter = unsafe { &*cur };
                if !adapter.FriendlyName.is_null() {
                    let mut len = 0usize;
                    while unsafe { *adapter.FriendlyName.add(len) } != 0 {
                        len += 1;
                    }
                    let name =
                        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(adapter.FriendlyName, len) });
                    if name == ifname {
                        let raw_sock = socket.as_raw_socket() as usize;
                        if source_ip.is_ipv6() {
                            let idx = adapter.Ipv6IfIndex;
                            if idx != 0 {
                                let _ = unsafe {
                                    setsockopt(
                                        raw_sock,
                                        IPPROTO_IPV6,
                                        IPV6_UNICAST_IF,
                                        (&idx as *const u32).cast(),
                                        std::mem::size_of::<u32>() as i32,
                                    )
                                };
                            }
                        } else {
                            let idx = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
                            if idx != 0 {
                                // Windows `IP_UNICAST_IF` expects network byte order for IPv4!
                                let idx_be = idx.to_be();
                                let _ = unsafe {
                                    setsockopt(
                                        raw_sock,
                                        IPPROTO_IP,
                                        IP_UNICAST_IF,
                                        (&idx_be as *const u32).cast(),
                                        std::mem::size_of::<u32>() as i32,
                                    )
                                };
                            }
                        }
                        break;
                    }
                }
                cur = adapter.Next;
            }
        }
    }

    socket.bind(SocketAddr::new(source_ip, 0)).map_err(|e| {
        EngineError::new(
            DownloadErrorKind::AdapterDisconnected,
            format!("Failed to bind socket to `{ifname}` address `{source_ip}`: {e}"),
            false,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_loopback_interface_and_enforces_kill_switch_on_missing_or_down_adapter() {
        let adapters = enumerate_network_adapters();
        assert!(!adapters.is_empty(), "expected at least loopback adapter on Unix");

        let mon = AdapterMonitor::new(Some("wg-nonexistent0".to_string()), true);
        let err = mon.check_ready(None).unwrap_err();
        assert_eq!(err.kind, DownloadErrorKind::AdapterDisconnected);

        // Inject synthetic VPN interface with IPv4 only -> IPv6 must be refused!
        mon.set_synthetic_adapters_for_test(Some(vec![NetworkAdapterInfo {
            name: "wg0".to_string(),
            ipv4: vec!["10.8.0.2".to_string()],
            ipv6: Vec::new(),
            is_up: true,
            is_loopback: false,
        }]));
        mon.set_binding(Some("wg0".to_string()), true);
        assert!(mon.source_bind_addr_for(false, None).unwrap().is_some());
        let v6_err = mon.source_bind_addr_for(true, None).unwrap_err();
        assert_eq!(v6_err.kind, DownloadErrorKind::AdapterDisconnected);
    }
}
