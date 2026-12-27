// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! aria2's JSON-RPC over Zendia's downloads, so programs made to hand downloads to aria2 (AriaNg and other web front
//! ends, browser add-ons, NAS dashboards, scripts) hand them to Zendia. The methods map to Zendia's own commands; a
//! download's `gid` is its id as 16 hexadecimal digits. Calls need the secret (`token:…` as the first parameter).
//! The server ([`server`]) listens on this computer only and refuses web pages from origins not allowed.

pub mod server;

use serde_json::{Value, json};

/// A download as the backend (Zendia's core) describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: u64,
    pub name: String,
    pub url: String,
    /// `queued`, `active`, `paused`, `waiting`, `complete`, `error`, `removed`.
    pub status: String,
    pub total: Option<u64>,
    pub done: u64,
    pub speed: u64,
    pub folder: Option<String>,
    pub path: Option<String>,
    pub error: Option<String>,
}

/// What the RPC asks of Zendia.
pub trait Backend: Send + Sync {
    /// Adds a download; its id, or `None` when it became a dialog (a magnet opens the torrent dialog).
    fn add_uri(
        &self,
        url: &str,
        folder: Option<String>,
        name: Option<String>,
        paused: bool,
    ) -> Result<Option<u64>, String>;
    fn list(&self) -> Vec<Item>;
    /// `pause`, `resume`, `cancel`, `remove`.
    fn control(&self, id: u64, action: &str) -> Result<(), String>;
    fn default_folder(&self) -> String;
}

pub const VERSION: &str = "1.37.0";

const METHODS: [&str; 32] = [
    "aria2.addUri",
    "aria2.addTorrent",
    "aria2.addMetalink",
    "aria2.remove",
    "aria2.forceRemove",
    "aria2.pause",
    "aria2.pauseAll",
    "aria2.forcePause",
    "aria2.forcePauseAll",
    "aria2.unpause",
    "aria2.unpauseAll",
    "aria2.tellStatus",
    "aria2.getUris",
    "aria2.getFiles",
    "aria2.getPeers",
    "aria2.getServers",
    "aria2.tellActive",
    "aria2.tellWaiting",
    "aria2.tellStopped",
    "aria2.changePosition",
    "aria2.changeUri",
    "aria2.getOption",
    "aria2.changeOption",
    "aria2.getGlobalOption",
    "aria2.changeGlobalOption",
    "aria2.getGlobalStat",
    "aria2.purgeDownloadResult",
    "aria2.removeDownloadResult",
    "aria2.getVersion",
    "aria2.getSessionInfo",
    "aria2.saveSession",
    "system.multicall",
];

pub const NOTIFICATIONS: [&str; 6] = [
    "aria2.onDownloadStart",
    "aria2.onDownloadPause",
    "aria2.onDownloadStop",
    "aria2.onDownloadComplete",
    "aria2.onDownloadError",
    "aria2.onBtDownloadComplete",
];

pub fn gid(id: u64) -> String {
    format!("{id:016x}")
}

fn id_of(gid: &str) -> Option<u64> {
    (gid.len() <= 16).then(|| u64::from_str_radix(gid, 16).ok()).flatten()
}

/// aria2's words for a state.
fn aria2_status(status: &str) -> &'static str {
    match status {
        "active" => "active",
        "paused" => "paused",
        "complete" => "complete",
        "error" => "error",
        "removed" => "removed",
        _ => "waiting",
    }
}

