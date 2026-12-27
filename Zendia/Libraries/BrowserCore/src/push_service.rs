/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The connection to the push service (Mozilla's autopush by default, `ZENDIA_PUSH_SERVICE` overrides it): it is
//! opened only while there is a subscription, says hello with the user agent id it was given, registers a channel for
//! each new subscription, and hands every message, decrypted, to the browser, which sends it to the subscription's
//! service worker. A dropped connection is opened again, later each time.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::autopush::{self, ServerMessage};
use crate::push::{PushStore, PushSubscriptionRecord, same_application_server_key};
use crate::web_push::{self, SubscriptionKeys};

/// A message for a subscription: its registration's scope and the decrypted data, if it had any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushDelivery {
    pub scope: String,
    pub data: Option<Vec<u8>>,
}

/// A subscription that changed or was revoked by the push service (`pushsubscriptionchange` event).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushSubscriptionChange {
    pub scope: String,
    pub old_subscription: Option<PushSubscriptionRecord>,
    pub new_subscription: Option<PushSubscriptionRecord>,
}

/// Why a subscription could not be made, as the page hears it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubscribeError {
    /// A subscription of the scope exists with another application server key.
    KeyDiffers,
    /// The push service could not be reached or refused.
    Unavailable(String),
}

enum ServiceCommand {
    Register {
        channel_id: String,
        key: Option<String>,
        reply: Sender<Result<String, String>>,
    },
    Unregister {
        channel_id: String,
    },
}

struct Shared {
    store_path: Option<PathBuf>,
    store: Mutex<PushStore>,
    server_url: String,
    commands: Mutex<Option<Sender<ServiceCommand>>>,
    on_delivery: Box<dyn Fn(PushDelivery) + Send + Sync>,
    on_subscription_change: Box<dyn Fn(PushSubscriptionChange) + Send + Sync>,
}

/// The browser's push service client.
#[derive(Clone)]
pub struct PushService {
    shared: Arc<Shared>,
}

const REGISTER_TIMEOUT: Duration = Duration::from_secs(20);
const PING_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(5 * 60);

impl PushService {
    /// The service of the profile's `push.json`, which connects at once if it holds subscriptions.
    pub fn start(store_path: Option<PathBuf>, on_delivery: impl Fn(PushDelivery) + Send + Sync + 'static) -> Self {
        Self::start_with_change(store_path, on_delivery, |_| {})
    }

