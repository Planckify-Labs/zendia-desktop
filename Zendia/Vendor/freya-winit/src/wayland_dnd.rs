// SPDX-License-Identifier: MIT
//
// Unified Wayland clipboard + wl_data_device file drag-and-drop worker for freya-winit.
// Keeping clipboard and drag-and-drop on a single wl_data_device per wl_seat avoids
// multi-device conflicts on compositors such as KDE KWin and GNOME Mutter while enabling
// native Wayland file hover, motion, leave, and drop events.

mod activation;

use std::{
    borrow::Cow,
    cell::Cell,
    collections::HashMap,
    ffi::c_void,
    io::{Error, ErrorKind, Read, Result, Write},
    mem,
    os::unix::io::{AsRawFd, RawFd},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender as MpscSender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use sctk::{
    activation::ActivationState,
    data_device_manager::{
        DataDeviceManagerState, WritePipe,
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferError, DataOfferHandler, DragOffer},
        data_source::{CopyPasteSource, DataSourceHandler, DragSource},
    },
    delegate_data_device, delegate_pointer, delegate_primary_selection, delegate_registry, delegate_seat,
    primary_selection::{
        PrimarySelectionManagerState,
        device::{PrimarySelectionDevice, PrimarySelectionDeviceHandler},
        selection::{PrimarySelectionSource, PrimarySelectionSourceHandler},
    },
    reexports::{
        calloop::{
            EventLoop, LoopHandle, PostAction, RegistrationToken,
            channel::{self, Channel, Sender as CalloopSender},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Dispatch, Proxy, QueueHandle,
            backend::Backend,
            globals::{GlobalList, registry_queue_init},
            protocol::{
                wl_data_device::WlDataDevice,
                wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource,
                wl_keyboard::{Event as WlKeyboardEvent, WlKeyboard},
                wl_pointer::WlPointer,
                wl_seat::WlSeat,
                wl_surface::WlSurface,
            },
        },
        protocols::wp::{
            pointer_gestures::zv1::client::{
                zwp_pointer_gesture_pinch_v1::{self, ZwpPointerGesturePinchV1},
                zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
            },
            primary_selection::zv1::client::{
                zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
                zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
            },
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{PointerData, PointerEvent, PointerEventKind, PointerHandler},
    },
};
use wayland_backend::client::ObjectId;
use winit::{event_loop::EventLoopProxy, window::WindowId};

use crate::{
    dnd::{
        ExternalDndOfferKind, ExternalDndPayload, OutgoingDragActions, OutgoingDragPayload, OutgoingDragStatus,
        classify_offer_kind, normalize_to_lf, parse_incoming_payload, select_incoming_mime,
    },
    renderer::NativeEvent,
};

const ALLOWED_STORE_MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

#[derive(Debug, Clone)]
pub struct WaylandPinchEvent {
    pub surface_ptr: usize,
    pub delta: f64,
    pub phase: freya_core::events::data::TouchPhase,
}

#[derive(Debug, Clone)]
pub enum WaylandDndEvent {
    Hover {
        surface_ptr: usize,
        logical_x: f64,
        logical_y: f64,
        offer_kind: ExternalDndOfferKind,
    },
    Motion {
        surface_ptr: usize,
        logical_x: f64,
        logical_y: f64,
        offer_kind: ExternalDndOfferKind,
    },
    Leave {
        surface_ptr: usize,
    },
    Drop {
        surface_ptr: usize,
        logical_x: f64,
        logical_y: f64,
        payload: ExternalDndPayload,
    },
}

/// How long [`WaylandClipboardAndDnd::load`] waits for the app that owns the clipboard. That app writes the text into
/// a pipe at its own pace, and one that is stuck never does, while the caller is the UI thread.
const CLIPBOARD_ANSWER_TIMEOUT: Duration = Duration::from_secs(3);

/// The number of a [`Command::Load`], which tells its answer from one that came too late for an earlier load.
type LoadId = u64;

enum Command {
    Store(String),
    Load(LoadId),
    StartDrag {
        window_id: WindowId,
        surface_ptr: usize,
        payload: OutgoingDragPayload,
    },
    CancelDrag {
        window_id: WindowId,
    },
    RequestToken {
        surface_ptr: usize,
        answer: MpscSender<String>,
    },
    Activate {
        surface_ptr: usize,
        token: Option<String>,
    },
    SurfaceClosed {
        surface_ptr: usize,
    },
    Wake,
    Exit,
}

struct PendingWaylandWorker {
    display_ptr: usize,
    rx_chan: Channel<Command>,
    reply_tx: MpscSender<(LoadId, Result<String>)>,
    event_proxy: EventLoopProxy<NativeEvent>,
    wake_pending: Arc<AtomicBool>,
}

struct WaylandWorkerControl {
    started: AtomicBool,
    pending: std::sync::Mutex<Option<PendingWaylandWorker>>,
    thread: std::sync::Mutex<Option<JoinHandle<()>>>,
}

impl WaylandWorkerControl {
    fn ensure_started(&self) {
        if self.started.load(Ordering::Acquire) {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let Some(init) = pending.take() else {
            return;
        };
        let handle = std::thread::Builder::new()
            .name(String::from("freya-wayland-data-device"))
            .spawn(move || {
                // SAFETY: `WaylandClipboard` holds `OwnedDisplayHandle` for the lifetime of the app.
                let backend = unsafe { Backend::from_foreign_display((init.display_ptr as *mut c_void).cast()) };
                let connection = Connection::from_backend(backend);
                worker_impl(
                    connection,
                    init.rx_chan,
                    init.reply_tx,
                    init.event_proxy,
                    init.wake_pending,
                );
            })
            .ok();
        *self.thread.lock().unwrap_or_else(|e| e.into_inner()) = handle;
        self.started.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
pub(crate) struct WaylandDndHandle {
    request_sender: CalloopSender<Command>,
    wake_pending: Arc<AtomicBool>,
    worker: Arc<WaylandWorkerControl>,
}

impl WaylandDndHandle {
    pub(crate) fn ensure_started(&self) {
        self.worker.ensure_started();
    }

    pub(crate) fn start_drag(&self, window_id: WindowId, surface_ptr: usize, payload: OutgoingDragPayload) {
        self.worker.ensure_started();
        let _ = self.request_sender.send(Command::StartDrag {
            window_id,
            surface_ptr,
            payload,
        });
    }

    pub(crate) fn cancel_drag(&self, window_id: WindowId) {
        if self.worker.started.load(Ordering::Acquire) {
            let _ = self.request_sender.send(Command::CancelDrag { window_id });
        }
    }

    pub(crate) fn surface_closed(&self, surface_ptr: usize) {
        if self.worker.started.load(Ordering::Acquire) {
            let _ = self.request_sender.send(Command::SurfaceClosed { surface_ptr });
        }
    }

    /// Wakes the Wayland DnD worker when the main thread (`winit`) drained the shared Wayland socket so any
    /// `wl_data_device` events queued into this thread's `EventQueue` are dispatched immediately.
    pub(crate) fn wake(&self) {
        if !self.worker.started.load(Ordering::Acquire) {
            return;
        }
        if !self.wake_pending.swap(true, Ordering::AcqRel) {
            let _ = self.request_sender.send(Command::Wake);
        }
    }
}

pub(crate) struct WaylandClipboardAndDnd {
    request_sender: CalloopSender<Command>,
    wake_pending: Arc<AtomicBool>,
    request_receiver: Receiver<(LoadId, Result<String>)>,
    last_load: Cell<LoadId>,
    worker: Arc<WaylandWorkerControl>,
}

impl WaylandClipboardAndDnd {
    /// # Safety
    /// `display` must be a valid `*mut wl_display` that outlives `Self`.
    pub(crate) unsafe fn new(display: *mut c_void, event_proxy: EventLoopProxy<NativeEvent>) -> Self {
        let (request_sender, rx_chan) = channel::channel();
        let (reply_tx, request_receiver) = mpsc::channel();
        let wake_pending = Arc::new(AtomicBool::new(false));
        let worker = Arc::new(WaylandWorkerControl {
            started: AtomicBool::new(false),
            pending: std::sync::Mutex::new(Some(PendingWaylandWorker {
                display_ptr: display as usize,
                rx_chan,
                reply_tx,
                event_proxy,
                wake_pending: Arc::clone(&wake_pending),
            })),
            thread: std::sync::Mutex::new(None),
        });

        Self {
            request_sender,
            wake_pending,
            request_receiver,
            last_load: Cell::new(0),
            worker,
        }
    }

    pub(crate) fn handle(&self) -> WaylandDndHandle {
        WaylandDndHandle {
            request_sender: self.request_sender.clone(),
            wake_pending: Arc::clone(&self.wake_pending),
            worker: Arc::clone(&self.worker),
        }
    }

    pub(crate) fn load(&self) -> Result<String> {
        self.worker.ensure_started();
        let load = self.last_load.get().wrapping_add(1);
        self.last_load.set(load);
        let _ = self.request_sender.send(Command::Load(load));
        receive_answer(&self.request_receiver, load, CLIPBOARD_ANSWER_TIMEOUT)
    }

    pub(crate) fn store(&self, text: String) {
        self.worker.ensure_started();
        let _ = self.request_sender.send(Command::Store(text));
    }
}

/// Waits up to `timeout` for the answer to `load`, and drops answers to loads that were given up on.
fn receive_answer(answers: &Receiver<(LoadId, Result<String>)>, load: LoadId, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    loop {
        match answers.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((answered, answer)) if answered == load => return answer,
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {
                return Err(Error::new(
                    ErrorKind::TimedOut,
                    "the app that owns the clipboard does not answer",
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::other("wayland clipboard worker stopped"));
            }
        }
    }
}

impl Drop for WaylandClipboardAndDnd {
    fn drop(&mut self) {
        let _ = self.request_sender.send(Command::Exit);
        if let Some(handle) = self.worker.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
enum ClipboardMime {
    TextPlainUtf8,
    Utf8String,
    TextPlain,
    UriList,
    GnomeCopiedFiles,
}

impl ClipboardMime {
    fn as_str(self) -> &'static str {
        match self {
            Self::TextPlainUtf8 => "text/plain;charset=utf-8",
            Self::Utf8String => "UTF8_STRING",
            Self::TextPlain => "text/plain",
            Self::UriList => "text/uri-list",
            Self::GnomeCopiedFiles => "x-special/gnome-copied-files",
        }
    }

    fn find_allowed(offered: &[String]) -> Option<Self> {
        let mut plain_fallback = None;
        let mut uri_fallback = None;
        for m in offered {
            match m.as_str() {
                "text/plain;charset=utf-8" => return Some(Self::TextPlainUtf8),
                "UTF8_STRING" => return Some(Self::Utf8String),
                "text/plain" => plain_fallback = Some(Self::TextPlain),
                "text/uri-list" if uri_fallback.is_none() => uri_fallback = Some(Self::UriList),
                "x-special/gnome-copied-files" if uri_fallback.is_none() => uri_fallback = Some(Self::GnomeCopiedFiles),
                _ => {}
            }
        }
        plain_fallback.or(uri_fallback)
    }
}

fn find_dnd_mime(offered: &[String]) -> Option<String> {
    select_incoming_mime(offered)
}

fn map_outgoing_wayland_actions(actions: OutgoingDragActions) -> DndAction {
    match actions {
        OutgoingDragActions::Copy => DndAction::Copy,
        OutgoingDragActions::CopyMove => DndAction::Copy | DndAction::Move,
        // Wayland wl_data_device_manager defines Copy, Move, and Ask (no distinct Link bit).
        OutgoingDragActions::CopyLink => DndAction::Copy,
        OutgoingDragActions::CopyMoveLink => DndAction::Copy | DndAction::Move,
    }
}

fn lookup_outgoing_mime_bytes(mime_data: &[(String, Vec<u8>)], requested: &str) -> Option<Rc<[u8]>> {
    mime_data
        .iter()
        .find(|(m, _)| m.eq_ignore_ascii_case(requested))
        .map(|(_, bytes)| Rc::from(bytes.as_slice()))
}

fn preferred_dnd_action(source_actions: DndAction) -> DndAction {
    if source_actions.contains(DndAction::Copy) || source_actions.is_empty() {
        DndAction::Copy
    } else if source_actions.contains(DndAction::Move) {
        DndAction::Move
    } else {
        DndAction::Copy
    }
}

fn worker_impl(
    connection: Connection,
    rx_chan: Channel<Command>,
    reply_tx: MpscSender<(LoadId, Result<String>)>,
    event_proxy: EventLoopProxy<NativeEvent>,
    wake_pending: Arc<AtomicBool>,
) {
    let Ok((globals, event_queue)) = registry_queue_init(&connection) else {
        return;
    };
    let Ok(mut event_loop) = EventLoop::<State>::try_new() else {
        return;
    };
    let loop_handle = event_loop.handle();

    let Some(mut state) = State::new(
        connection.clone(),
        &globals,
        &event_queue.handle(),
        loop_handle.clone(),
        reply_tx,
        event_proxy,
    ) else {
        return;
    };

    if loop_handle
        .insert_source(rx_chan, move |event, _, state| {
            if let channel::Event::Msg(cmd) = event {
                match cmd {
                    Command::Store(contents) => {
                        state.store_clipboard(contents);
                    }
                    Command::Load(load) if state.data_device_manager_state.is_some() => {
                        if let Err(err) = state.load_clipboard(load) {
                            let _ = state.reply_tx.send((load, Err(err)));
                        }
                    }
                    Command::Load(load) => {
                        let _ = state
                            .reply_tx
                            .send((load, Err(Error::other("wayland clipboard is not supported"))));
                    }
                    Command::StartDrag {
                        window_id,
                        surface_ptr,
                        payload,
                    } => {
                        state.start_outgoing_drag(window_id, surface_ptr, payload);
                    }
                    Command::CancelDrag { window_id } => {
                        state.cancel_outgoing_drag(window_id);
                    }
                    Command::RequestToken { surface_ptr, answer } => state.hand_over_token(surface_ptr, answer),
                    Command::Activate { surface_ptr, token } => state.raise(surface_ptr, token),
                    Command::SurfaceClosed { surface_ptr } => state.clear_surface_references(surface_ptr),
                    Command::Wake => {
                        wake_pending.store(false, Ordering::Release);
                    }
                    Command::Exit => state.exit = true,
                }
            }
        })
        .is_err()
    {
        return;
    }

    if WaylandSource::new(connection, event_queue).insert(loop_handle).is_err() {
        return;
    }

    loop {
        if event_loop.dispatch(None, &mut state).is_err() || state.exit {
            break;
        }
    }
}

#[derive(Debug, Clone)]
struct ActiveDrag {
    surface_ptr: usize,
    logical_x: f64,
    logical_y: f64,
    mime_type: Option<String>,
    offer_kind: ExternalDndOfferKind,
}

struct ActiveOutgoingDrag {
    source: DragSource,
    window_id: WindowId,
    mime_data: Vec<(String, Vec<u8>)>,
    dropped: bool,
}

#[derive(Debug, Default)]
struct SeatData {
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    pinch_gesture: Option<ZwpPointerGesturePinchV1>,
    pinch_surface_ptr: usize,
    pinch_last_scale: f64,
    data_device: Option<DataDevice>,
    primary_device: Option<PrimarySelectionDevice>,
    has_keyboard: bool,
    has_pointer: bool,
    has_focus: bool,
    latest_serial: u32,
    pointer_press_serial: u32,
    pointer_press_surface: Option<WlSurface>,
    active_drag: Option<ActiveDrag>,
}

impl Drop for SeatData {
    fn drop(&mut self) {
        if let Some(pinch) = self.pinch_gesture.take() {
            pinch.destroy();
        }
        if let Some(keyboard) = self.keyboard.take()
            && keyboard.version() >= 3
        {
            keyboard.release();
        }
        if let Some(pointer) = self.pointer.take()
            && pointer.version() >= 3
        {
            pointer.release();
        }
    }
}

/// A read of the clipboard whose owner has not sent all of it yet.
struct PendingClipboardRead {
    offer: ObjectId,
    source: RegistrationToken,
}

struct State {
    connection: Connection,
    primary_selection_manager_state: Option<PrimarySelectionManagerState>,
    data_device_manager_state: Option<DataDeviceManagerState>,
    pointer_gestures: Option<ZwpPointerGesturesV1>,
    activation_state: Option<ActivationState>,
    reply_tx: MpscSender<(LoadId, Result<String>)>,
    event_proxy: EventLoopProxy<NativeEvent>,
    exit: bool,

    registry_state: RegistryState,
    seat_state: SeatState,
    seats: HashMap<ObjectId, SeatData>,
    latest_seat: Option<ObjectId>,

    loop_handle: LoopHandle<'static, Self>,
    queue_handle: QueueHandle<Self>,

    primary_sources: Vec<PrimarySelectionSource>,
    data_sources: Vec<CopyPasteSource>,
    outgoing_drags: Vec<ActiveOutgoingDrag>,
    data_selection_content: Rc<[u8]>,
    pending_clipboard_read: Option<PendingClipboardRead>,
    /// Text that came after its load was given up on. It answers the next load of the same offer.
    late_clipboard_text: Option<(ObjectId, String)>,
}

impl State {
    fn new(
        connection: Connection,
        globals: &GlobalList,
        queue_handle: &QueueHandle<Self>,
        loop_handle: LoopHandle<'static, Self>,
        reply_tx: MpscSender<(LoadId, Result<String>)>,
        event_proxy: EventLoopProxy<NativeEvent>,
    ) -> Option<Self> {
        #[allow(clippy::mutable_key_type)]
        let mut seats = HashMap::new();

        let data_device_manager_state = DataDeviceManagerState::bind(globals, queue_handle).ok();
        let primary_selection_manager_state = PrimarySelectionManagerState::bind(globals, queue_handle).ok();
        let pointer_gestures = globals.bind::<ZwpPointerGesturesV1, _, _>(queue_handle, 1..=3, ()).ok();

        if data_device_manager_state.is_none() && primary_selection_manager_state.is_none() {
            return None;
        }

        let seat_state = SeatState::new(globals, queue_handle);
        for seat in seat_state.seats() {
            seats.insert(seat.id(), SeatData::default());
        }

        Some(Self {
            connection,
            primary_selection_manager_state,
            data_device_manager_state,
            pointer_gestures,
            activation_state: ActivationState::bind(globals, queue_handle).ok(),
            reply_tx,
            event_proxy,
            exit: false,
            registry_state: RegistryState::new(globals),
            seat_state,
            seats,
            latest_seat: None,
            loop_handle,
            queue_handle: queue_handle.clone(),
            primary_sources: Vec::new(),
            data_sources: Vec::new(),
            outgoing_drags: Vec::new(),
            data_selection_content: Rc::from([]),
            pending_clipboard_read: None,
            late_clipboard_text: None,
        })
    }

    fn emit_dnd(&self, event: WaylandDndEvent) {
        let _ = self.event_proxy.send_event(NativeEvent::WaylandDnd(event));
    }

    fn emit_outgoing_status(&self, status: OutgoingDragStatus) {
        let _ = self.event_proxy.send_event(NativeEvent::OutgoingDragStatus(status));
    }

    fn emit_pinch(&self, event: WaylandPinchEvent) {
        let _ = self.event_proxy.send_event(NativeEvent::WaylandPinch(event));
    }

    fn ensure_seat_devices(&mut self, qh: &QueueHandle<Self>, seat: &WlSeat) {
        let Some(seat_data) = self.seats.get_mut(&seat.id()) else {
            return;
        };
        if seat_data.data_device.is_none()
            && let Some(mgr) = self.data_device_manager_state.as_ref()
        {
            seat_data.data_device = Some(mgr.get_data_device(qh, seat));
        }
        if seat_data.primary_device.is_none()
            && let Some(mgr) = self.primary_selection_manager_state.as_ref()
        {
            seat_data.primary_device = Some(mgr.get_selection_device(qh, seat));
        }
    }

    fn store_clipboard(&mut self, contents: String) -> Option<()> {
        let latest = self.latest_seat.as_ref()?;
        let seat = self.seats.get_mut(latest)?;
        if !seat.has_focus {
            return None;
        }
        let mgr = self.data_device_manager_state.as_ref()?;
        let data_device = seat.data_device.as_ref()?;
        self.data_selection_content = Rc::from(contents.into_bytes());
        let source = mgr.create_copy_paste_source(&self.queue_handle, ALLOWED_STORE_MIMES.iter());
        source.set_selection(data_device, seat.latest_serial);
        self.data_sources.push(source);
        let _ = self.connection.flush();
        Some(())
    }

    fn load_clipboard(&mut self, load: LoadId) -> Result<()> {
        let latest = self
            .latest_seat
            .as_ref()
            .ok_or_else(|| Error::other("no events received on any seat"))?;
        let seat = self
            .seats
            .get_mut(latest)
            .ok_or_else(|| Error::other("active seat lost"))?;
        if !seat.has_focus {
            return Err(Error::other("client doesn't have focus"));
        }

        let selection = seat
            .data_device
            .as_ref()
            .and_then(|d| d.data().selection_offer())
            .ok_or_else(|| Error::other("selection is empty"))?;

        let offer = selection.inner().id();
        if let Some(pending) = &self.pending_clipboard_read
            && pending.offer == offer
        {
            // One load at a time: the load that started this read was given up on. Waiting for the same app again
            // would stop the UI thread at every paste.
            return Err(Error::new(
                ErrorKind::TimedOut,
                "the app that owns the clipboard still does not answer",
            ));
        }
        if let Some(pending) = self.pending_clipboard_read.take() {
            self.loop_handle.remove(pending.source);
        }
        if let Some((late_offer, text)) = &self.late_clipboard_text
            && *late_offer == offer
        {
            let _ = self.reply_tx.send((load, Ok(text.clone())));
            return Ok(());
        }
        self.late_clipboard_text = None;

        let mime = selection
            .with_mime_types(ClipboardMime::find_allowed)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "supported mime-type is not found"))?;

        let read_pipe = selection
            .receive(String::from(mime.as_str()))
            .map_err(|err| match err {
                DataOfferError::InvalidReceive => Error::other("offer is not ready yet"),
                DataOfferError::Io(err) => err,
            })?;
        let _ = self.connection.flush();

        set_non_blocking(read_pipe.as_raw_fd())?;

        let mut reader_buffer = [0u8; 4096];
        let mut content = Vec::new();
        let started = Instant::now();
        let read_offer = offer.clone();
        let source = self
            .loop_handle
            .insert_source(read_pipe, move |_, file, state| {
                let file = unsafe { file.get_mut() };
                loop {
                    match file.read(&mut reader_buffer) {
                        Ok(0) => {
                            let utf8 = String::from_utf8_lossy(&content);
                            let text = match utf8 {
                                Cow::Borrowed(_) => {
                                    let mut to_send = Vec::new();
                                    mem::swap(&mut content, &mut to_send);
                                    String::from_utf8(to_send).unwrap_or_default()
                                }
                                Cow::Owned(owned) => owned,
                            };
                            let text = match mime {
                                ClipboardMime::Utf8String => text,
                                ClipboardMime::TextPlainUtf8
                                | ClipboardMime::TextPlain
                                | ClipboardMime::UriList
                                | ClipboardMime::GnomeCopiedFiles => normalize_to_lf(text),
                            };
                            state.pending_clipboard_read = None;
                            if started.elapsed() >= CLIPBOARD_ANSWER_TIMEOUT {
                                state.late_clipboard_text = Some((read_offer.clone(), text.clone()));
                            }
                            let _ = state.reply_tx.send((load, Ok(text)));
                            break PostAction::Remove;
                        }
                        Ok(n) => content.extend_from_slice(&reader_buffer[..n]),
                        Err(err) if err.kind() == ErrorKind::Interrupted => {}
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            break PostAction::Continue;
                        }
                        Err(err) => {
                            state.pending_clipboard_read = None;
                            let _ = state.reply_tx.send((load, Err(err)));
                            break PostAction::Remove;
                        }
                    }
                }
            })
            .map_err(|_| Error::other("the clipboard pipe cannot be watched"))?;
        self.pending_clipboard_read = Some(PendingClipboardRead { offer, source });

        Ok(())
    }

    fn send_bytes_pipe(&mut self, write_pipe: WritePipe, contents: Rc<[u8]>) {
        if set_non_blocking(write_pipe.as_raw_fd()).is_err() {
            return;
        }
        let mut written = 0;
        let _ = self.loop_handle.insert_source(write_pipe, move |_, file, _| {
            let file = unsafe { file.get_mut() };
            loop {
                match file.write(&contents[written..]) {
                    Ok(n) if written + n == contents.len() => break PostAction::Remove,
                    Ok(n) => written += n,
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break PostAction::Continue,
                    Err(_) => break PostAction::Remove,
                }
            }
        });
    }

    fn send_clipboard_pipe(&mut self, write_pipe: WritePipe, mime: String) {
        if !ALLOWED_STORE_MIMES.contains(&mime.as_str()) {
            return;
        }
        let contents = self.data_selection_content.clone();
        self.send_bytes_pipe(write_pipe, contents);
    }

    fn start_outgoing_drag(&mut self, window_id: WindowId, surface_ptr: usize, payload: OutgoingDragPayload) {
        if payload.mime_data.is_empty() {
            return;
        }
        let Some(mgr) = self.data_device_manager_state.as_ref() else {
            return;
        };

        // Pick the seat whose latest pointer press landed on this window's surface, or fall back
        // to any seat with a recorded pointer press surface & serial.
        let seat_match = self
            .seats
            .values()
            .find(|s| {
                s.data_device.is_some()
                    && s.pointer_press_serial != 0
                    && s.pointer_press_surface
                        .as_ref()
                        .is_some_and(|surf| surf.id().as_ptr() as usize == surface_ptr)
            })
            .or_else(|| {
                self.latest_seat.as_ref().and_then(|id| self.seats.get(id)).filter(|s| {
                    s.data_device.is_some() && s.pointer_press_serial != 0 && s.pointer_press_surface.is_some()
                })
            });

        let Some(seat) = seat_match else {
            return;
        };
        let Some(data_device) = seat.data_device.as_ref() else {
            return;
        };
        let Some(origin) = seat.pointer_press_surface.as_ref() else {
            return;
        };
        // Guard against stale foreign WlSurface handles after a window closed between press and drag start.
        if WlSurface::from_id(&self.connection, origin.id()).is_err() {
            return;
        }
        let serial = seat.pointer_press_serial;

        let actions = map_outgoing_wayland_actions(payload.actions);
        let mimes = payload.mime_data.iter().map(|(m, _)| m.as_str());
        let source = mgr.create_drag_and_drop_source(&self.queue_handle, mimes, actions);
        source.start_drag(data_device, origin, None, serial);
        let _ = self.connection.flush();

        self.outgoing_drags.push(ActiveOutgoingDrag {
            source,
            window_id,
            mime_data: payload.mime_data,
            dropped: false,
        });
    }

    fn clear_surface_references(&mut self, surface_ptr: usize) {
        for seat in self.seats.values_mut() {
            if seat
                .pointer_press_surface
                .as_ref()
                .is_some_and(|surf| surf.id().as_ptr() as usize == surface_ptr)
            {
                seat.pointer_press_surface = None;
                seat.pointer_press_serial = 0;
            }
        }
    }

    fn cancel_outgoing_drag(&mut self, window_id: WindowId) {
        self.outgoing_drags.retain(|d| d.window_id != window_id);
        let _ = self.connection.flush();
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        self.seats.insert(seat.id(), SeatData::default());
    }

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: WlSeat, capability: Capability) {
        let seat_id = seat.id();
        match capability {
            Capability::Keyboard => {
                if let Some(seat_data) = self.seats.get_mut(&seat_id) {
                    seat_data.has_keyboard = true;
                    seat_data.keyboard = Some(seat.get_keyboard(qh, seat_id));
                }
                self.ensure_seat_devices(qh, &seat);
            }
            Capability::Pointer => {
                let pointer = self.seat_state.get_pointer(qh, &seat).ok();
                let pinch_gesture = pointer.as_ref().and_then(|ptr| {
                    self.pointer_gestures
                        .as_ref()
                        .map(|gestures| gestures.get_pinch_gesture(ptr, qh, seat_id.clone()))
                });
                if let Some(seat_data) = self.seats.get_mut(&seat_id) {
                    seat_data.has_pointer = true;
                    seat_data.pointer = pointer;
                    if let Some(old) = seat_data.pinch_gesture.take() {
                        old.destroy();
                    }
                    seat_data.pinch_gesture = pinch_gesture;
                    seat_data.pinch_last_scale = 1.0;
                }
                self.ensure_seat_devices(qh, &seat);
            }
            _ => {}
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat, capability: Capability) {
        let Some(seat_data) = self.seats.get_mut(&seat.id()) else {
            return;
        };
        match capability {
            Capability::Keyboard => {
                seat_data.has_keyboard = false;
                if let Some(keyboard) = seat_data.keyboard.take()
                    && keyboard.version() >= 3
                {
                    keyboard.release();
                }
            }
            Capability::Pointer => {
                seat_data.has_pointer = false;
                if let Some(pinch) = seat_data.pinch_gesture.take() {
                    pinch.destroy();
                }
                if let Some(pointer) = seat_data.pointer.take()
                    && pointer.version() >= 3
                {
                    pointer.release();
                }
            }
            _ => {}
        }
        if !seat_data.has_keyboard && !seat_data.has_pointer {
            seat_data.data_device = None;
            seat_data.primary_device = None;
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        self.seats.remove(&seat.id());
    }
}

impl PointerHandler for State {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, pointer: &WlPointer, events: &[PointerEvent]) {
        let Some(ptr_data) = pointer.data::<PointerData>() else {
            return;
        };
        let seat_id = ptr_data.seat().id();
        let Some(seat_state) = self.seats.get_mut(&seat_id) else {
            return;
        };

        let mut updated_serial = false;
        for event in events {
            match event.kind {
                PointerEventKind::Press { serial, .. } => {
                    updated_serial = true;
                    seat_state.latest_serial = serial;
                    seat_state.pointer_press_serial = serial;
                    seat_state.pointer_press_surface = Some(event.surface.clone());
                }
                PointerEventKind::Release { serial, .. } => {
                    updated_serial = true;
                    seat_state.latest_serial = serial;
                }
                PointerEventKind::Leave { .. } => {
                    if seat_state
                        .pointer_press_surface
                        .as_ref()
                        .is_some_and(|surf| surf.id() == event.surface.id())
                    {
                        seat_state.pointer_press_surface = None;
                        seat_state.pointer_press_serial = 0;
                    }
                }
                _ => {}
            }
        }
        if updated_serial {
            self.latest_seat = Some(seat_id);
        }
    }
}

impl DataDeviceHandler for State {
    fn enter(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        wl_data_device: &WlDataDevice,
        x: f64,
        y: f64,
        surface: &WlSurface,
    ) {
        let prev_leave = {
            let Some(seat) = self
                .seats
                .values_mut()
                .find(|s| s.data_device.as_ref().is_some_and(|d| d.inner() == wl_data_device))
            else {
                return;
            };
            let prev_surface = seat
                .active_drag
                .take()
                .filter(|d| d.mime_type.is_some())
                .map(|d| d.surface_ptr);

            let Some(drag_offer) = seat.data_device.as_ref().and_then(|d| d.data().drag_offer()) else {
                if let Some(prev_ptr) = prev_surface {
                    self.emit_dnd(WaylandDndEvent::Leave { surface_ptr: prev_ptr });
                }
                return;
            };

            let surface_ptr = surface.id().as_ptr() as usize;
            let (mime, offer_kind) =
                drag_offer.with_mime_types(|offered| (find_dnd_mime(offered), classify_offer_kind(offered)));
            if let Some(ref m) = mime {
                let preferred = preferred_dnd_action(drag_offer.source_actions);
                drag_offer.accept_mime_type(drag_offer.serial, Some(m.clone()));
                drag_offer.set_actions(DndAction::Copy | DndAction::Move, preferred);
            } else {
                drag_offer.accept_mime_type(drag_offer.serial, None);
                drag_offer.set_actions(DndAction::empty(), DndAction::empty());
            }
            let _ = conn.flush();

            let has_mime = mime.is_some();
            seat.active_drag = Some(ActiveDrag {
                surface_ptr,
                logical_x: x,
                logical_y: y,
                mime_type: mime,
                offer_kind,
            });
            (prev_surface, surface_ptr, has_mime, offer_kind)
        };

        if let Some(prev_ptr) = prev_leave.0
            && prev_ptr != prev_leave.1
        {
            self.emit_dnd(WaylandDndEvent::Leave { surface_ptr: prev_ptr });
        }
        if prev_leave.2 {
            self.emit_dnd(WaylandDndEvent::Hover {
                surface_ptr: prev_leave.1,
                logical_x: x,
                logical_y: y,
                offer_kind: prev_leave.3,
            });
        }
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, wl_data_device: &WlDataDevice) {
        let prev = self
            .seats
            .values_mut()
            .find(|s| s.data_device.as_ref().is_some_and(|d| d.inner() == wl_data_device))
            .and_then(|s| s.active_drag.take());

        if let Some(drag) = prev
            && drag.mime_type.is_some()
        {
            self.emit_dnd(WaylandDndEvent::Leave {
                surface_ptr: drag.surface_ptr,
            });
        }
    }

    fn motion(&mut self, conn: &Connection, _: &QueueHandle<Self>, wl_data_device: &WlDataDevice, x: f64, y: f64) {
        let motion_info = {
            let Some(seat) = self
                .seats
                .values_mut()
                .find(|s| s.data_device.as_ref().is_some_and(|d| d.inner() == wl_data_device))
            else {
                return;
            };
            let drag_offer = seat.data_device.as_ref().and_then(|d| d.data().drag_offer());

            let Some(active) = seat.active_drag.as_mut() else {
                return;
            };
            active.logical_x = x;
            active.logical_y = y;

            if active.mime_type.is_none()
                && let Some(ref offer) = drag_offer
            {
                let (mime, kind) =
                    offer.with_mime_types(|offered| (find_dnd_mime(offered), classify_offer_kind(offered)));
                active.mime_type = mime;
                active.offer_kind = kind;
            }

            if let (Some(offer), Some(m)) = (&drag_offer, &active.mime_type) {
                let preferred = preferred_dnd_action(offer.source_actions);
                offer.accept_mime_type(offer.serial, Some(m.clone()));
                offer.set_actions(DndAction::Copy | DndAction::Move, preferred);
                let _ = conn.flush();
            }

            active
                .mime_type
                .as_ref()
                .map(|_| (active.surface_ptr, active.offer_kind))
        };

        if let Some((surface_ptr, offer_kind)) = motion_info {
            self.emit_dnd(WaylandDndEvent::Motion {
                surface_ptr,
                logical_x: x,
                logical_y: y,
                offer_kind,
            });
        }
    }

    fn drop_performed(&mut self, conn: &Connection, _: &QueueHandle<Self>, wl_data_device: &WlDataDevice) {
        let (offer, surface_ptr, logical_x, logical_y, mime) = {
            let Some(seat) = self
                .seats
                .values_mut()
                .find(|s| s.data_device.as_ref().is_some_and(|d| d.inner() == wl_data_device))
            else {
                return;
            };
            let active = seat.active_drag.take();
            let Some(offer) = seat.data_device.as_ref().and_then(|d| d.data().drag_offer()) else {
                if let Some(prev) = active
                    && prev.mime_type.is_some()
                {
                    self.emit_dnd(WaylandDndEvent::Leave {
                        surface_ptr: prev.surface_ptr,
                    });
                }
                return;
            };

            let surface_ptr = active
                .as_ref()
                .map(|a| a.surface_ptr)
                .unwrap_or_else(|| offer.surface.id().as_ptr() as usize);
            let logical_x = active.as_ref().map(|a| a.logical_x).unwrap_or(offer.x);
            let logical_y = active.as_ref().map(|a| a.logical_y).unwrap_or(offer.y);
            let mime = offer
                .with_mime_types(find_dnd_mime)
                .or_else(|| active.and_then(|a| a.mime_type));

            let Some(mime) = mime else {
                offer.destroy();
                let _ = conn.flush();
                return;
            };

            (offer, surface_ptr, logical_x, logical_y, mime)
        };

        let Ok(read_pipe) = offer.receive(mime.clone()) else {
            offer.destroy();
            let _ = conn.flush();
            self.emit_dnd(WaylandDndEvent::Leave { surface_ptr });
            return;
        };
        let _ = conn.flush();

        if set_non_blocking(read_pipe.as_raw_fd()).is_err() {
            offer.destroy();
            let _ = conn.flush();
            self.emit_dnd(WaylandDndEvent::Leave { surface_ptr });
            return;
        }

        let mut reader_buffer = [0u8; 4096];
        let mut raw_bytes = Vec::new();
        let offer_on_err = offer.clone();
        if self
            .loop_handle
            .insert_source(read_pipe, move |_, file, state| {
                let file = unsafe { file.get_mut() };
                loop {
                    match file.read(&mut reader_buffer) {
                        Ok(0) => {
                            let payload = parse_incoming_payload(&mime, &raw_bytes);
                            if !offer.selected_action.is_empty() {
                                offer.finish();
                            }
                            offer.destroy();
                            let _ = state.connection.flush();
                            if let Some(payload) = payload {
                                state.emit_dnd(WaylandDndEvent::Drop {
                                    surface_ptr,
                                    logical_x,
                                    logical_y,
                                    payload,
                                });
                            } else {
                                state.emit_dnd(WaylandDndEvent::Leave { surface_ptr });
                            }
                            break PostAction::Remove;
                        }
                        Ok(n) => raw_bytes.extend_from_slice(&reader_buffer[..n]),
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            break PostAction::Continue;
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => {
                            offer.destroy();
                            let _ = state.connection.flush();
                            state.emit_dnd(WaylandDndEvent::Leave { surface_ptr });
                            break PostAction::Remove;
                        }
                    }
                }
            })
            .is_err()
        {
            offer_on_err.destroy();
            let _ = conn.flush();
            self.emit_dnd(WaylandDndEvent::Leave { surface_ptr });
        }
    }

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
}

impl DataOfferHandler for State {
    fn source_actions(&mut self, conn: &Connection, _: &QueueHandle<Self>, offer: &mut DragOffer, actions: DndAction) {
        // NOTE: DataOfferData's inner mutex is locked by sctk during this callback;
        // do NOT call `offer.with_mime_types(...)` here.
        let preferred = preferred_dnd_action(actions);
        offer.set_actions(DndAction::Copy | DndAction::Move, preferred);
        let _ = conn.flush();
    }

    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl DataSourceHandler for State {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        write_pipe: WritePipe,
    ) {
        if let Some(bytes) = self
            .outgoing_drags
            .iter()
            .find(|d| d.source.inner() == source)
            .and_then(|d| lookup_outgoing_mime_bytes(&d.mime_data, &mime))
        {
            self.send_bytes_pipe(write_pipe, bytes);
            return;
        }
        self.send_clipboard_pipe(write_pipe, mime);
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, deleted: &WlDataSource) {
        self.data_sources.retain(|s| s.inner() != deleted);
        if let Some(pos) = self.outgoing_drags.iter().position(|d| d.source.inner() == deleted) {
            let drag = self.outgoing_drags.remove(pos);
            self.emit_outgoing_status(OutgoingDragStatus::Finished {
                window_id: drag.window_id,
                dropped: drag.dropped,
            });
        }
    }

    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource, mime: Option<String>) {
        if let Some(drag) = self.outgoing_drags.iter().find(|d| d.source.inner() == source) {
            self.emit_outgoing_status(if mime.is_some() {
                OutgoingDragStatus::TargetAccepted {
                    window_id: drag.window_id,
                }
            } else {
                OutgoingDragStatus::TargetRejected {
                    window_id: drag.window_id,
                }
            });
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if let Some(drag) = self.outgoing_drags.iter_mut().find(|d| d.source.inner() == source) {
            drag.dropped = true;
        }
    }

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if let Some(pos) = self.outgoing_drags.iter().position(|d| d.source.inner() == source) {
            let drag = self.outgoing_drags.remove(pos);
            self.emit_outgoing_status(OutgoingDragStatus::Finished {
                window_id: drag.window_id,
                dropped: true,
            });
        }
    }
}

impl PrimarySelectionDeviceHandler for State {
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &ZwpPrimarySelectionDeviceV1) {}
}

