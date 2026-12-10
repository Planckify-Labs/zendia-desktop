// SPDX-License-Identifier: MIT
//
// Full X11 XDND v5 incoming (via XdndProxy) and outgoing drag-and-drop worker
// for freya-winit using pure-Rust x11rb.

use std::{
    collections::HashMap,
    os::unix::io::{AsRawFd, RawFd},
    sync::mpsc::{self, Receiver, Sender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use winit::{event_loop::EventLoopProxy, window::WindowId};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            AtomEnum, CLIENT_MESSAGE_EVENT, ClientMessageData, ClientMessageEvent, ConnectionExt, CreateWindowAux,
            EventMask, MapState, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as WrapperConnectionExt,
};

use crate::{
    dnd::{
        ExternalDndOfferKind, ExternalDndPayload, ExternalDndPhase, OutgoingDragActions, OutgoingDragPayload,
        OutgoingDragStatus, classify_offer_kind, parse_incoming_payload, select_incoming_mime,
    },
    renderer::NativeEvent,
};

const XDND_VERSION: u32 = 5;
const STATUS_WAIT_TIMEOUT: Duration = Duration::from_millis(150);
const FINISH_SERVE_TIMEOUT: Duration = Duration::from_secs(5);
const DROP_SELECTION_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct X11DndEvent {
    pub window_id: WindowId,
    pub phase: ExternalDndPhase,
    pub phys_x: f64,
    pub phys_y: f64,
    pub payload: ExternalDndPayload,
}

enum X11DndCommand {
    RegisterWindow {
        window_id: WindowId,
        host_window: u32,
    },
    UnregisterWindow {
        window_id: WindowId,
    },
    StartDrag {
        window_id: WindowId,
        host_window: u32,
        payload: OutgoingDragPayload,
    },
    UpdateDragPointer {
        host_window: u32,
        phys_x: f64,
        phys_y: f64,
    },
    FinishDrag {
        host_window: u32,
        last_phys: Option<(f64, f64)>,
        cancel: bool,
    },
    Exit,
}

pub(crate) struct X11DndManager {
    cmd_tx: Sender<X11DndCommand>,
    wake_write_fd: RawFd,
    worker: Option<JoinHandle<()>>,
}

impl X11DndManager {
    pub(crate) fn new(event_proxy: EventLoopProxy<NativeEvent>) -> Option<Self> {
        let (conn, screen_num) = RustConnection::connect(None).ok()?;
        let (wake_read_fd, wake_write_fd) = create_nonblocking_pipe()?;
        let (cmd_tx, cmd_rx) = mpsc::channel();

        let worker = std::thread::Builder::new()
            .name(String::from("freya-x11-xdnd"))
            .spawn(move || {
                worker_loop(conn, screen_num, cmd_rx, wake_read_fd, event_proxy);
                unsafe {
                    libc::close(wake_read_fd);
                }
            })
            .ok()?;

        Some(Self {
            cmd_tx,
            wake_write_fd,
            worker: Some(worker),
        })
    }

    fn send(&self, cmd: X11DndCommand) {
        if self.cmd_tx.send(cmd).is_ok() {
            let byte = [1u8; 1];
            unsafe {
                let _ = libc::write(self.wake_write_fd, byte.as_ptr().cast(), 1);
            }
        }
    }

    pub(crate) fn register_window(&self, window_id: WindowId, host_window: u32) {
        self.send(X11DndCommand::RegisterWindow { window_id, host_window });
    }

    pub(crate) fn unregister_window(&self, window_id: WindowId) {
        self.send(X11DndCommand::UnregisterWindow { window_id });
    }

    pub(crate) fn start_drag(&self, window_id: WindowId, host_window: u32, payload: OutgoingDragPayload) {
        self.send(X11DndCommand::StartDrag {
            window_id,
            host_window,
            payload,
        });
    }

    pub(crate) fn update_drag_pointer(&self, host_window: u32, phys_x: f64, phys_y: f64) {
        self.send(X11DndCommand::UpdateDragPointer {
            host_window,
            phys_x,
            phys_y,
        });
    }

    pub(crate) fn finish_drag(&self, host_window: u32, last_phys: Option<(f64, f64)>, cancel: bool) {
        self.send(X11DndCommand::FinishDrag {
            host_window,
            last_phys,
            cancel,
        });
    }
}

impl Drop for X11DndManager {
    fn drop(&mut self) {
        self.send(X11DndCommand::Exit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        unsafe {
            libc::close(self.wake_write_fd);
        }
    }
}

fn create_nonblocking_pipe() -> Option<(RawFd, RawFd)> {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    for fd in fds {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags >= 0 {
            let _ = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        }
        let clo = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if clo >= 0 {
            let _ = unsafe { libc::fcntl(fd, libc::F_SETFD, clo | libc::FD_CLOEXEC) };
        }
    }
    Some((fds[0], fds[1]))
}

fn drain_pipe(fd: RawFd) {
    let mut buf = [0u8; 64];
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
    }
}

struct Atoms {
    xdnd_aware: u32,
    xdnd_proxy: u32,
    xdnd_enter: u32,
    xdnd_position: u32,
    xdnd_status: u32,
    xdnd_leave: u32,
    xdnd_drop: u32,
    xdnd_finished: u32,
    xdnd_selection: u32,
    xdnd_type_list: u32,
    xdnd_action_list: u32,
    xdnd_action_copy: u32,
    xdnd_action_move: u32,
    xdnd_action_link: u32,
    targets: u32,
    incr: u32,
}

impl Atoms {
    fn intern(conn: &RustConnection) -> Option<Self> {
        let intern = |name: &str| -> Option<u32> {
            conn.intern_atom(false, name.as_bytes())
                .ok()?
                .reply()
                .ok()
                .map(|r| r.atom)
        };
        Some(Self {
            xdnd_aware: intern("XdndAware")?,
            xdnd_proxy: intern("XdndProxy")?,
            xdnd_enter: intern("XdndEnter")?,
            xdnd_position: intern("XdndPosition")?,
            xdnd_status: intern("XdndStatus")?,
            xdnd_leave: intern("XdndLeave")?,
            xdnd_drop: intern("XdndDrop")?,
            xdnd_finished: intern("XdndFinished")?,
            xdnd_selection: intern("XdndSelection")?,
            xdnd_type_list: intern("XdndTypeList")?,
            xdnd_action_list: intern("XdndActionList")?,
            xdnd_action_copy: intern("XdndActionCopy")?,
            xdnd_action_move: intern("XdndActionMove")?,
            xdnd_action_link: intern("XdndActionLink")?,
            targets: intern("TARGETS")?,
            incr: intern("INCR")?,
        })
    }
}

#[derive(Clone, Copy)]
struct RegisteredWindow {
    window_id: WindowId,
    host_window: u32,
    proxy_window: u32,
}

struct IncomingState {
    window_id: WindowId,
    host_window: u32,
    proxy_window: u32,
    reply_window: u32,
    source_window: u32,
    chosen_mime: Option<(u32, String)>,
    offer_kind: ExternalDndOfferKind,
    phys_x: f64,
    phys_y: f64,
    emitted_enter: bool,
    cached_payload: Option<ExternalDndPayload>,
    awaiting_selection: bool,
    drop_pending_deadline: Option<Instant>,
}

struct OutgoingTarget {
    target_win: u32,
    send_to: u32,
    accepted: bool,
    status_received: bool,
}

struct ActiveOutgoing {
    window_id: WindowId,
    host_window: u32,
    offers: Vec<(u32, String, Vec<u8>)>,
    target: Option<OutgoingTarget>,
}

struct PendingFinishDrag {
    offers: Vec<(u32, String, Vec<u8>)>,
    target_win: u32,
    expires_at: Instant,
}

struct WorkerState {
    conn: RustConnection,
    root: u32,
    atoms: Atoms,
    drag_src_window: u32,
    event_proxy: EventLoopProxy<NativeEvent>,

    by_window_id: HashMap<WindowId, RegisteredWindow>,
    by_host: HashMap<u32, RegisteredWindow>,
    by_proxy: HashMap<u32, RegisteredWindow>,
    atom_names: HashMap<u32, String>,

    incoming: Option<IncomingState>,
    outgoing: Option<ActiveOutgoing>,
    pending_finish: Vec<PendingFinishDrag>,
    exit: bool,
}

fn worker_loop(
    conn: RustConnection,
    screen_num: usize,
    cmd_rx: Receiver<X11DndCommand>,
    wake_read_fd: RawFd,
    event_proxy: EventLoopProxy<NativeEvent>,
) {
    let Some(screen) = conn.setup().roots.get(screen_num) else {
        return;
    };
    let root = screen.root;
    let Some(atoms) = Atoms::intern(&conn) else {
        return;
    };
    let Ok(drag_src_window) = conn.generate_id() else {
        return;
    };
    if conn
        .create_window(
            0,
            drag_src_window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .is_err()
    {
        return;
    }
    let _ = conn.flush();

    let mut state = WorkerState {
        conn,
        root,
        atoms,
        drag_src_window,
        event_proxy,
        by_window_id: HashMap::new(),
        by_host: HashMap::new(),
        by_proxy: HashMap::new(),
        atom_names: HashMap::new(),
        incoming: None,
        outgoing: None,
        pending_finish: Vec::new(),
        exit: false,
    };

    let x11_fd = state.conn.stream().as_raw_fd();

    while !state.exit {
        drain_pipe(wake_read_fd);
        while let Ok(cmd) = cmd_rx.try_recv() {
            state.handle_command(cmd);
            if state.exit {
                break;
            }
        }
        if state.exit {
            break;
        }

        loop {
            match state.conn.poll_for_event() {
                Ok(Some(ev)) => state.handle_x11_event(ev),
                Ok(None) => break,
                Err(_) => {
                    state.exit = true;
                    break;
                }
            }
        }
        if state.exit {
            break;
        }

        state.expire_timers();
        let _ = state.conn.flush();

        let timeout_ms = state.next_poll_timeout_ms();
        let mut fds = [
            libc::pollfd {
                fd: x11_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake_read_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        unsafe {
            let _ = libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms);
        }
    }

    let _ = state.conn.destroy_window(state.drag_src_window);
    for reg in state.by_window_id.values() {
        let _ = state.conn.destroy_window(reg.proxy_window);
    }
    let _ = state.conn.flush();
}

impl WorkerState {
    fn next_poll_timeout_ms(&self) -> libc::c_int {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        if let Some(inc) = &self.incoming
            && let Some(dl) = inc.drop_pending_deadline
        {
            next = Some(match next {
                Some(prev) => prev.min(dl),
                None => dl,
            });
        }
        for pf in &self.pending_finish {
            next = Some(match next {
                Some(prev) => prev.min(pf.expires_at),
                None => pf.expires_at,
            });
        }
        match next {
            None => -1,
            Some(dl) => {
                let dur = dl.saturating_duration_since(now);
                dur.as_millis().clamp(1, 5000) as libc::c_int
            }
        }
    }

    fn expire_timers(&mut self) {
        let now = Instant::now();
        self.pending_finish.retain(|pf| pf.expires_at > now);

        let drop_timed_out = self
            .incoming
            .as_ref()
            .and_then(|inc| inc.drop_pending_deadline)
            .is_some_and(|dl| now >= dl);
        if drop_timed_out && let Some(inc) = self.incoming.take() {
            self.send_xdnd_finished(inc.source_window, inc.reply_window, false, 0);
            if inc.emitted_enter {
                self.emit_incoming(
                    inc.window_id,
                    ExternalDndPhase::Leave,
                    inc.phys_x,
                    inc.phys_y,
                    ExternalDndPayload::Pending(inc.offer_kind),
                );
            }
        }
    }

    fn emit_incoming(
        &self,
        window_id: WindowId,
        phase: ExternalDndPhase,
        phys_x: f64,
        phys_y: f64,
        payload: ExternalDndPayload,
    ) {
        let _ = self.event_proxy.send_event(NativeEvent::X11Dnd(X11DndEvent {
            window_id,
            phase,
            phys_x,
            phys_y,
            payload,
        }));
    }

    fn emit_outgoing_status(&self, status: OutgoingDragStatus) {
        let _ = self.event_proxy.send_event(NativeEvent::OutgoingDragStatus(status));
    }

    fn intern_atom(&mut self, name: &str) -> Option<u32> {
        let atom = self.conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom;
        self.atom_names.insert(atom, name.to_string());
        Some(atom)
    }

    fn atom_name(&mut self, atom: u32) -> Option<String> {
        if atom == 0 {
            return None;
        }
        if let Some(cached) = self.atom_names.get(&atom) {
            return Some(cached.clone());
        }
        let reply = self.conn.get_atom_name(atom).ok()?.reply().ok()?;
        let name = String::from_utf8_lossy(&reply.name).into_owned();
        self.atom_names.insert(atom, name.clone());
        Some(name)
    }

    fn handle_command(&mut self, cmd: X11DndCommand) {
        match cmd {
            X11DndCommand::RegisterWindow { window_id, host_window } => self.register_window(window_id, host_window),
            X11DndCommand::UnregisterWindow { window_id } => self.unregister_window(window_id),
            X11DndCommand::StartDrag {
                window_id,
                host_window,
                payload,
            } => self.start_outgoing_drag(window_id, host_window, payload),
            X11DndCommand::UpdateDragPointer {
                host_window,
                phys_x,
                phys_y,
            } => self.update_outgoing_pointer(host_window, phys_x, phys_y),
            X11DndCommand::FinishDrag {
                host_window,
                last_phys,
                cancel,
            } => self.finish_outgoing_drag(host_window, last_phys, cancel),
            X11DndCommand::Exit => self.exit = true,
        }
    }

    fn register_window(&mut self, window_id: WindowId, host_window: u32) {
        if self.by_window_id.contains_key(&window_id) {
            return;
        }
        let Ok(proxy_window) = self.conn.generate_id() else {
            return;
        };
        if self
            .conn
            .create_window(
                0,
                proxy_window,
                self.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new(),
            )
            .is_err()
        {
            return;
        }

        // XDND v5 proxy specification:
        // - proxy_window advertises XdndAware = 5 and XdndProxy = proxy_window (loopback check)
        // - host_window advertises XdndAware = 5 and XdndProxy = proxy_window
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            proxy_window,
            self.atoms.xdnd_aware,
            AtomEnum::ATOM,
            &[XDND_VERSION],
        );
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            proxy_window,
            self.atoms.xdnd_proxy,
            AtomEnum::WINDOW,
            &[proxy_window],
        );
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            host_window,
            self.atoms.xdnd_aware,
            AtomEnum::ATOM,
            &[XDND_VERSION],
        );
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            host_window,
            self.atoms.xdnd_proxy,
            AtomEnum::WINDOW,
            &[proxy_window],
        );
        let _ = self.conn.flush();

        let reg = RegisteredWindow {
            window_id,
            host_window,
            proxy_window,
        };
        self.by_window_id.insert(window_id, reg);
        self.by_host.insert(host_window, reg);
        self.by_proxy.insert(proxy_window, reg);
    }

    fn unregister_window(&mut self, window_id: WindowId) {
        let Some(reg) = self.by_window_id.remove(&window_id) else {
            return;
        };
        self.by_host.remove(&reg.host_window);
        self.by_proxy.remove(&reg.proxy_window);
        let _ = self.conn.delete_property(reg.host_window, self.atoms.xdnd_proxy);
        let _ = self.conn.destroy_window(reg.proxy_window);
        if self.incoming.as_ref().is_some_and(|i| i.window_id == window_id) {
            self.incoming = None;
        }
        let _ = self.conn.flush();
    }

    // -------------------------------------------------------------------------
    // Incoming XDND target handling
    // -------------------------------------------------------------------------

    fn handle_x11_event(&mut self, ev: Event) {
        match ev {
            Event::ClientMessage(msg) => self.handle_client_message(msg),
            Event::SelectionNotify(notify) => self.handle_selection_notify(notify),
            Event::SelectionRequest(req) => self.handle_selection_request(req),
            _ => {}
        }
    }

    fn handle_client_message(&mut self, msg: ClientMessageEvent) {
        if msg.format != 32 {
            return;
        }
        let data = msg.data.as_data32();
        if msg.type_ == self.atoms.xdnd_enter {
            self.on_xdnd_enter(msg.window, data);
        } else if msg.type_ == self.atoms.xdnd_position {
            self.on_xdnd_position(msg.window, data);
        } else if msg.type_ == self.atoms.xdnd_leave {
            self.on_xdnd_leave(msg.window, data);
        } else if msg.type_ == self.atoms.xdnd_drop {
            self.on_xdnd_drop(msg.window, data);
        } else if msg.type_ == self.atoms.xdnd_status {
            self.on_xdnd_status(data);
        } else if msg.type_ == self.atoms.xdnd_finished {
            self.on_xdnd_finished(data);
        }
    }

    fn resolve_target_window(&self, window: u32) -> Option<RegisteredWindow> {
        self.by_proxy
            .get(&window)
            .or_else(|| self.by_host.get(&window))
            .copied()
    }

    fn on_xdnd_enter(&mut self, target_window: u32, data: [u32; 5]) {
        let Some(reg) = self.resolve_target_window(target_window) else {
            return;
        };
        let source_window = data[0];
        let has_type_list = (data[1] & 1) != 0;

        let mut atoms = Vec::new();
        if has_type_list {
            if let Ok(cookie) =
                self.conn
                    .get_property(false, source_window, self.atoms.xdnd_type_list, AtomEnum::ATOM, 0, 1024)
                && let Ok(reply) = cookie.reply()
                && let Some(iter) = reply.value32()
            {
                atoms.extend(iter.filter(|&a| a != 0));
            }
        }
        if atoms.is_empty() {
            for &a in &data[2..5] {
                if a != 0 {
                    atoms.push(a);
                }
            }
        }

        let mut offered = Vec::with_capacity(atoms.len());
        let mut names = Vec::with_capacity(atoms.len());
        for atom in atoms {
            if let Some(name) = self.atom_name(atom) {
                names.push(name.clone());
                offered.push((atom, name));
            }
        }

        let offer_kind = classify_offer_kind(&names);
        let chosen_mime = select_incoming_mime(&names).and_then(|chosen_name| {
            offered
                .iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(&chosen_name))
                .cloned()
        });

        // Clean up any stale prior drag on another window.
        if let Some(prev) = self.incoming.take()
            && prev.emitted_enter
        {
            self.emit_incoming(
                prev.window_id,
                ExternalDndPhase::Leave,
                prev.phys_x,
                prev.phys_y,
                ExternalDndPayload::Pending(prev.offer_kind),
            );
        }

        let mut awaiting_selection = false;
        if let Some((target_atom, mime_name)) = &chosen_mime
            && !is_heavy_image_mime(mime_name)
        {
            // Prefetch during hover so files/links/image-URLs over pages can immediately fire DOM
            // dragenter/dragover and render exact target hints without pulling multi-MB raw image bytes.
            let _ = self.conn.convert_selection(
                reg.proxy_window,
                self.atoms.xdnd_selection,
                *target_atom,
                self.atoms.xdnd_selection,
                CURRENT_TIME,
            );
            let _ = self.conn.flush();
            awaiting_selection = true;
        }

        self.incoming = Some(IncomingState {
            window_id: reg.window_id,
            host_window: reg.host_window,
            proxy_window: reg.proxy_window,
            reply_window: target_window,
            source_window,
            chosen_mime,
            offer_kind,
            phys_x: 0.0,
            phys_y: 0.0,
            emitted_enter: false,
            cached_payload: None,
            awaiting_selection,
            drop_pending_deadline: None,
        });
    }

    fn on_xdnd_position(&mut self, target_window: u32, data: [u32; 5]) {
        let source_window = data[0];
        let root_x = ((data[2] >> 16) & 0xFFFF) as i16;
        let root_y = (data[2] & 0xFFFF) as i16;
        let time = data[3];
        let action = data[4];

        let Some(inc) = self.incoming.as_mut() else {
            return;
        };
        if inc.source_window != source_window {
            return;
        }
        inc.reply_window = target_window;

        if let Ok(cookie) = self
            .conn
            .translate_coordinates(self.root, inc.host_window, root_x, root_y)
            && let Ok(reply) = cookie.reply()
        {
            inc.phys_x = reply.dst_x as f64;
            inc.phys_y = reply.dst_y as f64;
        }

        let accepted = inc.chosen_mime.is_some();
        let reply_action = if accepted {
            if action != 0 {
                action
            } else {
                self.atoms.xdnd_action_copy
            }
        } else {
            0
        };
        let reply_window = inc.reply_window;
        let phase = if !inc.emitted_enter {
            inc.emitted_enter = true;
            ExternalDndPhase::Enter
        } else {
            ExternalDndPhase::Move
        };
        let payload = inc
            .cached_payload
            .clone()
            .unwrap_or(ExternalDndPayload::Pending(inc.offer_kind));
        let window_id = inc.window_id;
        let phys_x = inc.phys_x;
        let phys_y = inc.phys_y;

        if inc.cached_payload.is_none()
            && !inc.awaiting_selection
            && let Some((target_atom, mime_name)) = inc.chosen_mime.as_ref()
            && !is_heavy_image_mime(mime_name)
        {
            let _ = self.conn.convert_selection(
                inc.proxy_window,
                self.atoms.xdnd_selection,
                *target_atom,
                self.atoms.xdnd_selection,
                time,
            );
            inc.awaiting_selection = true;
        }

        self.send_xdnd_status(source_window, reply_window, accepted, reply_action);
        if accepted {
            self.emit_incoming(window_id, phase, phys_x, phys_y, payload);
        }
    }

    fn on_xdnd_leave(&mut self, _target_window: u32, data: [u32; 5]) {
        let source_window = data[0];
        if self
            .incoming
            .as_ref()
            .is_some_and(|inc| inc.source_window == source_window)
            && let Some(inc) = self.incoming.take()
            && inc.emitted_enter
        {
            self.emit_incoming(
                inc.window_id,
                ExternalDndPhase::Leave,
                inc.phys_x,
                inc.phys_y,
                ExternalDndPayload::Pending(inc.offer_kind),
            );
        }
    }

    fn on_xdnd_drop(&mut self, target_window: u32, data: [u32; 5]) {
        let source_window = data[0];
        let time = data[2];

        let Some(inc) = self.incoming.as_mut() else {
            return;
        };
        if inc.source_window != source_window {
            return;
        }
        inc.reply_window = target_window;

        if let Some(payload) = inc.cached_payload.clone() {
            let inc = self.incoming.take().unwrap();
            self.send_xdnd_finished(inc.source_window, inc.reply_window, true, self.atoms.xdnd_action_copy);
            self.emit_incoming(inc.window_id, ExternalDndPhase::Drop, inc.phys_x, inc.phys_y, payload);
            return;
        }

        if let Some((target_atom, _)) = inc.chosen_mime {
            inc.drop_pending_deadline = Some(Instant::now() + DROP_SELECTION_TIMEOUT);
            inc.awaiting_selection = true;
            let _ = self.conn.convert_selection(
                inc.proxy_window,
                self.atoms.xdnd_selection,
                target_atom,
                self.atoms.xdnd_selection,
                time,
            );
            let _ = self.conn.flush();
        } else {
            let inc = self.incoming.take().unwrap();
            self.send_xdnd_finished(inc.source_window, inc.reply_window, false, 0);
            if inc.emitted_enter {
                self.emit_incoming(
                    inc.window_id,
                    ExternalDndPhase::Leave,
                    inc.phys_x,
                    inc.phys_y,
                    ExternalDndPayload::Pending(inc.offer_kind),
                );
            }
        }
    }

    fn handle_selection_notify(&mut self, notify: SelectionNotifyEvent) {
        let Some(inc) = self.incoming.as_mut() else {
            return;
        };
        if notify.requestor != inc.proxy_window || notify.selection != self.atoms.xdnd_selection {
            return;
        }
        inc.awaiting_selection = false;

        let parsed = if notify.property != NONE {
            self.conn
                .get_property(
                    true,
                    inc.proxy_window,
                    notify.property,
                    AtomEnum::ANY,
                    0,
                    6 * 1024 * 1024,
                )
                .ok()
                .and_then(|c| c.reply().ok())
                .filter(|r| r.type_ != self.atoms.incr)
                .and_then(|r| {
                    let mime_name = inc.chosen_mime.as_ref()?.1.as_str();
                    parse_incoming_payload(mime_name, &r.value)
                })
        } else {
            None
        };

        if let Some(payload) = parsed.clone() {
            inc.cached_payload = Some(payload);
        }

        if inc.drop_pending_deadline.is_some() {
            let inc = self.incoming.take().unwrap();
            if let Some(payload) = inc.cached_payload {
                self.send_xdnd_finished(inc.source_window, inc.reply_window, true, self.atoms.xdnd_action_copy);
                self.emit_incoming(inc.window_id, ExternalDndPhase::Drop, inc.phys_x, inc.phys_y, payload);
            } else {
                self.send_xdnd_finished(inc.source_window, inc.reply_window, false, 0);
                if inc.emitted_enter {
                    self.emit_incoming(
                        inc.window_id,
                        ExternalDndPhase::Leave,
                        inc.phys_x,
                        inc.phys_y,
                        ExternalDndPayload::Pending(inc.offer_kind),
                    );
                }
            }
        } else if inc.emitted_enter
            && let Some(payload) = parsed
        {
            let (window_id, phys_x, phys_y) = (inc.window_id, inc.phys_x, inc.phys_y);
            self.emit_incoming(window_id, ExternalDndPhase::Move, phys_x, phys_y, payload);
        }
    }

    fn send_xdnd_status(&self, source_window: u32, reply_window: u32, accepted: bool, action: u32) {
        let flags = if accepted { 0b11 } else { 0 };
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: source_window,
            type_: self.atoms.xdnd_status,
            data: ClientMessageData::from([reply_window, flags, 0, 0, action]),
        };
        let _ = self.conn.send_event(false, source_window, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    fn send_xdnd_finished(&self, source_window: u32, reply_window: u32, accepted: bool, action: u32) {
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: source_window,
            type_: self.atoms.xdnd_finished,
            data: ClientMessageData::from([
                reply_window,
                u32::from(accepted),
                if accepted { action } else { 0 },
                0,
                0,
            ]),
        };
        let _ = self.conn.send_event(false, source_window, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    // -------------------------------------------------------------------------
    // Outgoing XDND source handling
    // -------------------------------------------------------------------------

    fn start_outgoing_drag(&mut self, window_id: WindowId, host_window: u32, payload: OutgoingDragPayload) {
        // Cancel any previous lingering drag cleanly.
        if let Some(prev) = self.outgoing.take()
            && let Some(t) = prev.target
        {
            self.send_xdnd_leave_to_target(t.send_to, t.target_win);
        }

        let mut offers = Vec::with_capacity(payload.mime_data.len());
        let mut offer_atoms = Vec::with_capacity(payload.mime_data.len());
        for (mime, bytes) in payload.mime_data {
            if let Some(atom) = self.intern_atom(&mime) {
                offer_atoms.push(atom);
                offers.push((atom, mime, bytes));
            }
        }
        if offers.is_empty() {
            return;
        }

        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            self.drag_src_window,
            self.atoms.xdnd_type_list,
            AtomEnum::ATOM,
            &offer_atoms,
        );

        let action_atoms = self.action_atoms_for(payload.actions);
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            self.drag_src_window,
            self.atoms.xdnd_action_list,
            AtomEnum::ATOM,
            &action_atoms,
        );

        let _ = self
            .conn
            .set_selection_owner(self.drag_src_window, self.atoms.xdnd_selection, CURRENT_TIME);
        let _ = self.conn.flush();

        self.outgoing = Some(ActiveOutgoing {
            window_id,
            host_window,
            offers,
            target: None,
        });
    }

    fn action_atoms_for(&self, actions: OutgoingDragActions) -> Vec<u32> {
        match actions {
            OutgoingDragActions::Copy => vec![self.atoms.xdnd_action_copy],
            OutgoingDragActions::CopyMove => {
                vec![self.atoms.xdnd_action_copy, self.atoms.xdnd_action_move]
            }
            OutgoingDragActions::CopyLink => {
                vec![self.atoms.xdnd_action_copy, self.atoms.xdnd_action_link]
            }
            OutgoingDragActions::CopyMoveLink => vec![
                self.atoms.xdnd_action_copy,
                self.atoms.xdnd_action_move,
                self.atoms.xdnd_action_link,
            ],
        }
    }

    fn update_outgoing_pointer(&mut self, host_window: u32, phys_x: f64, phys_y: f64) {
        let Some(active) = self.outgoing.as_ref() else {
            return;
        };
        if active.host_window != host_window {
            return;
        }
        let window_id = active.window_id;

        let Some(origin) = self
            .conn
            .translate_coordinates(host_window, self.root, 0, 0)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return;
        };
        let root_x = origin.dst_x as i32 + phys_x.round() as i32;
        let root_y = origin.dst_y as i32 + phys_y.round() as i32;

        let chain = find_window_chain_at(&self.conn, self.root, root_x, root_y);

        // If the pointer is over our originating window (not occluded by an external window above it),
        // leave any external target and let Zendia handle internal drops.
        if chain.contains(&host_window) {
            let had_target = self.outgoing.as_mut().and_then(|o| o.target.take());
            if let Some(prev) = had_target {
                self.send_xdnd_leave_to_target(prev.send_to, prev.target_win);
            }
            self.emit_outgoing_status(OutgoingDragStatus::InsideSourceWindow { window_id });
            return;
        }

        let found = self.find_xdnd_target_in_chain(&chain);
        match found {
            None => {
                let had_target = self.outgoing.as_mut().and_then(|o| o.target.take());
                if let Some(prev) = had_target {
                    self.send_xdnd_leave_to_target(prev.send_to, prev.target_win);
                }
                self.emit_outgoing_status(OutgoingDragStatus::TargetRejected { window_id });
            }
            Some((target_win, send_to, version)) => {
                let same_target = self
                    .outgoing
                    .as_ref()
                    .and_then(|o| o.target.as_ref())
                    .is_some_and(|t| t.target_win == target_win);

                if !same_target {
                    if let Some(prev) = self.outgoing.as_mut().and_then(|o| o.target.take()) {
                        self.send_xdnd_leave_to_target(prev.send_to, prev.target_win);
                    }
                    let offer_atoms: Vec<u32> = self
                        .outgoing
                        .as_ref()
                        .map(|o| o.offers.iter().map(|(a, _, _)| *a).collect())
                        .unwrap_or_default();
                    self.send_xdnd_enter_to_target(send_to, target_win, version, &offer_atoms);
                    if let Some(o) = self.outgoing.as_mut() {
                        o.target = Some(OutgoingTarget {
                            target_win,
                            send_to,
                            accepted: false,
                            status_received: false,
                        });
                    }
                }

                self.send_xdnd_position_to_target(send_to, target_win, root_x, root_y, self.atoms.xdnd_action_copy);
            }
        }
    }

    fn finish_outgoing_drag(&mut self, host_window: u32, last_phys: Option<(f64, f64)>, cancel: bool) {
        if let Some((px, py)) = last_phys
            && !cancel
        {
            self.update_outgoing_pointer(host_window, px, py);
        }

        let Some(active) = self.outgoing.as_ref() else {
            return;
        };
        if active.host_window != host_window {
            return;
        }

        // If the drop arrived right after XdndPosition before XdndStatus came back,
        // wait briefly (up to 150 ms) while still servicing SelectionRequest / XdndStatus.
        if !cancel
            && self
                .outgoing
                .as_ref()
                .and_then(|o| o.target.as_ref())
                .is_some_and(|t| !t.status_received)
        {
            let deadline = Instant::now() + STATUS_WAIT_TIMEOUT;
            let x11_fd = self.conn.stream().as_raw_fd();
            while Instant::now() < deadline {
                while let Ok(Some(ev)) = self.conn.poll_for_event() {
                    self.handle_x11_event(ev);
                }
                if self
                    .outgoing
                    .as_ref()
                    .and_then(|o| o.target.as_ref())
                    .is_none_or(|t| t.status_received)
                {
                    break;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                let mut pfd = libc::pollfd {
                    fd: x11_fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                unsafe {
                    let _ = libc::poll(&mut pfd, 1, rem.as_millis().clamp(1, 50) as libc::c_int);
                }
            }
        }

        let Some(active) = self.outgoing.take() else {
            return;
        };
        let window_id = active.window_id;
        let mut dropped = false;
        if let Some(target) = active.target {
            if !cancel && target.accepted {
                self.send_xdnd_drop_to_target(target.send_to, target.target_win);
                self.pending_finish.push(PendingFinishDrag {
                    offers: active.offers,
                    target_win: target.target_win,
                    expires_at: Instant::now() + FINISH_SERVE_TIMEOUT,
                });
                dropped = true;
            } else {
                self.send_xdnd_leave_to_target(target.send_to, target.target_win);
            }
        }
        self.emit_outgoing_status(OutgoingDragStatus::Finished { window_id, dropped });
    }

    fn on_xdnd_status(&mut self, data: [u32; 5]) {
        let target_win = data[0];
        let accepted = (data[1] & 1) != 0;
        let Some(active) = self.outgoing.as_mut() else {
            return;
        };
        let window_id = active.window_id;
        if let Some(target) = active.target.as_mut()
            && (target.target_win == target_win || target.send_to == target_win)
        {
            target.accepted = accepted;
            target.status_received = true;
            self.emit_outgoing_status(if accepted {
                OutgoingDragStatus::TargetAccepted { window_id }
            } else {
                OutgoingDragStatus::TargetRejected { window_id }
            });
        }
    }

    fn on_xdnd_finished(&mut self, data: [u32; 5]) {
        let target_win = data[0];
        self.pending_finish.retain(|pf| pf.target_win != target_win);
    }

    fn handle_selection_request(&mut self, req: SelectionRequestEvent) {
        if req.owner != self.drag_src_window || req.selection != self.atoms.xdnd_selection {
            return;
        }
        let prop = if req.property == NONE { req.target } else { req.property };

        // Prefer the active drag's offers, otherwise the most recent dropped drag awaiting XdndFinished.
        let offers: Option<&[(u32, String, Vec<u8>)]> = self
            .outgoing
            .as_ref()
            .map(|o| o.offers.as_slice())
            .or_else(|| self.pending_finish.last().map(|pf| pf.offers.as_slice()));

        let mut reply_prop = NONE;
        if let Some(offers) = offers {
            if req.target == self.atoms.targets {
                let mut atoms = Vec::with_capacity(offers.len() + 1);
                atoms.push(self.atoms.targets);
                atoms.extend(offers.iter().map(|(a, _, _)| *a));
                if self
                    .conn
                    .change_property32(PropMode::REPLACE, req.requestor, prop, AtomEnum::ATOM, &atoms)
                    .is_ok()
                {
                    reply_prop = prop;
                }
            } else if let Some((_, _, bytes)) = offers.iter().find(|(a, _, _)| *a == req.target) {
                if self
                    .conn
                    .change_property8(PropMode::REPLACE, req.requestor, prop, req.target, bytes)
                    .is_ok()
                {
                    reply_prop = prop;
                }
            }
        }

        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: req.time,
            requestor: req.requestor,
            selection: req.selection,
            target: req.target,
            property: reply_prop,
        };
        let _ = self.conn.send_event(false, req.requestor, EventMask::NO_EVENT, notify);
        let _ = self.conn.flush();
    }

    fn find_xdnd_target_in_chain(&self, chain: &[u32]) -> Option<(u32, u32, u32)> {
        for &win in chain.iter().rev() {
            let proxy = self.read_xdnd_proxy(win);
            let check_win = proxy.unwrap_or(win);
            if let Some(version) = self.read_xdnd_aware(check_win)
                && version >= 3
            {
                return Some((win, check_win, version.min(XDND_VERSION)));
            }
            if proxy.is_some()
                && let Some(version) = self.read_xdnd_aware(win)
                && version >= 3
            {
                return Some((win, proxy.unwrap(), version.min(XDND_VERSION)));
            }
        }
        None
    }

    fn read_xdnd_aware(&self, win: u32) -> Option<u32> {
        let reply = self
            .conn
            .get_property(false, win, self.atoms.xdnd_aware, AtomEnum::ANY, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        reply.value32()?.next()
    }

    fn read_xdnd_proxy(&self, win: u32) -> Option<u32> {
        let reply = self
            .conn
            .get_property(false, win, self.atoms.xdnd_proxy, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let proxy = reply.value32()?.next()?;
        if proxy == 0 || proxy == win {
            return None;
        }
        // XDND v5 spec requires the proxy window's own XdndProxy to point back to itself.
        let verify = self
            .conn
            .get_property(false, proxy, self.atoms.xdnd_proxy, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        (verify.value32()?.next() == Some(proxy)).then_some(proxy)
    }

    fn send_xdnd_enter_to_target(&self, send_to: u32, target_win: u32, version: u32, offer_atoms: &[u32]) {
        let more_than_three = u32::from(offer_atoms.len() > 3);
        let flags = (version << 24) | more_than_three;
        let a0 = offer_atoms.first().copied().unwrap_or(0);
        let a1 = offer_atoms.get(1).copied().unwrap_or(0);
        let a2 = offer_atoms.get(2).copied().unwrap_or(0);
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: target_win,
            type_: self.atoms.xdnd_enter,
            data: ClientMessageData::from([self.drag_src_window, flags, a0, a1, a2]),
        };
        let _ = self.conn.send_event(false, send_to, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    fn send_xdnd_position_to_target(&self, send_to: u32, target_win: u32, root_x: i32, root_y: i32, action: u32) {
        let packed = (((root_x as u32) & 0xFFFF) << 16) | ((root_y as u32) & 0xFFFF);
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: target_win,
            type_: self.atoms.xdnd_position,
            data: ClientMessageData::from([self.drag_src_window, 0, packed, CURRENT_TIME, action]),
        };
        let _ = self.conn.send_event(false, send_to, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    fn send_xdnd_drop_to_target(&self, send_to: u32, target_win: u32) {
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: target_win,
            type_: self.atoms.xdnd_drop,
            data: ClientMessageData::from([self.drag_src_window, 0, CURRENT_TIME, 0, 0]),
        };
        let _ = self.conn.send_event(false, send_to, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    fn send_xdnd_leave_to_target(&self, send_to: u32, target_win: u32) {
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: target_win,
            type_: self.atoms.xdnd_leave,
            data: ClientMessageData::from([self.drag_src_window, 0, 0, 0, 0]),
        };
        let _ = self.conn.send_event(false, send_to, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }
}

fn is_heavy_image_mime(mime: &str) -> bool {
    mime.len() >= 6 && mime[..6].eq_ignore_ascii_case("image/")
}

fn find_window_chain_at(conn: &RustConnection, root: u32, root_x: i32, root_y: i32) -> Vec<u32> {
    let mut chain = Vec::new();
    let mut current = root;
    let mut rel_x = root_x;
    let mut rel_y = root_y;

    for _ in 0..32 {
        let Some(tree) = conn.query_tree(current).ok().and_then(|c| c.reply().ok()) else {
            break;
        };
        let mut matched = None;
        for &child in tree.children.iter().rev() {
            let Some(attrs) = conn.get_window_attributes(child).ok().and_then(|c| c.reply().ok()) else {
                continue;
            };
            if attrs.map_state != MapState::VIEWABLE {
                continue;
            }
            let Some(geom) = conn.get_geometry(child).ok().and_then(|c| c.reply().ok()) else {
                continue;
            };
            let cx = geom.x as i32;
            let cy = geom.y as i32;
            let bw = geom.border_width as i32;
            let cw = geom.width as i32 + bw * 2;
            let ch = geom.height as i32 + bw * 2;
            if rel_x >= cx && rel_x < cx + cw && rel_y >= cy && rel_y < cy + ch {
                matched = Some((child, rel_x - cx - bw, rel_y - cy - bw));
                break;
            }
        }
        match matched {
            Some((child, next_x, next_y)) => {
                chain.push(child);
                current = child;
                rel_x = next_x;
                rel_y = next_y;
            }
            None => break,
        }
    }

    chain
}
