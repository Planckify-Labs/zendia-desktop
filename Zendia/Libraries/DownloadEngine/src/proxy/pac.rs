// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Sandboxed Proxy Auto-Configuration (`FindProxyForURL`) evaluator powered by `boa_engine` with strict execution
//! limits, standard PAC helper functions, script caching, and `;` failover directive parsing.

use crate::error::EngineError;
use crate::net::primary_local_ipv4;
use boa_engine::vm::RuntimeLimits;
use boa_engine::{Context, JsArgs, JsResult, JsValue, NativeFunction, Source, js_string};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use zendia_download_protocol::ProxyProtocol;

/// Maximum loop iterations permitted inside a single `FindProxyForURL` call so a hostile PAC script never hangs.
const MAX_PAC_LOOP_ITERATIONS: u64 = 100_000;
/// Maximum call recursion depth permitted inside a PAC script.
const MAX_PAC_RECURSION: usize = 64;
/// Default cache TTL (`5 minutes`) for fetched PAC scripts.
const PAC_CACHE_TTL: Duration = Duration::from_secs(300);

/// One candidate route produced by a PAC return string or proxy configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyCandidate {
    Direct,
    Proxy {
        protocol: ProxyProtocol,
        host: String,
        port: u16,
        username: Option<String>,
        password: Option<String>,
        resolve_dns_through_proxy: bool,
    },
}

/// Standard JavaScript PAC helper library injected before evaluating the user/network PAC script.
const PAC_PRELUDE_JS: &str = r#"
function isPlainHostName(host) {
    return String(host).indexOf(".") === -1;
}

function dnsDomainIs(host, domain) {
    var h = String(host).toLowerCase();
    var d = String(domain).toLowerCase();
    return h.length >= d.length && h.substring(h.length - d.length) === d;
}

function localHostOrDomainIs(host, hostdom) {
    var h = String(host).toLowerCase();
    var hd = String(hostdom).toLowerCase();
    return h === hd || hd.indexOf(h + ".") === 0;
}

function dnsDomainLevels(host) {
    var parts = String(host).split(".");
    return parts.length > 0 ? parts.length - 1 : 0;
}

function isResolvable(host) {
    var ip = dnsResolve(host);
    return typeof ip === "string" && ip.length > 0;
}

var __PAC_DAYS = { SUN: 0, MON: 1, TUE: 2, WED: 3, THU: 4, FRI: 5, SAT: 6 };
var __PAC_MONTHS = { JAN: 0, FEB: 1, MAR: 2, APR: 3, MAY: 4, JUN: 5, JUL: 6, AUG: 7, SEP: 8, OCT: 9, NOV: 10, DEC: 11 };

function weekdayRange(wd1, wd2, gmt) {
    var now = new Date();
    var day = (wd2 === "GMT" || gmt === "GMT") ? now.getUTCDay() : now.getDay();
    var d1 = __PAC_DAYS[String(wd1).toUpperCase()];
    if (d1 === undefined) return false;
    if (wd2 === undefined || wd2 === "GMT") {
        return day === d1;
    }
    var d2 = __PAC_DAYS[String(wd2).toUpperCase()];
    if (d2 === undefined) return false;
    if (d1 <= d2) {
        return day >= d1 && day <= d2;
    }
    return day >= d1 || day <= d2;
}

function dateRange() {
    var args = Array.prototype.slice.call(arguments);
    var useGmt = args.length > 0 && args[args.length - 1] === "GMT";
    if (useGmt) args.pop();
    var now = new Date();
    var curYear = useGmt ? now.getUTCFullYear() : now.getFullYear();
    var curMon = useGmt ? now.getUTCMonth() : now.getMonth();
    var curDay = useGmt ? now.getUTCDate() : now.getDate();
    if (args.length === 1) {
        var a = args[0];
        if (typeof a === "number") return a > 31 ? curYear === a : curDay === a;
        var m = __PAC_MONTHS[String(a).toUpperCase()];
        return m !== undefined && curMon === m;
    }
    if (args.length === 2) {
        if (typeof args[0] === "number" && typeof args[1] === "number") {
            if (args[0] > 31) return curYear >= args[0] && curYear <= args[1];
            return curDay >= args[0] && curDay <= args[1];
        }
        var m1 = __PAC_MONTHS[String(args[0]).toUpperCase()];
        var m2 = __PAC_MONTHS[String(args[1]).toUpperCase()];
        if (m1 !== undefined && m2 !== undefined) {
            return m1 <= m2 ? (curMon >= m1 && curMon <= m2) : (curMon >= m1 || curMon <= m2);
        }
    }
    return true;
}