    /// Starts the push service with both message delivery and server-initiated subscription change callbacks.
    pub fn start_with_change(
        store_path: Option<PathBuf>,
        on_delivery: impl Fn(PushDelivery) + Send + Sync + 'static,
        on_subscription_change: impl Fn(PushSubscriptionChange) + Send + Sync + 'static,
    ) -> Self {
        let store = store_path.as_deref().map(PushStore::load).unwrap_or_default();
        let server_url = std::env::var("ZENDIA_PUSH_SERVICE")
            .ok()
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| autopush::MOZILLA_PUSH_SERVICE.to_string());
        let service = Self {
            shared: Arc::new(Shared {
                store_path,
                store: Mutex::new(store),
                server_url,
                commands: Mutex::new(None),
                on_delivery: Box::new(on_delivery),
                on_subscription_change: Box::new(on_subscription_change),
            }),
        };
        if !service.store().subscriptions.is_empty() {
            service.ensure_connection();
        }
        service
    }

    fn store(&self) -> std::sync::MutexGuard<'_, PushStore> {
        self.shared.store.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn save(&self) {
        let store = self.store().clone();
        if let Some(path) = &self.shared.store_path
            && let Err(error) = store.save(path)
        {
            eprintln!("zendia: failed to save push.json: {error}");
        }
    }

    pub fn subscription(&self, scope: &str) -> Option<PushSubscriptionRecord> {
        self.store().for_scope(scope).cloned()
    }

    /// Subscribes the registration of the scope (blocking: call it off the UI thread). An existing subscription
    /// with the same key is given back.
    pub fn subscribe(
        &self,
        scope: &str,
        origin: &str,
        application_server_key: Option<String>,
        user_visible_only: bool,
    ) -> Result<PushSubscriptionRecord, SubscribeError> {
        if let Some(existing) = self.subscription(scope) {
            if same_application_server_key(
                existing.application_server_key.as_deref(),
                application_server_key.as_deref(),
            ) {
                return Ok(existing);
            }
            return Err(SubscribeError::KeyDiffers);
        }
        let channel_id = autopush::new_channel_id();
        let (reply, answer) = mpsc::channel();
        self.send(ServiceCommand::Register {
            channel_id: channel_id.clone(),
            key: application_server_key.clone(),
            reply,
        });
        let endpoint = match answer.recv_timeout(REGISTER_TIMEOUT) {
            Ok(Ok(endpoint)) => endpoint,
            Ok(Err(error)) => return Err(SubscribeError::Unavailable(error)),
            Err(_) => {
                return Err(SubscribeError::Unavailable(
                    "the push service did not answer".to_string(),
                ));
            }
        };
        let record = PushSubscriptionRecord {
            scope: scope.to_string(),
            origin: origin.to_string(),
            channel_id,
            endpoint,
            keys: SubscriptionKeys::generate(),
            application_server_key,
            user_visible_only,
            private: false,
        };
        self.store().add(record.clone());
        self.save();
        Ok(record)
    }

    /// Ends the subscription of the scope; false if there was none.
    pub fn unsubscribe(&self, scope: &str) -> bool {
        let removed = self.store().remove_scope(scope);
        let Some(removed) = removed else {
            return false;
        };
        self.save();
        self.send(ServiceCommand::Unregister {
            channel_id: removed.channel_id,
        });
        true
    }

    /// Ends the subscriptions of a site (the user cleared its data or blocked its notifications).
    pub fn unsubscribe_origin(&self, origin: &str) {
        let removed = self.store().remove_origin(origin);
        if removed.is_empty() {
            return;
        }
        self.save();
        for subscription in removed {
            self.send(ServiceCommand::Unregister {
                channel_id: subscription.channel_id,
            });
        }
    }

    /// Ends the subscriptions of the sites whose origin matches (a cleared base domain).
    pub fn unsubscribe_matching(&self, matches: impl Fn(&str) -> bool) {
        let origins: Vec<String> = {
            let store = self.store();
            let mut origins: Vec<String> = store
                .subscriptions
                .iter()
                .filter(|subscription| matches(&subscription.origin))
                .map(|subscription| subscription.origin.clone())
                .collect();
            origins.dedup();
            origins
        };
        for origin in origins {
            self.unsubscribe_origin(&origin);
        }
    }

    fn send(&self, command: ServiceCommand) {
        self.ensure_connection();
        let sender = self
            .shared
            .commands
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(sender) = sender {
            let _ = sender.send(command);
        }
    }

    fn ensure_connection(&self) {
        let mut commands = self.shared.commands.lock().unwrap_or_else(|error| error.into_inner());
        if commands.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        *commands = Some(sender);
        let service = self.clone();
        std::thread::Builder::new()
            .name("zendia-push".to_string())
            .spawn(move || service.run(receiver))
            .ok();
    }

    /// The connection's thread: connects, says hello, and serves commands and messages until the connection drops,
    /// then connects again after a while.
    fn run(&self, commands: Receiver<ServiceCommand>) {
        let mut delay = Duration::from_secs(2);
        let mut waiting: Vec<ServiceCommand> = Vec::new();
        loop {
            match self.serve_connection(&commands, &mut waiting) {
                Ok(()) => return,
                Err(error) => {
                    eprintln!("zendia: push service: {error}");
                    // A subscribe that waits on a dead connection is told so rather than left hanging.
                    for command in waiting.drain(..) {
                        if let ServiceCommand::Register { reply, .. } = command {
                            let _ = reply.send(Err(error.clone()));
                        }
                    }
                }
            }
            // Commands that arrive while disconnected wait for the next connection; a subscribe is refused.
            let until = Instant::now() + delay;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match commands.recv_timeout(left) {
                    Ok(ServiceCommand::Register { reply, .. }) => {
                        let _ = reply.send(Err("the push service is not reachable".to_string()));
                    }
                    Ok(command) => waiting.push(command),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            delay = (delay * 2).min(MAX_RECONNECT_DELAY);
        }
    }

    fn serve_connection(
        &self,
        commands: &Receiver<ServiceCommand>,
        waiting: &mut Vec<ServiceCommand>,
    ) -> Result<(), String> {
        use tungstenite::Message;
        let mut socket = open_socket(self.shared.server_url.as_str())?;
        set_read_timeout(&mut socket, Some(Duration::from_millis(200)));

        // Hello, with the user agent id and channels this browser has.
        let (uaid, channels) = {
            let store = self.store();
            (store.uaid.clone(), store.channel_ids())
        };
        socket
            .send(Message::text(autopush::hello(&uaid, &channels)))
            .map_err(|error| error.to_string())?;

        let mut pending_registers: HashMap<String, Sender<Result<String, String>>> = HashMap::new();
        let mut last_ping = Instant::now();
        let mut said_hello = false;
        loop {
            // Commands go out once the service said hello back.
            if said_hello {
                for command in waiting.drain(..).chain(commands.try_iter()) {
                    match command {
                        ServiceCommand::Register { channel_id, key, reply } => {
                            socket
                                .send(Message::text(autopush::register(&channel_id, key.as_deref())))
                                .map_err(|error| error.to_string())?;
                            pending_registers.insert(channel_id, reply);
                        }
                        ServiceCommand::Unregister { channel_id } => {
                            socket
                                .send(Message::text(autopush::unregister(&channel_id)))
                                .map_err(|error| error.to_string())?;
                        }
                    }
                }
            } else {
                waiting.extend(commands.try_iter());
            }
            if last_ping.elapsed() > PING_INTERVAL {
                socket
                    .send(Message::text(autopush::ping()))
                    .map_err(|error| error.to_string())?;
                last_ping = Instant::now();
            }

            let message = match socket.read() {
                Ok(message) => message,
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(error) => {
                    for (_, reply) in pending_registers.drain() {
                        let _ = reply.send(Err(error.to_string()));
                    }
                    return Err(error.to_string());
                }
            };
            let Message::Text(text) = message else {
                continue;
            };
            match autopush::parse(text.as_str()) {
                ServerMessage::Hello { uaid } => {
                    said_hello = true;
                    let (changed, dropped) = {
                        let mut store = self.store();
                        let had_uaid = !store.uaid.is_empty();
                        let changed = store.uaid != uaid;
                        let dropped = if had_uaid && changed {
                            std::mem::take(&mut store.subscriptions)
                        } else {
                            Vec::new()
                        };
                        store.uaid = uaid;
                        (changed, dropped)
                    };
                    if changed {
                        self.save();
                    }
                    for old in dropped {
                        (self.shared.on_subscription_change)(PushSubscriptionChange {
                            scope: old.scope.clone(),
                            old_subscription: Some(old),
                            new_subscription: None,
                        });
                    }
                }
                ServerMessage::Registered { channel_id, endpoint } => {
                    if let Some(reply) = pending_registers.remove(&channel_id) {
                        let _ = reply.send(Ok(endpoint));
                    }
                }
                ServerMessage::RegisterFailed { channel_id, status } => {
                    if let Some(reply) = pending_registers.remove(&channel_id) {
                        let _ = reply.send(Err(format!("the push service refused the subscription ({status})")));
                    }
                }
                ServerMessage::Notification(notification) => {
                    socket
                        .send(Message::text(autopush::ack(
                            &notification.channel_id,
                            &notification.version,
                        )))
                        .map_err(|error| error.to_string())?;
                    let subscription = self.store().for_channel(&notification.channel_id).cloned();
                    let Some(subscription) = subscription else {
                        // A channel this browser no longer has: tell the service to drop it.
                        socket
                            .send(Message::text(autopush::unregister(&notification.channel_id)))
                            .map_err(|error| error.to_string())?;
                        continue;
                    };
                    let data = match (&notification.data, notification.encoding.as_deref()) {
                        (None, _) => None,
                        (Some(body), Some("aes128gcm") | None) => {
                            match web_push::decrypt_aes128gcm(body, &subscription.keys) {
                                Ok(plaintext) => Some(plaintext),
                                Err(error) => {
                                    eprintln!(
                                        "zendia: push message for {} not decrypted: {error:?}",
                                        subscription.scope
                                    );
                                    continue;
                                }
                            }
                        }
                        // Older encodings (aesgcm) are not supported, as PushManager.supportedContentEncodings says.
                        (Some(_), Some(_)) => continue,
                    };
                    (self.shared.on_delivery)(PushDelivery {
                        scope: subscription.scope,
                        data,
                    });
                }
                ServerMessage::Unregistered { channel_id } => {
                    let removed = {
                        let mut store = self.store();
                        let scope = store.for_channel(&channel_id).map(|s| s.scope.clone());
                        scope.and_then(|s| store.remove_scope(&s))
                    };
                    if let Some(old) = removed {
                        self.save();
                        (self.shared.on_subscription_change)(PushSubscriptionChange {
                            scope: old.scope.clone(),
                            old_subscription: Some(old),
                            new_subscription: None,
                        });
                    }
                }
                ServerMessage::Ping | ServerMessage::Other => {}
            }
        }
    }
}

fn open_socket(
    url: &str,
) -> Result<tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>, String> {
    // NB: The programs are built together with others that bring another crypto library for rustls along. With two of
    //     them it takes neither by itself, and panics.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (socket, _) = tungstenite::connect(url).map_err(|error| error.to_string())?;
    Ok(socket)
}

fn set_read_timeout(
    socket: &mut tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>,
    timeout: Option<Duration>,
) {
    use tungstenite::stream::MaybeTlsStream;
    let stream = match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream,
        MaybeTlsStream::Rustls(stream) => stream.get_mut(),
        _ => return,
    };
    let _ = stream.set_read_timeout(timeout);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secure_connection_that_fails_says_so() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // It takes the connection and hangs up on the handshake.
        let server = std::thread::spawn(move || drop(listener.accept()));
        assert!(open_socket(&format!("wss://127.0.0.1:{port}/")).is_err());
        server.join().unwrap();
    }
}