/// An item as aria2's status structure, with only `keys` when given.
pub fn status_of(item: &Item, keys: Option<&[String]>) -> Value {
    let folder = item.folder.clone().unwrap_or_default();
    let path = item.path.clone().unwrap_or_else(|| {
        if folder.is_empty() {
            item.name.clone()
        } else {
            format!("{folder}/{}", item.name)
        }
    });
    let total = item.total.unwrap_or(0).to_string();
    let done = item.done.to_string();
    let mut v = json!({
        "gid": gid(item.id),
        "status": aria2_status(&item.status),
        "totalLength": total,
        "completedLength": done,
        "uploadLength": "0",
        "downloadSpeed": item.speed.to_string(),
        "uploadSpeed": "0",
        "connections": if item.status == "active" { "1" } else { "0" },
        "numPieces": "0",
        "pieceLength": "0",
        "dir": folder,
        "files": [{
            "index": "1",
            "path": path,
            "length": total,
            "completedLength": done,
            "selected": "true",
            "uris": [{ "uri": item.url, "status": "used" }],
        }],
    });
    if let Some(e) = &item.error {
        v["errorCode"] = json!("1");
        v["errorMessage"] = json!(e);
    } else if item.status == "complete" {
        v["errorCode"] = json!("0");
    }
    if let Some(keys) = keys.filter(|k| !k.is_empty())
        && let Some(obj) = v.as_object()
    {
        return Value::Object(
            obj.iter()
                .filter(|(k, _)| keys.contains(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
    }
    v
}

struct Fault(i64, String);

fn fault(message: impl Into<String>) -> Fault {
    Fault(1, message.into())
}

/// The JSON-RPC handler: one request or a batch in, the answer out (`None` for notifications only).
pub struct Rpc<'a> {
    pub backend: &'a dyn Backend,
    pub secret: &'a str,
}

impl Rpc<'_> {
    pub fn handle(&self, request: &Value) -> Option<Value> {
        match request {
            Value::Array(batch) => {
                let answers: Vec<Value> = batch.iter().filter_map(|r| self.one(r)).collect();
                (!answers.is_empty()).then_some(Value::Array(answers))
            }
            single => self.one(single),
        }
    }

    fn one(&self, request: &Value) -> Option<Value> {
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request
            .get("params")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let result = self.call(method, params);
        let id = id?;
        Some(match result {
            Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
            Err(Fault(code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        })
    }

    /// Takes the `token:` parameter off `params`; refuses the call without the right one.
    fn authorize(&self, params: &mut Vec<Value>) -> Result<(), Fault> {
        let given = params
            .first()
            .and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("token:"))
            .map(str::to_string);
        if given.is_some() {
            params.remove(0);
        }
        if self.secret.is_empty()
            || given
                .as_deref()
                .is_some_and(|g| constant_time_eq(g.as_bytes(), self.secret.as_bytes()))
        {
            Ok(())
        } else {
            Err(fault("Unauthorized"))
        }
    }

    fn item(&self, gid_param: Option<&Value>) -> Result<Item, Fault> {
        let gid = gid_param
            .and_then(Value::as_str)
            .ok_or_else(|| fault("A gid is needed"))?;
        let id = id_of(gid).ok_or_else(|| fault(format!("GID {gid} is not valid")))?;
        self.backend
            .list()
            .into_iter()
            .find(|i| i.id == id)
            .ok_or_else(|| fault(format!("GID {gid} is not found")))
    }

    fn keys(v: Option<&Value>) -> Option<Vec<String>> {
        v.and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect())
    }

    fn call(&self, method: &str, mut params: Vec<Value>) -> Result<Value, Fault> {
        match method {
            "system.listMethods" => {
                return Ok(json!(
                    METHODS
                        .iter()
                        .chain(["system.listMethods", "system.listNotifications"].iter())
                        .collect::<Vec<_>>()
                ));
            }
            "system.listNotifications" => return Ok(json!(NOTIFICATIONS)),
            "system.multicall" => {
                let calls = params.first().and_then(Value::as_array).cloned().unwrap_or_default();
                let out: Vec<Value> = calls
                    .iter()
                    .map(|c| {
                        let m = c.get("methodName").and_then(Value::as_str).unwrap_or("");
                        let p = c.get("params").and_then(Value::as_array).cloned().unwrap_or_default();
                        if m == "system.multicall" {
                            return json!({ "code": 1, "message": "Recursive system.multicall forbidden." });
                        }
                        match self.call(m, p) {
                            Ok(v) => json!([v]),
                            Err(Fault(code, message)) => json!({ "code": code, "message": message }),
                        }
                    })
                    .collect();
                return Ok(Value::Array(out));
            }
            _ => {}
        }
        self.authorize(&mut params)?;
        let items = || self.backend.list();
        let stopped = |s: &str| matches!(s, "complete" | "error" | "removed");
        match method {
            "aria2.addUri" => {
                let uris: Vec<String> = params
                    .first()
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                // aria2 takes several mirrors of one file; Zendia downloads the first.
                let url = uris.first().ok_or_else(|| fault("No URI to download"))?;
                let opts = params.get(1).cloned().unwrap_or(Value::Null);
                let opt = |k: &str| opts.get(k).and_then(Value::as_str).map(str::to_string);
                let paused = opt("pause").as_deref() == Some("true");
                match self
                    .backend
                    .add_uri(url, opt("dir"), opt("out"), paused)
                    .map_err(fault)?
                {
                    Some(id) => Ok(json!(gid(id))),
                    None => Err(fault("Zendia opened the torrent in its torrent dialog")),
                }
            }
            "aria2.addTorrent" => Err(fault(
                "Send the magnet link with aria2.addUri, or open the .torrent in Zendia",
            )),
            "aria2.addMetalink" => Err(fault("Metalink is not supported")),
            "aria2.remove" | "aria2.forceRemove" => {
                let item = self.item(params.first())?;
                self.backend.control(item.id, "cancel").map_err(fault)?;
                Ok(json!(gid(item.id)))
            }
            "aria2.pause" | "aria2.forcePause" => {
                let item = self.item(params.first())?;
                self.backend.control(item.id, "pause").map_err(fault)?;
                Ok(json!(gid(item.id)))
            }
            "aria2.unpause" => {
                let item = self.item(params.first())?;
                self.backend.control(item.id, "resume").map_err(fault)?;
                Ok(json!(gid(item.id)))
            }
            "aria2.pauseAll" | "aria2.forcePauseAll" => {
                for i in items()
                    .into_iter()
                    .filter(|i| matches!(i.status.as_str(), "active" | "queued" | "waiting"))
                {
                    let _ = self.backend.control(i.id, "pause");
                }
                Ok(json!("OK"))
            }
            "aria2.unpauseAll" => {
                for i in items().into_iter().filter(|i| i.status == "paused") {
                    let _ = self.backend.control(i.id, "resume");
                }
                Ok(json!("OK"))
            }
            "aria2.tellStatus" => {
                let item = self.item(params.first())?;
                Ok(status_of(&item, Self::keys(params.get(1)).as_deref()))
            }
            "aria2.getUris" => {
                let item = self.item(params.first())?;
                Ok(json!([{ "uri": item.url, "status": "used" }]))
            }
            "aria2.getFiles" => {
                let item = self.item(params.first())?;
                Ok(status_of(&item, None)["files"].clone())
            }
            "aria2.getPeers" | "aria2.getServers" => {
                self.item(params.first())?;
                Ok(json!([]))
            }
            "aria2.tellActive" => {
                let keys = Self::keys(params.first());
                Ok(Value::Array(
                    items()
                        .iter()
                        .filter(|i| i.status == "active")
                        .map(|i| status_of(i, keys.as_deref()))
                        .collect(),
                ))
            }
            "aria2.tellWaiting" | "aria2.tellStopped" => {
                let offset = params.first().and_then(Value::as_i64).unwrap_or(0);
                let num = params.get(1).and_then(Value::as_u64).unwrap_or(1000) as usize;
                let keys = Self::keys(params.get(2));
                let want_stopped = method == "aria2.tellStopped";
                let mut list: Vec<Item> = items()
                    .into_iter()
                    .filter(|i| i.status != "active" && stopped(&i.status) == want_stopped)
                    .collect();
                list.sort_by_key(|i| i.id);
                // A negative offset counts from the end, backwards.
                let picked: Vec<Item> = if offset < 0 {
                    let end = list.len().saturating_sub((-offset - 1) as usize);
                    list[..end].iter().rev().take(num).cloned().collect()
                } else {
                    list.into_iter().skip(offset as usize).take(num).collect()
                };
                Ok(Value::Array(
                    picked.iter().map(|i| status_of(i, keys.as_deref())).collect(),
                ))
            }
            "aria2.changePosition" => Ok(json!(0)),
            "aria2.changeUri" => Ok(json!([0, 0])),
            "aria2.getOption" => {
                let item = self.item(params.first())?;
                Ok(json!({ "dir": item.folder.unwrap_or_default(), "out": item.name }))
            }
            "aria2.getGlobalOption" => {
                Ok(json!({ "dir": self.backend.default_folder(), "max-concurrent-downloads": "5" }))
            }
            // Zendia's own settings decide speed limits and connections; the calls are accepted.
            "aria2.changeOption" | "aria2.changeGlobalOption" => Ok(json!("OK")),
            "aria2.getGlobalStat" => {
                let all = items();
                let speed: u64 = all.iter().filter(|i| i.status == "active").map(|i| i.speed).sum();
                let count = |f: &dyn Fn(&Item) -> bool| all.iter().filter(|i| f(i)).count().to_string();
                Ok(json!({
                    "downloadSpeed": speed.to_string(),
                    "uploadSpeed": "0",
                    "numActive": count(&|i| i.status == "active"),
                    "numWaiting": count(&|i| !stopped(&i.status) && i.status != "active"),
                    "numStopped": count(&|i| stopped(&i.status)),
                    "numStoppedTotal": count(&|i| stopped(&i.status)),
                }))
            }
            "aria2.purgeDownloadResult" => {
                for i in items().into_iter().filter(|i| stopped(&i.status)) {
                    let _ = self.backend.control(i.id, "remove");
                }
                Ok(json!("OK"))
            }
            "aria2.removeDownloadResult" => {
                let item = self.item(params.first())?;
                if !stopped(&item.status) {
                    return Err(fault(format!(
                        "Could not remove download result of GID#{}",
                        gid(item.id)
                    )));
                }
                self.backend.control(item.id, "remove").map_err(fault)?;
                Ok(json!("OK"))
            }
            "aria2.getVersion" => {
                Ok(json!({ "version": VERSION, "enabledFeatures": ["HTTPS", "Message Digest", "Async DNS"] }))
            }
            "aria2.getSessionInfo" => Ok(json!({ "sessionId": "zendia" })),
            "aria2.saveSession" => Ok(json!("OK")),
            "aria2.shutdown" | "aria2.forceShutdown" => Err(fault("Zendia does not stop on request")),
            other => Err(Fault(1, format!("No such method: {other}"))),
        }
    }
}

/// The notifications for what changed between two looks at the downloads.
pub fn notifications(before: &[Item], after: &[Item]) -> Vec<Value> {
    let mut out = Vec::new();
    for a in after {
        let old = before.iter().find(|b| b.id == a.id).map(|b| b.status.as_str());
        if old == Some(a.status.as_str()) {
            continue;
        }
        let method = match a.status.as_str() {
            "active" => "aria2.onDownloadStart",
            "paused" => "aria2.onDownloadPause",
            "removed" => "aria2.onDownloadStop",
            "complete" => "aria2.onDownloadComplete",
            "error" => "aria2.onDownloadError",
            _ => continue,
        };
        out.push(json!({ "jsonrpc": "2.0", "method": method, "params": [{ "gid": gid(a.id) }] }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        items: Mutex<Vec<Item>>,
        calls: Mutex<Vec<(u64, String)>>,
    }

    impl Backend for Fake {
        fn add_uri(
            &self,
            url: &str,
            folder: Option<String>,
            name: Option<String>,
            paused: bool,
        ) -> Result<Option<u64>, String> {
            if url.starts_with("magnet:") {
                return Ok(None);
            }
            let mut items = self.items.lock().unwrap();
            let id = items.len() as u64 + 1;
            items.push(Item {
                id,
                name: name.unwrap_or_else(|| "a.zip".into()),
                url: url.into(),
                status: if paused { "paused".into() } else { "active".into() },
                total: Some(100),
                done: 40,
                speed: 10,
                folder,
                ..Item::default()
            });
            Ok(Some(id))
        }
        fn list(&self) -> Vec<Item> {
            self.items.lock().unwrap().clone()
        }
        fn control(&self, id: u64, action: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push((id, action.into()));
            Ok(())
        }
        fn default_folder(&self) -> String {
            "/dl".into()
        }
    }

    fn call(rpc: &Rpc, method: &str, params: Value) -> Value {
        rpc.handle(&json!({ "jsonrpc": "2.0", "id": "x", "method": method, "params": params }))
            .unwrap()
    }

    #[test]
    fn answers_as_aria2_documents() {
        let fake = Fake::default();
        let rpc = Rpc {
            backend: &fake,
            secret: "s3cret",
        };
        // The token: refused without it, taken off the parameters with it.
        let r = call(&rpc, "aria2.addUri", json!([["https://example.org/a.zip"]]));
        assert_eq!(r["error"]["message"], "Unauthorized");
        let r = call(
            &rpc,
            "aria2.addUri",
            json!(["token:s3cret", ["https://example.org/a.zip"], { "dir": "/x", "out": "b.zip" }]),
        );
        assert_eq!(r["result"], "0000000000000001");
        let s = call(
            &rpc,
            "aria2.tellStatus",
            json!(["token:s3cret", "0000000000000001", ["gid", "status", "totalLength"]]),
        );
        assert_eq!(
            s["result"],
            json!({ "gid": "0000000000000001", "status": "active", "totalLength": "100" })
        );
        let full = call(&rpc, "aria2.tellStatus", json!(["token:s3cret", "0000000000000001"]));
        assert_eq!(full["result"]["files"][0]["path"], "/x/b.zip");
        assert_eq!(
            full["result"]["files"][0]["uris"][0]["uri"],
            "https://example.org/a.zip"
        );
        assert_eq!(
            call(&rpc, "aria2.tellActive", json!(["token:s3cret"]))["result"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let stat = call(&rpc, "aria2.getGlobalStat", json!(["token:s3cret"]));
        assert_eq!(
            (
                stat["result"]["numActive"].clone(),
                stat["result"]["downloadSpeed"].clone()
            ),
            (json!("1"), json!("10"))
        );
        call(&rpc, "aria2.pause", json!(["token:s3cret", "0000000000000001"]));
        call(&rpc, "aria2.remove", json!(["token:s3cret", "0000000000000001"]));
        assert_eq!(
            *fake.calls.lock().unwrap(),
            [(1, "pause".to_string()), (1, "cancel".to_string())]
        );
        assert!(
            call(&rpc, "aria2.tellStatus", json!(["token:s3cret", "00000000000000ff"]))["error"]["message"]
                .as_str()
                .unwrap()
                .contains("not found")
        );
        assert!(
            call(
                &rpc,
                "aria2.addUri",
                json!(["token:s3cret", ["magnet:?xt=urn:btih:ab"]])
            )["error"]["message"]
                .as_str()
                .unwrap()
                .contains("torrent dialog")
        );
        assert_eq!(
            call(&rpc, "aria2.getVersion", json!(["token:s3cret"]))["result"]["version"],
            VERSION
        );
        // system.multicall: each call with its own token; results wrapped, errors as structs.
        let m = call(
            &rpc,
            "system.multicall",
            json!([[
                { "methodName": "aria2.getVersion", "params": ["token:s3cret"] },
                { "methodName": "aria2.getVersion", "params": ["token:wrong"] }
            ]]),
        );
        assert_eq!(m["result"][0][0]["version"], VERSION);
        assert_eq!(m["result"][1]["message"], "Unauthorized");
        // A batch, and a notification (no id) that gets no answer.
        let b = rpc
            .handle(&json!([
                { "jsonrpc": "2.0", "id": 1, "method": "system.listNotifications" },
                { "jsonrpc": "2.0", "method": "aria2.saveSession", "params": ["token:s3cret"] }
            ]))
            .unwrap();
        assert_eq!(b.as_array().unwrap().len(), 1);
    }

    #[test]
    fn notifications_follow_changes() {
        let a = Item {
            id: 1,
            status: "active".into(),
            ..Item::default()
        };
        let done = Item {
            status: "complete".into(),
            ..a.clone()
        };
        let n = notifications(std::slice::from_ref(&a), &[done]);
        assert_eq!(n[0]["method"], "aria2.onDownloadComplete");
        assert!(notifications(std::slice::from_ref(&a), std::slice::from_ref(&a)).is_empty());
    }
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Returns whether a JSON-RPC request (single, batch, or `system.multicall`) presents a valid `token:<secret>`.
pub(crate) fn request_has_valid_token(request: &Value, secret: &str) -> bool {
    if secret.is_empty() {
        return true;
    }
    fn call_matches(method: &str, params: &[Value], secret: &str) -> bool {
        if method == "system.multicall" {
            return params.first().and_then(Value::as_array).is_some_and(|calls| {
                calls.iter().any(|c| {
                    let m = c.get("methodName").and_then(Value::as_str).unwrap_or("");
                    let p = c
                        .get("params")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    m != "system.multicall" && call_matches(m, p, secret)
                })
            });
        }
        params
            .first()
            .and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("token:"))
            .is_some_and(|g| constant_time_eq(g.as_bytes(), secret.as_bytes()))
    }
    match request {
        Value::Array(batch) => batch.iter().any(|r| request_has_valid_token(r, secret)),
        single => {
            let method = single.get("method").and_then(Value::as_str).unwrap_or("");
            let params = single
                .get("params")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            call_matches(method, params, secret)
        }
    }
}