impl PrimarySelectionSourceHandler for State {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionSourceV1,
        _: String,
        _: WritePipe,
    ) {
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, deleted: &ZwpPrimarySelectionSourceV1) {
        self.primary_sources.retain(|s| s.inner() != deleted);
    }
}

impl Dispatch<WlKeyboard, ObjectId, State> for State {
    fn event(
        state: &mut State,
        _: &WlKeyboard,
        event: <WlKeyboard as Proxy>::Event,
        data: &ObjectId,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(seat_state) = state.seats.get_mut(data) else {
            return;
        };
        match event {
            WlKeyboardEvent::Key { serial, .. } | WlKeyboardEvent::Modifiers { serial, .. } => {
                seat_state.latest_serial = serial;
                state.latest_seat = Some(data.clone());
            }
            WlKeyboardEvent::Enter { serial, .. } => {
                seat_state.latest_serial = serial;
                seat_state.has_focus = true;
                state.latest_seat = Some(data.clone());
            }
            WlKeyboardEvent::Leave { .. } => {
                seat_state.latest_serial = 0;
                seat_state.has_focus = false;
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGesturesV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpPointerGesturesV1,
        _: <ZwpPointerGesturesV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ObjectId> for State {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        seat_id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use freya_core::events::data::TouchPhase;
        use zwp_pointer_gesture_pinch_v1::Event as PinchEvent;
        match event {
            PinchEvent::Begin { surface, .. } => {
                let surface_ptr = surface.id().as_ptr() as usize;
                if let Some(seat_data) = state.seats.get_mut(seat_id) {
                    seat_data.pinch_surface_ptr = surface_ptr;
                    seat_data.pinch_last_scale = 1.0;
                }
                state.emit_pinch(WaylandPinchEvent {
                    surface_ptr,
                    delta: 0.0,
                    phase: TouchPhase::Started,
                });
            }
            PinchEvent::Update { scale, .. } => {
                let (surface_ptr, delta) = if let Some(seat_data) = state.seats.get_mut(seat_id) {
                    let prev = if seat_data.pinch_last_scale > 0.0 {
                        seat_data.pinch_last_scale
                    } else {
                        1.0
                    };
                    let delta = if scale > 0.0 { (scale / prev) - 1.0 } else { 0.0 };
                    seat_data.pinch_last_scale = if scale > 0.0 { scale } else { prev };
                    (seat_data.pinch_surface_ptr, delta)
                } else {
                    (0, 0.0)
                };
                state.emit_pinch(WaylandPinchEvent {
                    surface_ptr,
                    delta,
                    phase: TouchPhase::Moved,
                });
            }
            PinchEvent::End { cancelled, .. } => {
                let surface_ptr = if let Some(seat_data) = state.seats.get_mut(seat_id) {
                    seat_data.pinch_last_scale = 1.0;
                    seat_data.pinch_surface_ptr
                } else {
                    0
                };
                state.emit_pinch(WaylandPinchEvent {
                    surface_ptr,
                    delta: 0.0,
                    phase: if cancelled != 0 {
                        TouchPhase::Cancelled
                    } else {
                        TouchPhase::Ended
                    },
                });
            }
            _ => {}
        }
    }
}

impl ProvidesRegistryState for State {
    registry_handlers![SeatState];

    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
}

delegate_seat!(State);
delegate_pointer!(State);
delegate_data_device!(State);
delegate_primary_selection!(State);
delegate_registry!(State);

fn set_non_blocking(raw_fd: RawFd) -> Result<()> {
    let flags = unsafe { libc::fcntl(raw_fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(Error::last_os_error());
    }
    let res = unsafe { libc::fcntl(raw_fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if res < 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        io::ErrorKind,
        path::PathBuf,
        sync::mpsc,
        time::{Duration, Instant},
    };

    use sctk::reexports::client::protocol::wl_data_device_manager::DndAction;

    use super::{
        find_dnd_mime, lookup_outgoing_mime_bytes, map_outgoing_wayland_actions, preferred_dnd_action, receive_answer,
    };
    use crate::dnd::{
        ExternalDndLink, ExternalDndPayload, OutgoingDragActions, parse_incoming_payload, parse_uri_list_bytes,
    };

    #[test]
    fn a_clipboard_that_is_not_answered_is_given_up_on() {
        let (_sender, answers) = mpsc::channel();
        let started = Instant::now();
        let error = receive_answer(&answers, 1, Duration::from_millis(50)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_late_clipboard_answer_is_not_taken_for_the_next_one() {
        let (sender, answers) = mpsc::channel();
        sender.send((1, Ok(String::from("late")))).unwrap();
        sender.send((2, Ok(String::from("current")))).unwrap();
        let text = receive_answer(&answers, 2, Duration::from_secs(5)).unwrap();
        assert_eq!(text, "current");
    }

    #[test]
    fn parses_wayland_uri_lists_and_gnome_copied_files() {
        let raw =
            b"# comment\r\ncopy\r\nfile:///home/user/My%20Docs/report%20(1).pdf\r\nfile://localhost/tmp/shot.png\r\n";
        let paths = parse_uri_list_bytes(raw);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/user/My Docs/report (1).pdf"),
                PathBuf::from("/tmp/shot.png"),
            ]
        );
    }

    #[test]
    fn dragged_web_links_pass_through() {
        let raw = b"https://example.org/a%20b.zip\r\nmagnet:?xt=urn:btih:abc\r\njavascript:alert(1)\r\n";
        let paths = parse_uri_list_bytes(raw);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("https://example.org/a%20b.zip"),
                PathBuf::from("magnet:?xt=urn:btih:abc"),
            ]
        );
    }

    #[test]
    fn wayland_accepts_links_text_and_files_and_maps_outgoing_actions() {
        assert_eq!(
            find_dnd_mime(&["text/plain".into(), "text/x-moz-url".into()]),
            Some("text/x-moz-url".into())
        );
        assert_eq!(
            find_dnd_mime(&["text/plain;charset=utf-8".into()]),
            Some("text/plain;charset=utf-8".into())
        );
        assert_eq!(
            parse_incoming_payload("text/x-moz-url", b"https://zendia.dev\nZendia"),
            Some(ExternalDndPayload::Links(vec![ExternalDndLink {
                url: "https://zendia.dev".into(),
                title: Some("Zendia".into()),
            }]))
        );
        assert_eq!(
            parse_incoming_payload("text/plain;charset=utf-8", b"search terms"),
            Some(ExternalDndPayload::Text("search terms".into()))
        );

        assert_eq!(map_outgoing_wayland_actions(OutgoingDragActions::Copy), DndAction::Copy);
        assert_eq!(
            map_outgoing_wayland_actions(OutgoingDragActions::CopyMove),
            DndAction::Copy | DndAction::Move
        );
        assert_eq!(
            map_outgoing_wayland_actions(OutgoingDragActions::CopyLink),
            DndAction::Copy
        );
        assert_eq!(preferred_dnd_action(DndAction::Move), DndAction::Move);
        assert_eq!(preferred_dnd_action(DndAction::empty()), DndAction::Copy);

        let offers = vec![
            ("text/x-moz-url".into(), b"https://zendia.dev\nZendia".to_vec()),
            ("text/uri-list".into(), b"https://zendia.dev\r\n".to_vec()),
        ];
        assert_eq!(
            lookup_outgoing_mime_bytes(&offers, "TEXT/URI-LIST").as_deref(),
            Some(&b"https://zendia.dev\r\n"[..])
        );
        assert!(lookup_outgoing_mime_bytes(&offers, "image/png").is_none());
    }
}