function timeRange() {
    var args = Array.prototype.slice.call(arguments);
    var useGmt = args.length > 0 && args[args.length - 1] === "GMT";
    if (useGmt) args.pop();
    var now = new Date();
    var h = useGmt ? now.getUTCHours() : now.getHours();
    var m = useGmt ? now.getUTCMinutes() : now.getMinutes();
    var s = useGmt ? now.getUTCSeconds() : now.getSeconds();
    var curSecs = h * 3600 + m * 60 + s;
    var startSecs = 0;
    var endSecs = 86399;
    if (args.length === 1) {
        startSecs = Number(args[0]) * 3600;
        endSecs = startSecs + 3599;
    } else if (args.length === 2) {
        startSecs = Number(args[0]) * 3600;
        endSecs = Number(args[1]) * 3600 + 3599;
    } else if (args.length === 4) {
        startSecs = Number(args[0]) * 3600 + Number(args[1]) * 60;
        endSecs = Number(args[2]) * 3600 + Number(args[3]) * 60 + 59;
    } else if (args.length >= 6) {
        startSecs = Number(args[0]) * 3600 + Number(args[1]) * 60 + Number(args[2]);
        endSecs = Number(args[3]) * 3600 + Number(args[4]) * 60 + Number(args[5]);
    }
    return startSecs <= endSecs
        ? (curSecs >= startSecs && curSecs <= endSecs)
        : (curSecs >= startSecs || curSecs <= endSecs);
}
"#;

/// Evaluates `FindProxyForURL(url, host)` on `pac_script` inside a bounded `boa_engine` context and parses the returned
/// failover chain into [`ProxyCandidate`] items.
pub fn evaluate_pac_script(
    pac_script: &str,
    target_url: &str,
    target_host: &str,
) -> Result<Vec<ProxyCandidate>, EngineError> {
    let mut context = Context::default();
    let mut limits = RuntimeLimits::default();
    limits.set_loop_iteration_limit(MAX_PAC_LOOP_ITERATIONS);
    limits.set_recursion_limit(MAX_PAC_RECURSION);
    limits.set_stack_size_limit(2048);
    context.set_runtime_limits(limits);

    context
        .register_global_builtin_callable(
            js_string!("myIpAddress"),
            0,
            NativeFunction::from_fn_ptr(pac_my_ip_address),
        )
        .map_err(|e| EngineError::protocol(format!("PAC init error: {e}")))?;
    context
        .register_global_builtin_callable(
            js_string!("dnsResolve"),
            1,
            NativeFunction::from_fn_ptr(pac_dns_resolve),
        )
        .map_err(|e| EngineError::protocol(format!("PAC init error: {e}")))?;
    context
        .register_global_builtin_callable(
            js_string!("shExpMatch"),
            2,
            NativeFunction::from_fn_ptr(pac_sh_exp_match),
        )
        .map_err(|e| EngineError::protocol(format!("PAC init error: {e}")))?;
    context
        .register_global_builtin_callable(js_string!("isInNet"), 3, NativeFunction::from_fn_ptr(pac_is_in_net))
        .map_err(|e| EngineError::protocol(format!("PAC init error: {e}")))?;

    context
        .eval(Source::from_bytes(PAC_PRELUDE_JS))
        .map_err(|e| EngineError::protocol(format!("PAC prelude failed: {e}")))?;
    context
        .eval(Source::from_bytes(pac_script))
        .map_err(|e| EngineError::protocol(format!("PAC script syntax/runtime error: {e}")))?;

    let url_lit = serde_json::to_string(target_url).unwrap_or_else(|_| "\"\"".to_string());
    let host_lit = serde_json::to_string(target_host).unwrap_or_else(|_| "\"\"".to_string());
    let call_expr = format!("FindProxyForURL({url_lit}, {host_lit})");

    let value = context
        .eval(Source::from_bytes(&call_expr))
        .map_err(|e| EngineError::protocol(format!("PAC FindProxyForURL failed: {e}")))?;
    let raw_str = value
        .to_string(&mut context)
        .map_err(|e| EngineError::protocol(format!("PAC return value conversion failed: {e}")))?
        .to_std_string_escaped();

    let chain = parse_pac_return_string(&raw_str);
    if chain.is_empty() {
        Ok(vec![ProxyCandidate::Direct])
    } else {
        Ok(chain)
    }
}

