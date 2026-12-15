/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! DocumentPictureInPicture and DocumentPictureInPictureEvent, https://wicg.github.io/document-picture-in-picture/
//!
//! Zendia: a page opens an always-on-top window of its own (Meet's and some players' custom controls). The window
//! shows a page that the opener scripts as its own, which LibWeb's C++ code creates and opens through the
//! Picture-in-Picture controller, the way it opens a video's window; this is the interface the page uses.

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Value, Vm};

use crate::bindings::conversions::{CppInterface, window_proxy_of_realm};
use crate::bindings::cpp_cell::{CppCell, LentCppCell, cpp_class};
use crate::bindings::environment_settings_object::CppEnvironmentSettingsObject;
use crate::bindings::event_target::{CppEventTarget, GetTheParent, current_high_resolution_time};
use crate::bindings::interface::{InterfaceCell, Ref, Wrappable, allocate, cell_into_abi};
use crate::bindings::promise::{WebIdlPromise, create_promise, promise_from_abi, resolve_promise};
use crate::bindings::world::{self, BrandedCallContext, StoredPromise};
use crate::bindings::{CallContext, Exception, WebIdlResult};
use crate::dom::event::EventInit;
use crate::picture_in_picture::document_picture_in_picture_event::DocumentPictureInPictureEvent;

const ENTER: &str = "enter";

unsafe extern "C" {
    fn web_html_document_picture_in_picture_request_window(
        window: *mut c_void,
        width: u64,
        height: u64,
        promise: *mut c_void,
    ) -> u8;
    fn web_html_document_picture_in_picture_window(window: *mut c_void) -> *mut c_void;
}

/// Why requestWindow() can't open a window, as LibWeb's C++ code answers it (DocumentPictureInPicture.cpp).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum RequestWindowError {
    None = 0,
    NotTopLevel = 1,
    FromPictureInPictureWindow = 2,
    NoTransientActivation = 3,
    OneDimensionZero = 4,
    NotSupported = 5,
    NotFullyActive = 6,
}

impl RequestWindowError {
    fn from_abi(value: u8) -> Self {
        match value {
            0 => Self::None,
            1 => Self::NotTopLevel,
            2 => Self::FromPictureInPictureWindow,
            3 => Self::NoTransientActivation,
            4 => Self::OneDimensionZero,
            5 => Self::NotSupported,
            _ => Self::NotFullyActive,
        }
    }

    fn exception(self) -> Exception {
        let dom = |name, message: &str| Exception::Dom(name, Utf16String::from_utf8(message));
        match self {
            Self::None => unreachable!("an open request is no exception"),
            Self::NotTopLevel => dom(
                "NotAllowedError",
                "A Picture-in-Picture window can only be opened from a top-level document",
            ),
            Self::FromPictureInPictureWindow => {
                dom("NotAllowedError", "A Picture-in-Picture window can't open another one")
            }
            Self::NoTransientActivation => dom(
                "NotAllowedError",
                "A Picture-in-Picture window can only be opened from a user gesture",
            ),
            Self::OneDimensionZero => Exception::RangeError(Utf16String::from_utf8(
                "A Picture-in-Picture window needs both a width and a height, or neither",
            )),
            Self::NotSupported => dom("NotSupportedError", "Picture-in-Picture is not supported"),
            Self::NotFullyActive => dom("InvalidStateError", "The document is not fully active"),
        }
    }
}

/// The dictionary DocumentPictureInPictureOptions of PictureInPicture/DocumentPictureInPicture.idl.
// NB: The window has no return-to-opener button to hide, and always opens in its corner, so the last two are taken and
//     not used.
#[allow(dead_code)]
pub(crate) struct DocumentPictureInPictureOptions {
    pub(crate) width: u64,
    pub(crate) height: u64,
    pub(crate) disallow_return_to_opener: bool,
    pub(crate) prefer_initial_window_placement: bool,
}

// https://wicg.github.io/document-picture-in-picture/#documentpictureinpicture
#[derive(Trace)]
pub(crate) struct DocumentPictureInPicture {
    event_target: CppEventTarget,
    window: CppCell,
    realm: Gc<Realm>,
}

impl Wrappable for DocumentPictureInPicture {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }

    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.event_target.as_cpp_parent()
    }
}

