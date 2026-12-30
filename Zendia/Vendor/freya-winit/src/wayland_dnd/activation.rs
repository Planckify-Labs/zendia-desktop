// SPDX-License-Identifier: MIT
//
// Bringing windows forward on Wayland (`xdg_activation_v1`). A client can't raise its windows by itself there. It asks
// for a token with the press that led to it, and whoever is given the token may raise a window with it. `winit` does
// neither for a window that is already open, and asks for tokens without the press, which some compositors refuse.

use std::sync::mpsc::Sender;

use sctk::{
    activation::{ActivationHandler, RequestDataExt},
    reexports::client::{
        Proxy,
        backend::ObjectId,
        protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
    },
};

use super::{Command, State, WaylandDndHandle};

/// What a token is for.
pub(super) enum TokenPurpose {
    /// For somebody else, such as a process that is about to start.
    HandOver(Sender<String>),
    /// To raise this window with it.
    Raise(WlSurface),
}

pub(super) struct TokenRequest {
    seat_and_serial: Option<(WlSeat, u32)>,
    surface: Option<WlSurface>,
    purpose: TokenPurpose,
}

impl RequestDataExt for TokenRequest {
    fn app_id(&self) -> Option<&str> {
        None
    }

    fn seat_and_serial(&self) -> Option<(&WlSeat, u32)> {
        self.seat_and_serial.as_ref().map(|(seat, serial)| (seat, *serial))
    }

    fn surface(&self) -> Option<&WlSurface> {
        self.surface.as_ref()
    }
}

impl WaylandDndHandle {
    /// Asks for a token that lets its holder raise a window, on behalf of what was last pressed in the window with
    /// this surface. No answer comes from a compositor without the protocol.
    pub(crate) fn request_activation_token(&self, surface_ptr: usize, answer: Sender<String>) {
        self.worker.ensure_started();
        let _ = self.request_sender.send(Command::RequestToken { surface_ptr, answer });
    }

    /// Raises the window with this surface, with the token of whoever asked for it if there is one.
    pub(crate) fn activate(&self, surface_ptr: usize, token: Option<String>) {
        self.worker.ensure_started();
        let _ = self.request_sender.send(Command::Activate { surface_ptr, token });
    }
}

impl State {
    fn surface_at(&self, surface_ptr: usize) -> Option<WlSurface> {
        // SAFETY: The pointer comes from the handle of a window that is open. One that closed meanwhile has no proxy
        //         on this connection any more, which `from_id` finds out.
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface_ptr as *mut _) }.ok()?;
        WlSurface::from_id(&self.connection, id).ok()
    }

    fn request_token(&self, surface: Option<WlSurface>, purpose: TokenPurpose) {
        let Some(activation) = &self.activation_state else {
            return;
        };
        let seat_and_serial = self.latest_seat.as_ref().and_then(|latest| {
            let serial = self.seats.get(latest)?.latest_serial;
            let seat = self.seat_state.seats().find(|seat| seat.id() == *latest)?;
            (serial != 0).then_some((seat, serial))
        });
        activation.request_token_with_data(
            &self.queue_handle,
            TokenRequest {
                seat_and_serial,
                surface,
                purpose,
            },
        );
        let _ = self.connection.flush();
    }

    pub(super) fn hand_over_token(&self, surface_ptr: usize, answer: Sender<String>) {
        self.request_token(self.surface_at(surface_ptr), TokenPurpose::HandOver(answer));
    }

    pub(super) fn raise(&self, surface_ptr: usize, token: Option<String>) {
        let (Some(activation), Some(surface)) = (&self.activation_state, self.surface_at(surface_ptr)) else {
            return;
        };
        match token {
            Some(token) => {
                activation.activate::<Self>(&surface, token);
                let _ = self.connection.flush();
            }
            None => self.request_token(Some(surface.clone()), TokenPurpose::Raise(surface)),
        }
    }
}

impl ActivationHandler for State {
    type RequestData = TokenRequest;

    fn new_token(&mut self, token: String, request: &TokenRequest) {
        match &request.purpose {
            TokenPurpose::HandOver(answer) => {
                let _ = answer.send(token);
            }
            TokenPurpose::Raise(surface) => {
                if let Some(activation) = &self.activation_state {
                    activation.activate::<Self>(surface, token);
                    let _ = self.connection.flush();
                }
            }
        }
    }
}

sctk::delegate_activation!(State, TokenRequest);