fn pac_my_ip_address(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(js_string!(primary_local_ipv4())))
}

fn pac_dns_resolve(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let host = args.get_or_undefined(0).to_string(ctx)?.to_std_string_escaped();
    match resolve_ipv4_sync(&host) {
        Some(ip) => Ok(JsValue::from(js_string!(ip.to_string()))),
        None => Ok(JsValue::null()),
    }
}

fn pac_sh_exp_match(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = args.get_or_undefined(0).to_string(ctx)?.to_std_string_escaped();
    let pat = args.get_or_undefined(1).to_string(ctx)?.to_std_string_escaped();
    Ok(JsValue::from(shell_glob_match(&text, &pat)))
}

fn pac_is_in_net(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let host_or_ip = args.get_or_undefined(0).to_string(ctx)?.to_std_string_escaped();
    let pattern_s = args.get_or_undefined(1).to_string(ctx)?.to_std_string_escaped();
    let mask_s = args.get_or_undefined(2).to_string(ctx)?.to_std_string_escaped();

    let Some(ip) = resolve_ipv4_sync(&host_or_ip) else {
        return Ok(JsValue::from(false));
    };
    let Ok(pattern) = pattern_s.trim().parse::<Ipv4Addr>() else {
        return Ok(JsValue::from(false));
    };
    let Ok(mask) = mask_s.trim().parse::<Ipv4Addr>() else {
        return Ok(JsValue::from(false));
    };
    let ip_u = u32::from(ip);
    let pat_u = u32::from(pattern);
    let mask_u = u32::from(mask);
    Ok(JsValue::from((ip_u & mask_u) == (pat_u & mask_u)))
}

fn resolve_ipv4_sync(host_or_ip: &str) -> Option<Ipv4Addr> {
    let clean = host_or_ip.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(v4) = clean.parse::<Ipv4Addr>() {
        return Some(v4);
    }
    for ip in crate::dns::lookup_hosts_file(clean) {
        if let IpAddr::V4(v4) = ip {
            return Some(v4);
        }
    }
    (clean, 0).to_socket_addrs().ok()?.find_map(|sa| match sa.ip() {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(_) => None,
    })
}