impl GetTheParent for DocumentPictureInPicture {
    fn get_the_parent(&self) -> Option<CppEventTarget> {
        None
    }
}

impl DocumentPictureInPicture {
    fn create(vm: &Vm, window: CppCell, realm: Gc<Realm>) -> Ref<Self> {
        let object = allocate(vm, |_| DocumentPictureInPicture {
            event_target: CppEventTarget::new(),
            window,
            realm,
        });
        object.event_target.set_owner(object);
        object
    }

    /// https://wicg.github.io/document-picture-in-picture/#dom-documentpictureinpicture-requestwindow
    pub(crate) fn request_window<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        options: DocumentPictureInPictureOptions,
    ) -> WebIdlResult<world::Promise<'w>> {
        let vm = cx.vm();
        let realm = cx.realm();
        let promise = create_promise(vm, realm);
        // NB: LibWeb runs the steps that need the page, and settles the promise once the UI process opened the window.
        // SAFETY: The Window is live, and the promise is a live promise capability.
        let error = RequestWindowError::from_abi(unsafe {
            web_html_document_picture_in_picture_request_window(
                self.window.as_ptr(),
                options.width,
                options.height,
                promise.as_ptr().cast(),
            )
        });
        let stored = StoredPromise::from(promise);
        if error != RequestWindowError::None {
            stored.reject_with_exception(vm, error.exception());
        }
        Ok(stored.load(cx))
    }

    /// https://wicg.github.io/document-picture-in-picture/#dom-documentpictureinpicture-window
    pub(crate) fn window(&self, cx: &mut CallContext) -> WebIdlResult<Option<CppInterface>> {
        // The window getter steps are: If this's last-opened window is not null and its navigable is not null, return
        // it; otherwise return null.
        // SAFETY: The Window is live; LibWeb returns null or a live WindowProxy.
        Ok(unsafe {
            window_proxy_of_realm(
                web_html_document_picture_in_picture_window(self.window.as_ptr()),
                cx.realm(),
            )
        })
    }

    fn did_open_window(&self, vm: &Vm, window_proxy: *mut c_void, promise: WebIdlPromise) {
        // SAFETY: LibWeb passes the live WindowProxy of the window's page.
        let Some(window) = (unsafe { window_proxy_of_realm(window_proxy, self.realm) }) else {
            return;
        };
        // 17. Queue a global task on the DOM manipulation task source given this's relevant global object to fire an
        //     event named enter using DocumentPictureInPictureEvent on this with its window attribute initialized to
        //     pip traversable's active window.
        // 18. Return pip traversable's active window.
        // NB: LibWeb calls this from such a task.
        resolve_promise(vm, promise, Value::from_object(window.wrapper()));
        let event = DocumentPictureInPictureEvent::create(
            vm,
            current_high_resolution_time(self.realm),
            &Utf16String::from_utf8(ENTER),
            &EventInit {
                bubbles: false,
                cancelable: false,
                composed: false,
            },
            window,
        );
        self.event_target.dispatch_event(event.event());
    }
}

/// The DocumentPictureInPicture of a Window, which LibWeb's C++ code creates for its documentPictureInPicture
/// attribute.
#[unsafe(no_mangle)]
pub extern "C" fn web_rust_document_picture_in_picture_create(
    window: &LentCppCell<cpp_class::Cell>,
    settings_object: &LentCppCell<cpp_class::EnvironmentSettingsObject>,
) -> *mut c_void {
    let vm = window.vm();
    let realm = CppEnvironmentSettingsObject::from_lent(settings_object).realm();
    cell_into_abi(DocumentPictureInPicture::create(vm, CppCell::from_lent(window), realm))
}

/// The window that requestWindow() asked for opened: the promise resolves with it and "enter" fires.
#[unsafe(no_mangle)]
pub extern "C" fn web_rust_document_picture_in_picture_did_open_window(
    api: &InterfaceCell,
    window_proxy: *mut c_void,
    promise: *mut c_void,
) {
    let vm = api.vm();
    // SAFETY: LibWeb passes the live promise of the request.
    let promise = unsafe { promise_from_abi(promise) };
    api.implementation::<DocumentPictureInPicture>()
        .did_open_window(vm, window_proxy, promise);
}