/// Matches `text` against a PAC `shExpMatch` shell wildcard pattern (`*` = any sequence, `?` = any single char).
pub fn shell_glob_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Parses a PAC `FindProxyForURL` result string such as `"PROXY p1.example:8080; SOCKS5 127.0.0.1:1080; DIRECT"`.
pub fn parse_pac_return_string(raw: &str) -> Vec<ProxyCandidate> {
    let mut out = Vec::new();
    for directive in raw.split(';') {
        let trimmed = directive.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("DIRECT") {
            out.push(ProxyCandidate::Direct);
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(kind) = parts.next() else {
            continue;
        };
        let Some(host_port) = parts.next() else {
            continue;
        };
        let kind_upper = kind.to_ascii_uppercase();
        let default_port = match kind_upper.as_str() {
            "HTTPS" => 443,
            "SOCKS" | "SOCKS5" | "SOCKS4" => 1080,
            _ => 8080,
        };
        let Some((host, port)) = split_host_and_port(host_port, default_port) else {
            continue;
        };
        match kind_upper.as_str() {
            "PROXY" | "HTTP" => out.push(ProxyCandidate::Proxy {
                protocol: ProxyProtocol::Http,
                host,
                port,
                username: None,
                password: None,
                resolve_dns_through_proxy: true,
            }),
            "HTTPS" => out.push(ProxyCandidate::Proxy {
                protocol: ProxyProtocol::Https,
                host,
                port,
                username: None,
                password: None,
                resolve_dns_through_proxy: true,
            }),
            // Browsers treat `SOCKS` and `SOCKS5` in PAC as SOCKS5 with remote name resolution (`socks5h`).
            "SOCKS5" | "SOCKS" => out.push(ProxyCandidate::Proxy {
                protocol: ProxyProtocol::Socks5,
                host,
                port,
                username: None,
                password: None,
                resolve_dns_through_proxy: true,
            }),
            "SOCKS4" => out.push(ProxyCandidate::Proxy {
                protocol: ProxyProtocol::Socks4a,
                host,
                port,
                username: None,
                password: None,
                resolve_dns_through_proxy: true,
            }),
            _ => {}
        }
    }
    out
}

pub(crate) fn split_host_and_port(raw: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (v6_host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok()?,
            None => default_port,
        };
        return Some((v6_host.to_string(), port));
    }
    if let Some((h, p)) = trimmed.rsplit_once(':')
        && !h.contains(':')
        && let Ok(port) = p.parse::<u16>()
    {
        if h.is_empty() {
            return None;
        }
        return Some((h.to_string(), port));
    }
    Some((trimmed.to_string(), default_port))
}

#[derive(Clone)]
struct CachedPacScript {
    script: String,
    fetched_at: Instant,
}

/// TTL cache for PAC scripts fetched from `http://`, `https://`, `file://`, or `data:` URLs.
#[derive(Default)]
pub struct PacCache {
    entries: Mutex<HashMap<String, CachedPacScript>>,
}

impl PacCache {
    pub fn get_fresh(&self, url: &str) -> Option<String> {
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = g.get(url) {
            if Instant::now().duration_since(entry.fetched_at) < PAC_CACHE_TTL {
                return Some(entry.script.clone());
            }
            g.remove(url);
        }
        None
    }

    pub fn insert(&self, url: String, script: String) {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).insert(
            url,
            CachedPacScript {
                script,
                fetched_at: Instant::now(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_pac_helpers_and_parses_failover_chain() {
        let script = r#"
            function FindProxyForURL(url, host) {
                if (isPlainHostName(host) || dnsDomainIs(host, ".internal.corp") || isInNet("10.20.30.40", "10.20.0.0", "255.255.0.0") && shExpMatch(url, "*/local/*")) {
                    return "DIRECT";
                }
                return "PROXY 127.0.0.1:19999; SOCKS5 127.0.0.1:1080; DIRECT";
            }
        "#;

        let direct = evaluate_pac_script(script, "http://files.internal.corp/pkg.zip", "files.internal.corp").unwrap();
        assert_eq!(direct, vec![ProxyCandidate::Direct]);

        let local_match =
            evaluate_pac_script(script, "https://cdn.example.com/local/a.bin", "cdn.example.com").unwrap();
        assert_eq!(local_match, vec![ProxyCandidate::Direct]);

        let external =
            evaluate_pac_script(script, "https://releases.example.com/app.iso", "releases.example.com").unwrap();
        assert_eq!(
            external,
            vec![
                ProxyCandidate::Proxy {
                    protocol: ProxyProtocol::Http,
                    host: "127.0.0.1".to_string(),
                    port: 19999,
                    username: None,
                    password: None,
                    resolve_dns_through_proxy: true,
                },
                ProxyCandidate::Proxy {
                    protocol: ProxyProtocol::Socks5,
                    host: "127.0.0.1".to_string(),
                    port: 1080,
                    username: None,
                    password: None,
                    resolve_dns_through_proxy: true,
                },
                ProxyCandidate::Direct,
            ]
        );
    }

    #[test]
    fn terminates_infinite_loop_in_hostile_pac_script() {
        let hostile = r#"
            function FindProxyForURL(url, host) {
                while (true) {}
                return "DIRECT";
            }
        "#;
        let res = evaluate_pac_script(hostile, "https://example.com/file.bin", "example.com");
        assert!(res.is_err(), "infinite loop in PAC must abort via RuntimeLimits");
    }
}
