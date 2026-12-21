/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The types the Hub's messages carry, under the names the IPC compiler gives them. Most are generated from their .ipc
//! declarations by generate.py. The ones below have no declaration, so their wire forms are written out here, each as
//! its C++ `IPC::encode()` and `IPC::decode()` have it.

#![allow(non_camel_case_types)]

use libipc_rust::wire::{
    ByteString, Decode, DecodeError, Decoder, Encode, EncodeError, Encoder, File, Utf8String, Utf16String,
};
use std::sync::Arc;

/// Cross-platform shared-memory / file descriptor handle (`OwnedFd` on Unix, `OwnedDescriptor` on Windows).
#[cfg(unix)]
pub type OwnedDescriptor = std::os::fd::OwnedFd;
#[cfg(windows)]
pub type OwnedDescriptor = libipc_rust::transport_windows::OwnedDescriptor;

// NB: These are AK::DistinctNumeric types, which go as the number they hold.
pub type Web_DevicePixels = i32;
pub type Web_UniqueNodeID = i64;
pub type Web_CompositorContextId = u64;
pub type Web_PageId = u64;

/// `UnixDateTime`: nanoseconds since the epoch.
pub type UnixDateTime = i64;

/// `Gfx::Color`: the color as 0xAARRGGBB.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Encode, Decode)]
#[repr(transparent)]
pub struct Gfx_Color(pub u32);

impl Gfx_Color {
    pub const fn alpha(self) -> u8 {
        (self.0 >> 24) as u8
    }
    pub const fn red(self) -> u8 {
        (self.0 >> 16) as u8
    }
    pub const fn green(self) -> u8 {
        (self.0 >> 8) as u8
    }
    pub const fn blue(self) -> u8 {
        self.0 as u8
    }
}

macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident : $repr:ty { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Encode, Decode)]
        #[repr($repr)]
        pub enum $name {
            $($variant),+
        }
    };
}

// NB: A C++ enum class declared without an underlying type has int as its type, and goes as one.
wire_enum!(AK_CaseSensitivity: i32 { CaseInsensitive, CaseSensitive });
wire_enum!(Web_Bindings_NavigationHistoryBehavior: u8 { Auto, Push, Replace });
wire_enum!(Web_EventResult: i32 { Accepted, Handled, Dropped, Cancelled, NothingToScroll });
wire_enum!(Web_HTML_ActivateTab: i32 { Yes, No });
wire_enum!(Web_HTML_AllowMultipleFiles: i32 { No, Yes });
wire_enum!(WebView_HistoryVisitTransition: u8 { Omnibox, Link, Redirect, Reload, Restore, Other });
wire_enum!(Web_HTML_ColorPickerUpdateState: i32 { Update, Closed });
wire_enum!(Web_HTML_FileFilter_FileType: i32 { Audio, Image, Video });
wire_enum!(Web_HTML_MuteState: i32 { Muted, Unmuted });
wire_enum!(Web_HTML_VisibilityState: u8 { Visible, Hidden });
wire_enum!(Web_NavigatorCompatibilityMode: i32 { Chrome, Gecko, WebKit });
wire_enum!(Web_Permissions_PermissionName: u8 { Camera, Geolocation, Microphone, Notifications });
wire_enum!(Web_Permissions_PromptOutcome: u8 { AllowAlways, AllowOnce, Block, Dismissed, Ignored, Cancelled });
wire_enum!(WebView_Application_ClipboardType: u8 { Text, Selection });
wire_enum!(WebView_BypassCache: u8 { No, Yes });
wire_enum!(WebView_ContentBlockingState: u8 { Unavailable, Disabled, SiteDisabled, Enabled, NoRules });
wire_enum!(WebView_FileDownloader_DownloadStatus: u8 { InProgress, Paused, Completed, Canceled, Failed });
wire_enum!(WebView_IsPrivate: u8 { No, Yes });
wire_enum!(WebView_PermissionDecision: u8 { Allow, AllowOnce, Block });
wire_enum!(WebView_PasskeyChoiceKind: u8 {
    Account,
    AccountOrSecurityKey,
    AccountForFormControl,
    Authenticator,
    OtherWaysToSignIn,
    OtherWaysToCreate,
    PasskeysNotRead,
});
wire_enum!(WebView_SecurityKeyPromptKind: u8 { SignIn, CreatePasskey });
wire_enum!(WebView_PhonePromptState: u8 {
    ShowsQRCode,
    BluetoothIsOff,
    BluetoothIsNotAllowed,
    NoBluetooth,
    Connecting,
    WaitingForUser,
});
wire_enum!(WebView_PinPromptReason: u8 {
    SecurityKeyRequired,
    SecurityKeyWrong,
    NewBrowserPin,
    BrowserPinRequired,
    BrowserPinWrong,
});
wire_enum!(WebView_PasskeyMessage: u8 {
    SecurityKeyHasNoPasskey,
    SecurityKeyAlreadyHasPasskey,
    SecurityKeyPinBlocked,
    SecurityKeyNotSupported,
    PhoneHasNoPasskey,
    PhoneAlreadyHasPasskey,
    PhoneNotSupported,
});
wire_enum!(WebView_PermissionPromptKind: u8 { Question, SystemDeniedNotice });
wire_enum!(WebView_TabIndicator: u8 { PlayingAudio, UsingLocation, UsingMicrophone, UsingCamera });
wire_enum!(WebView_ViewImplementation_WebContentCrashReason: i32 { ProcessCrash, RejectedIPC, ExceededMemoryLimit });
wire_enum!(WebView_ViewImplementation_ScreenshotType: i32 { Visible, Full });
wire_enum!(Web_CSS_PreferredColorScheme: i32 { Auto, Dark, Light });
wire_enum!(Web_CSS_PreferredContrast: i32 { Auto, Less, More, NoPreference });
wire_enum!(Web_CSS_PreferredMotion: i32 { Auto, NoPreference, Reduce });
wire_enum!(WebView_ProcessType: u8 {
    Browser,
    UI,
    Hub,
    Compositor,
    WebContent,
    RequestServer,
    ImageDecoder,
    MediaServer,
    AudioServer,
    CameraServer,
    VideoDecoderServer,
    WebRTCClient,
    CdmServer,
});
wire_enum!(Web_HTML_InputMode: u8 {
    None,
    Text,
    Telephone,
    Url,
    Email,
    Numeric,
    Decimal,
    Search,
});

/// `Gfx::DrmRenderNode`: DRM render node device numbers (`Libraries/LibGfx/DrmRenderNode.cpp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Encode, Decode)]
pub struct Gfx_DrmRenderNode {
    pub major: u32,
    pub minor: u32,
}

/// `WebView::AccessibilityActionValue`: `Variant<Empty, double, Utf16String, AccessibilityTextRange>`.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum WebView_AccessibilityActionValue {
    Empty,
    Number(f64),
    Text(Utf16String),
    TextRange(WebView_AccessibilityTextRange),
}
wire_enum!(WebView_ProcessPageKind: u8 { TopLevel, Frame });
wire_enum!(WebView_CaptureDevice: u8 { Microphone, Camera });
wire_enum!(Core_GeolocationAuthorization: u8 { NotDetermined, Authorized, Denied, Unknown });
wire_enum!(Core_GeolocationError_Type: u8 { PermissionDenied, PositionUnavailable, Timeout });
wire_enum!(Web_Bindings_NotificationDirection: u8 { Auto, Ltr, Rtl });
wire_enum!(WebView_DefaultBrowserStatus: u8 { Unknown, Unavailable, NotDefault, Default });

/// `Web::SpellingError`: a misspelled run of text in UTF-16 code units (`Libraries/LibWebCommon/Page/SpellingError.cpp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_SpellingError {
    pub offset: u32,
    pub length: u32,
}

/// `Web::WritingSuggestion`: predicted continuation of text around the caret in UTF-16 code units
/// (`Libraries/LibWebCommon/Page/WritingSuggestion.cpp`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_WritingSuggestion {
    pub replacement_start: u32,
    pub replacement_length: u32,
    pub text: Utf16String,
}

/// `Web::NotificationsAPI::NotificationData` (field order matches
/// `Libraries/LibWebCommon/NotificationsAPI/NotificationData.cpp`).
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_NotificationsAPI_NotificationData {
    pub title: Utf16String,
    pub body: Utf16String,
    pub tag: Utf16String,
    pub language: Utf16String,
    pub direction: Web_Bindings_NotificationDirection,
    pub silent: Option<bool>,
    pub require_interaction: bool,
    pub renotify: bool,
}

impl Default for Web_NotificationsAPI_NotificationData {
    fn default() -> Self {
        Self {
            title: Utf16String::default(),
            body: Utf16String::default(),
            tag: Utf16String::default(),
            language: Utf16String::default(),
            direction: Web_Bindings_NotificationDirection::Auto,
            silent: None,
            require_interaction: false,
            renotify: false,
        }
    }
}

/// `WebView::DiscardBlockers`: bitmask of reasons a tab cannot be discarded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Encode, Decode)]
#[repr(transparent)]
pub struct WebView_DiscardBlockers(pub u32);

/// `HTTP::Header`: a header name and value (`Libraries/LibHTTP/Header.cpp`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct HTTP_Header {
    pub name: ByteString,
    pub value: ByteString,
}
wire_enum!(Web_ScreenWakeLockState: i32 { Released, Acquired });
wire_enum!(Web_ViewportIsFullscreen: u8 { Yes, No });
wire_enum!(Web_Bindings_MediaSessionPlaybackState: u8 { None, Paused, Playing });
wire_enum!(Web_Bindings_MediaSessionAction: u8 {
    Play,
    Pause,
    Seekbackward,
    Seekforward,
    Previoustrack,
    Nexttrack,
    Skipad,
    Stop,
    Seekto,
    Togglemicrophone,
    Togglecamera,
    Togglescreenshare,
    Hangup,
    Previousslide,
    Nextslide,
    Enterpictureinpicture,
    Voiceactivity,
});

/// `Web::MediaSession::MediaSessionPositionState` (field order matches `MediaSessionState.cpp`).
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_MediaSession_MediaSessionPositionState {
    pub duration: f64,
    pub playback_rate: f64,
    pub position: f64,
    pub last_position_updated_time_ns: i64,
}

/// `Web::MediaSession::MediaSessionState` (field order matches `MediaSessionState.cpp`: artwork goes last).
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_MediaSession_MediaSessionState {
    pub activation_counter: u64,
    pub title: Utf8String,
    pub artist: Utf8String,
    pub album: Utf8String,
    pub playback_state: Web_Bindings_MediaSessionPlaybackState,
    pub position: Option<Web_MediaSession_MediaSessionPositionState>,
    pub supported_actions: Vec<Web_Bindings_MediaSessionAction>,
    pub artwork: Option<Gfx_ShareableBitmap>,
}

/// `Gfx::GpuDeviceIdentity`: bytes that name a GPU, as the platform's graphics API gives them.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Gfx_GpuDeviceIdentity {
    pub bytes: Vec<u8>,
}

/// `Core::AnonymousBuffer`: shared memory, which goes as whether there is any, then its size and a descriptor of it.
#[derive(Clone, Debug, Default)]
pub struct Core_AnonymousBuffer {
    pub shared_memory: Option<(u64, Arc<OwnedDescriptor>)>,
}

impl PartialEq for Core_AnonymousBuffer {
    fn eq(&self, other: &Self) -> bool {
        match (&self.shared_memory, &other.shared_memory) {
            (None, None) => true,
            (Some((a_size, a_fd)), Some((b_size, b_fd))) => a_size == b_size && Arc::ptr_eq(a_fd, b_fd),
            _ => false,
        }
    }
}

impl Encode for Core_AnonymousBuffer {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.shared_memory.is_some())?;
        if let Some((size, fd)) = &self.shared_memory {
            encoder.encode(size)?;
            let fd = fd.try_clone().map_err(EncodeError::Attachment)?;
            encoder.encode_owned(File(fd))?;
        }
        Ok(())
    }
}

impl Decode for Core_AnonymousBuffer {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        if !decoder.decode::<bool>()? {
            return Ok(Self::default());
        }
        let size = decoder.decode()?;
        let File(fd) = decoder.decode()?;
        Ok(Self {
            shared_memory: Some((size, Arc::new(fd))),
        })
    }
}

/// `URL::Host`: an `AK::Variant` of an IPv4 address, an IPv6 address (as a span of its 16 bytes), a domain and an
/// opaque host.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum URL_Host {
    Ipv4(u32),
    Ipv6(Vec<u8>),
    Domain(Utf8String),
    Opaque(Utf8String),
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct URL_OriginTuple {
    pub scheme: Option<Utf8String>,
    pub host: URL_Host,
    pub port: Option<u16>,
    pub domain: Option<URL_Host>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct URL_OpaqueOrigin {
    pub nonce: [u8; 16],
    pub kind: u8,
}

/// `URL::Origin`: whether it is opaque, as a bool, then what the origin is. A bool goes as the u8 index of a variant.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum URL_Origin {
    Tuple(URL_OriginTuple),
    Opaque(URL_OpaqueOrigin),
}

/// `URL::BlobURLEntry`, as it crosses processes: the token of its blob, if it is one, and the origin it was made in.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct URL_BlobURLEntry {
    pub blob_token: Option<u64>,
    pub origin: URL_Origin,
}

/// `URL::URL`: its serialization, which the receiver parses again, then its blob URL entry, if any.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct URL_URL {
    pub serialization: Utf8String,
    pub blob_url_entry: Option<URL_BlobURLEntry>,
}

impl URL_URL {
    /// A URL that the UI makes. The serialization must be one that the WHATWG basic URL parser accepts.
    pub fn from_serialization(serialization: impl Into<String>) -> Self {
        Self {
            serialization: Utf8String::from(serialization.into()),
            blob_url_entry: None,
        }
    }

    pub fn as_str(&self) -> &str {
        self.serialization.as_str().unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_CrossProcessId {
    pub namespace_id: u64,
    pub local_id: u64,
}

#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_HTML_PictureInPictureWindowHints {
    pub navigable_id: Web_HTML_CrossProcessId,
    pub video_size: Gfx_IntSize,
    /// Zendia: the window shows a document of its own (documentPictureInPicture.requestWindow()).
    pub is_document: bool,
}

#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_HTML_WebViewHints {
    pub popup: bool,
    pub picture_in_picture_window: Option<Web_HTML_PictureInPictureWindowHints>,
    pub width: Option<Web_DevicePixels>,
    pub height: Option<Web_DevicePixels>,
    pub screen_x: Option<Web_DevicePixels>,
    pub screen_y: Option<Web_DevicePixels>,
}

/// The values of `Gfx::BitmapFormat`.
pub mod bitmap_format {
    pub const BGRX8888: u32 = 1;
    pub const BGRA8888: u32 = 2;
    pub const RGBX8888: u32 = 3;
    pub const RGBA8888: u32 = 4;
}

/// The values of `Gfx::AlphaType`.
pub mod alpha_type {
    pub const PREMULTIPLIED: u32 = 0;
    pub const UNPREMULTIPLIED: u32 = 1;
}

/// A bitmap in shared memory. Its rows are `width * 4` bytes apart, as `Gfx::Bitmap::minimum_pitch()` has them.
#[derive(Debug)]
pub struct SharedBitmap {
    pub fd: OwnedDescriptor,
    pub size: Gfx_IntSize,
    pub format: u32,
    pub alpha_type: u32,
}

impl SharedBitmap {
    pub fn pitch(&self) -> usize {
        self.size.width.max(0) as usize * 4
    }

    pub fn size_in_bytes(&self) -> usize {
        self.pitch() * self.size.height.max(0) as usize
    }
}

/// `Gfx::ShareableBitmap`: whether it holds a bitmap, then a descriptor of its memory, its size, format and alpha type.
#[derive(Debug, Default)]
pub struct Gfx_ShareableBitmap(pub Option<SharedBitmap>);

impl Clone for Gfx_ShareableBitmap {
    fn clone(&self) -> Self {
        let cloned = self.0.as_ref().and_then(|bitmap| {
            let fd = bitmap.fd.try_clone().ok()?;
            Some(SharedBitmap {
                fd,
                size: bitmap.size.clone(),
                format: bitmap.format,
                alpha_type: bitmap.alpha_type,
            })
        });
        Self(cloned)
    }
}

impl PartialEq for Gfx_ShareableBitmap {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                #[cfg(unix)]
                let same_handle = {
                    use std::os::fd::AsRawFd;
                    a.fd.as_raw_fd() == b.fd.as_raw_fd()
                };
                #[cfg(windows)]
                let same_handle = a.fd.as_raw() == b.fd.as_raw();
                same_handle && a.size == b.size && a.format == b.format && a.alpha_type == b.alpha_type
            }
            _ => false,
        }
    }
}

impl Encode for Gfx_ShareableBitmap {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.0.is_some())?;
        if let Some(bitmap) = &self.0 {
            let fd = bitmap.fd.try_clone().map_err(EncodeError::Attachment)?;
            encoder.encode_owned(File(fd))?;
            encoder.encode(&bitmap.size)?;
            encoder.encode(&bitmap.format)?;
            encoder.encode(&bitmap.alpha_type)?;
        }
        Ok(())
    }
}

impl Decode for Gfx_ShareableBitmap {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        if !decoder.decode::<bool>()? {
            return Ok(Self(None));
        }
        let File(fd) = decoder.decode()?;
        let size: Gfx_IntSize = decoder.decode()?;
        if size.width <= 0 || size.height <= 0 {
            return Err(DecodeError::InvalidValue("Gfx::ShareableBitmap size"));
        }
        let format = decoder.decode()?;
        if !(bitmap_format::BGRX8888..=bitmap_format::RGBA8888).contains(&format) {
            return Err(DecodeError::InvalidValue("Gfx::ShareableBitmap format"));
        }
        let alpha_type = decoder.decode()?;
        if alpha_type > alpha_type::UNPREMULTIPLIED {
            return Err(DecodeError::InvalidValue("Gfx::ShareableBitmap alpha type"));
        }
        Ok(Self(Some(SharedBitmap {
            fd,
            size,
            format,
            alpha_type,
        })))
    }
}

#[derive(Debug, Encode, Decode)]
pub struct Gfx_LinuxDmaBufPlane {
    pub object_index: u32,
    pub offset: u32,
    pub pitch: u32,
}

/// `Gfx::LinuxDmaBufHandle`: its size, DRM format and modifier, its planes and its objects, each list after its count
/// as a size_t.
#[derive(Debug)]
pub struct Gfx_LinuxDmaBufHandle {
    pub size: Gfx_IntSize,
    pub drm_format: u32,
    pub modifier: u64,
    pub planes: Vec<Gfx_LinuxDmaBufPlane>,
    pub objects: Vec<File>,
}

const MAXIMUM_DMA_BUF_PLANE_COUNT: usize = 4;

impl Encode for Gfx_LinuxDmaBufHandle {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.size)?;
        encoder.encode(&self.drm_format)?;
        encoder.encode(&self.modifier)?;
        encoder.encode(&self.planes.len())?;
        for plane in &self.planes {
            encoder.encode(plane)?;
        }
        encoder.encode(&self.objects.len())?;
        for object in &self.objects {
            encoder.encode(object)?;
        }
        Ok(())
    }
}

impl Decode for Gfx_LinuxDmaBufHandle {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        let size = decoder.decode()?;
        let drm_format = decoder.decode()?;
        let modifier = decoder.decode()?;
        let plane_count: usize = decoder.decode()?;
        if plane_count == 0 || plane_count > MAXIMUM_DMA_BUF_PLANE_COUNT {
            return Err(DecodeError::InvalidValue("dma-buf plane count"));
        }
        let planes = (0..plane_count)
            .map(|_| decoder.decode())
            .collect::<Result<Vec<_>, _>>()?;
        let object_count: usize = decoder.decode()?;
        if object_count == 0 || object_count > MAXIMUM_DMA_BUF_PLANE_COUNT {
            return Err(DecodeError::InvalidValue("dma-buf object count"));
        }
        let objects = (0..object_count)
            .map(|_| decoder.decode())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            size,
            drm_format,
            modifier,
            planes,
            objects,
        })
    }
}

#[derive(Debug, Encode, Decode)]
pub struct Gfx_WindowsD3DHandle {
    pub size: Gfx_IntSize,
    pub file: File,
}

/// `Gfx::SharedImage`, off macOS: the kind of memory it is in, as a u8, then the image.
#[derive(Debug, Encode, Decode)]
pub enum Gfx_SharedImage {
    ShareableBitmap(Gfx_ShareableBitmap),
    LinuxDmaBuf(Gfx_LinuxDmaBufHandle),
    WindowsD3DTexture(Gfx_WindowsD3DHandle),
}

wire_enum!(Gfx_StandardCursor: i32 {
    None,
    Hidden,
    Arrow,
    Crosshair,
    IBeam,
    ResizeHorizontal,
    ResizeVertical,
    ResizeDiagonalTLBR,
    ResizeDiagonalBLTR,
    ResizeColumn,
    ResizeRow,
    Hand,
    Help,
    OpenHand,
    Drag,
    DragCopy,
    DragLink,
    Move,
    Wait,
    Progress,
    Disallowed,
    Eyedropper,
    ZoomIn,
    ZoomOut,
});

#[derive(Debug, Encode, Decode)]
pub struct Gfx_ImageCursor {
    pub bitmap: Gfx_ShareableBitmap,
    pub hotspot: Gfx_IntPoint,
}

/// `Gfx::Cursor`: an `AK::Variant` of a standard cursor and an image.
#[derive(Debug, Encode, Decode)]
pub enum Gfx_Cursor {
    Standard(Gfx_StandardCursor),
    Image(Gfx_ImageCursor),
}

// Context menu, media action, clipboard paste, and `<select>` dropdown wire types.
wire_enum!(WebView_ContextMenuKind: u8 { Page, Link, Image, Media });
wire_enum!(WebView_ContextMenuMediaAction: u8 { TogglePlay, ToggleMute, ToggleControls, ToggleLoop, ToggleStatistics, TogglePictureInPicture, ToggleFullscreen });
wire_enum!(Web_Clipboard_PasteMode: u8 { AllMimeTypes, PlainTextOnly });

/// `Web::MediaContextMenu` (field order matches `Libraries/LibWebCommon/Page/MediaContextMenu.cpp`).
#[derive(Clone, Debug, Default, PartialEq, Encode, Decode)]
pub struct Web_MediaContextMenu {
    pub media_url: Option<URL_URL>,
    pub is_video: bool,
    pub is_playing: bool,
    pub is_muted: bool,
    pub has_user_agent_controls: bool,
    pub is_looping: bool,
    pub is_showing_statistics: bool,
    pub is_fullscreen: bool,
    pub is_picture_in_picture: bool,
    pub can_enter_picture_in_picture: bool,
    /// None when the element ignores changes to its playback rate.
    pub playback_rate: Option<f64>,
}

/// `Web::HTML::SelectItemOption` (wire field order matches `Libraries/LibWebCommon/HTML/SelectItem.cpp`:
/// `id`, `label`, `value`, `selected`, `disabled`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SelectItemOption {
    pub id: u32,
    pub label: Utf16String,
    pub value: Utf16String,
    pub selected: bool,
    pub disabled: bool,
}

/// `Web::HTML::SelectItemOptionGroup`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SelectItemOptionGroup {
    pub label: Utf16String,
    pub items: Vec<Web_HTML_SelectItemOption>,
}

/// `Web::HTML::SelectItemSeparator` (empty struct on the wire).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Web_HTML_SelectItemSeparator;

impl Encode for Web_HTML_SelectItemSeparator {
    fn encode(&self, _encoder: &mut Encoder) -> Result<(), EncodeError> {
        Ok(())
    }
}

impl Decode for Web_HTML_SelectItemSeparator {
    const MIN_ENCODED_SIZE: usize = 0;

    fn decode(_decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self)
    }
}

/// `Web::HTML::SelectItem`: `AK::Variant<SelectItemOption, SelectItemOptionGroup, SelectItemSeparator>`.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Web_HTML_SelectItem {
    Option(Web_HTML_SelectItemOption),
    OptionGroup(Web_HTML_SelectItemOptionGroup),
    Separator(Web_HTML_SelectItemSeparator),
}

// `Web::HTML::PreparedNavigationDescriptor` and its nested wire types.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AK_Empty;

impl Encode for AK_Empty {
    fn encode(&self, _encoder: &mut Encoder) -> Result<(), EncodeError> {
        Ok(())
    }
}

impl Decode for AK_Empty {
    const MIN_ENCODED_SIZE: usize = 0;

    fn decode(_decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self)
    }
}

wire_enum!(Web_HTML_POSTResource_RequestContentType: i32 {
    ApplicationXWWWFormUrlencoded,
    MultipartFormData,
    TextPlain,
});
wire_enum!(Web_ReferrerPolicy_ReferrerPolicy: i32 {
    EmptyString,
    NoReferrer,
    NoReferrerWhenDowngrade,
    SameOrigin,
    Origin,
    StrictOrigin,
    OriginWhenCrossOrigin,
    StrictOriginWhenCrossOrigin,
    UnsafeURL,
});
wire_enum!(Web_HTML_UserNavigationInvolvement: i32 { BrowserUI, Activation, None });
wire_enum!(Web_HTML_InitialInsertion: u8 { Yes, No });
wire_enum!(Web_ContentSecurityPolicy_Directives_NavigationType: i32 { FormSubmission, Other });
wire_enum!(Web_Bindings_SecurityPolicyViolationEventDisposition: u8 { Enforce, Report });
wire_enum!(Web_ContentSecurityPolicy_PolicySource: i32 { Header, Meta });
wire_enum!(Web_HTML_EmbedderPolicyValue: u8 { UnsafeNone, RequireCorp, Credentialless });
wire_enum!(Web_UpgradeInsecureRequests_InsecureRequestsPolicy: u8 { DoNotUpgrade, Upgrade });
wire_enum!(Web_HTML_CanUseCrossOriginIsolatedAPIs: u8 { No, Yes });
wire_enum!(Web_MixedContent_ProhibitsMixedSecurityContexts: u8 {
    ProhibitsMixedSecurityContexts,
    DoesNotRestrictMixedSecurityContexts,
});
wire_enum!(Web_HTML_CrossOriginIsolationMode: u8 { None, Logical, Concrete });

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_POSTResource_Directive {
    pub r#type: Utf16String,
    pub value: Utf16String,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_POSTResource {
    pub request_body: Option<ByteString>,
    pub request_content_type: Web_HTML_POSTResource_RequestContentType,
    pub request_content_type_directives: Vec<Web_HTML_POSTResource_Directive>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Web_HTML_DocumentResource {
    Empty(AK_Empty),
    String(Utf16String),
    Post(Web_HTML_POSTResource),
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_StorageSerializationRecord {
    pub data: ByteString,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_ContentSecurityPolicy_Directives_SerializedDirective {
    pub name: Utf16String,
    pub value: Vec<Utf16String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_ContentSecurityPolicy_SerializedPolicy {
    pub directives: Vec<Web_ContentSecurityPolicy_Directives_SerializedDirective>,
    pub disposition: Web_Bindings_SecurityPolicyViolationEventDisposition,
    pub source: Web_ContentSecurityPolicy_PolicySource,
    pub self_origin: URL_Origin,
    pub pre_parsed_policy_string: Utf8String,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_EmbedderPolicy {
    pub value: Web_HTML_EmbedderPolicyValue,
    pub reporting_endpoint: Utf16String,
    pub report_only_value: Web_HTML_EmbedderPolicyValue,
    pub report_only_reporting_endpoint: Utf16String,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_UpgradeInsecureRequests_HostAndPort {
    pub host: URL_Host,
    pub port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SerializedPolicyContainer {
    pub csp_list: Vec<Web_ContentSecurityPolicy_SerializedPolicy>,
    pub embedder_policy: Web_HTML_EmbedderPolicy,
    pub referrer_policy: Web_ReferrerPolicy_ReferrerPolicy,
    pub force_load_at_top: bool,
    pub insecure_requests_policy: Web_UpgradeInsecureRequests_InsecureRequestsPolicy,
    pub upgrade_insecure_navigations_set: Vec<Web_UpgradeInsecureRequests_HostAndPort>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SerializedWindow {
    pub document_url: URL_URL,
    pub site_for_cookies: URL_Origin,
    pub relevant_settings_object_is_secure_context: bool,
    pub relevant_settings_object_policy_container: Web_HTML_SerializedPolicyContainer,
    pub navigable_is_top_level: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SerializedWorkerGlobalScope {
    pub site_for_cookies: URL_Origin,
    pub relevant_settings_object_is_secure_context: bool,
    pub relevant_settings_object_policy_container: Web_HTML_SerializedPolicyContainer,
    pub is_supported_animation_frame_provider: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Web_HTML_SerializedGlobal {
    Window(Web_HTML_SerializedWindow),
    Worker(Web_HTML_SerializedWorkerGlobalScope),
}

#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_HTML_SerializedEnvironmentSettingsObject {
    pub id: Utf8String,
    pub creation_url: URL_URL,
    pub top_level_creation_url: Option<URL_URL>,
    pub top_level_origin: Option<URL_Origin>,
    pub api_base_url: URL_URL,
    pub origin: URL_Origin,
    pub has_cross_site_ancestor: bool,
    pub is_part_of_the_browser: bool,
    pub policy_container: Web_HTML_SerializedPolicyContainer,
    pub cross_origin_isolated_capability: Web_HTML_CanUseCrossOriginIsolatedAPIs,
    pub prohibits_mixed_security_contexts: Web_MixedContent_ProhibitsMixedSecurityContexts,
    pub agent_cluster_id: Option<u64>,
    pub agent_cluster_cross_origin_isolation_mode: Web_HTML_CrossOriginIsolationMode,
    pub time_origin: f64,
    pub global: Web_HTML_SerializedGlobal,
}

#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_HTML_NavigationSourceSnapshot {
    pub has_transient_activation: bool,
    pub sandboxing_flags: u32,
    pub allows_downloading: bool,
    pub fetch_client: Option<Web_HTML_SerializedEnvironmentSettingsObject>,
    pub source_policy_container: Web_HTML_SerializedPolicyContainer,
    pub browsing_context_group_has_multiple_contexts: bool,
    pub browsing_context_group_has_remote_contexts: bool,
}

#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_HTML_PreparedNavigationDescriptor {
    pub url: URL_URL,
    pub document_resource: Web_HTML_DocumentResource,
    pub history_handling: Web_Bindings_NavigationHistoryBehavior,
    pub navigation_api_state: Option<Web_HTML_StorageSerializationRecord>,
    pub referrer_policy: Web_ReferrerPolicy_ReferrerPolicy,
    pub user_involvement: Web_HTML_UserNavigationInvolvement,
    pub navigation_id: Utf16String,
    pub initial_insertion: Web_HTML_InitialInsertion,
    pub csp_navigation_type: Web_ContentSecurityPolicy_Directives_NavigationType,
    pub source_snapshot_params: Web_HTML_NavigationSourceSnapshot,
    pub initiator_origin_snapshot: URL_Origin,
    pub initiator_base_url_snapshot: URL_URL,
    /// The page hosting the source document, which the Hub sets.
    pub source_page_id: Option<Web_PageId>,
}

include!(concat!(env!("OUT_DIR"), "/HubProtocol.rs"));

impl Eq for Gfx_IntRect {}

#[allow(clippy::derivable_impls)]
impl Default for Gfx_IntRect {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        }
    }
}

/// One entry of a `Web::HTML::FileFilter`: an `AK::Variant` of a kind of file (`image/*`), a MIME type and an
/// extension (`.pdf`), as an `<input type=file accept=...>` lists them.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Web_HTML_FileFilter_FilterType {
    FileType(Web_HTML_FileFilter_FileType),
    MimeType(Utf16String),
    Extension(Utf16String),
}

/// `Web::CSSPixelPoint`: two fixed-point CSS pixel coordinates encoded as their raw `i32` values
/// (`Libraries/LibWebCommon/PixelUnits.cpp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_CSSPixelPoint {
    pub x: i32,
    pub y: i32,
}

wire_enum!(Web_HTML_ScrollRestorationMode: i32 { Auto, Manual });
wire_enum!(Web_HTML_DocumentStateClient: i32 { Tag });
wire_enum!(Web_Fetch_Infrastructure_RequestReferrer: i32 { NoReferrer, Client });
wire_enum!(HTTP_Cookie_SameSiteStatus: u8 { CrossSite, SameSite });
wire_enum!(Web_HTML_UserAgentInitiated: i32 { No, Yes });

/// `Variant<Web::HTML::SerializedPolicyContainer, Web::HTML::DocumentStateClient>`.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Web_HTML_HistoryPolicyContainer {
    PolicyContainer(Web_HTML_SerializedPolicyContainer),
    Client(Web_HTML_DocumentStateClient),
}

/// `Web::Fetch::Infrastructure::RequestReferrerType = Variant<RequestReferrer, URL::URL>`.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Web_Fetch_Infrastructure_RequestReferrerType {
    Referrer(Web_Fetch_Infrastructure_RequestReferrer),
    Url(URL_URL),
}

/// `Web::HTML::SessionHistoryEntryScrollPositionData`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SessionHistoryEntryScrollPositionData {
    pub viewport_scroll_position: Option<Web_CSSPixelPoint>,
}

/// `Web::HTML::SessionHistoryDocumentStateDescriptor` (wire order matches
/// `Libraries/LibWebCommon/HTML/SessionHistoryEntryDescriptor.cpp`).
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SessionHistoryDocumentStateDescriptor {
    pub id: Web_HTML_CrossProcessId,
    pub history_policy_container: Web_HTML_HistoryPolicyContainer,
    pub request_referrer: Web_Fetch_Infrastructure_RequestReferrerType,
    pub request_referrer_policy: Web_ReferrerPolicy_ReferrerPolicy,
    pub initiator_origin: Option<URL_Origin>,
    pub origin: Option<URL_Origin>,
    pub about_base_url: Option<URL_URL>,
    pub resource: Web_HTML_DocumentResource,
    pub navigation_same_site_status: HTTP_Cookie_SameSiteStatus,
    pub reload_pending: bool,
    pub reload_bypasses_cache: bool,
    pub ever_populated: bool,
    pub user_agent_initiated: Web_HTML_UserAgentInitiated,
    pub navigable_target_name: Utf16String,
}

/// `Web::HTML::SessionHistoryEntryDescriptor` (wire order matches
/// `Libraries/LibWebCommon/HTML/SessionHistoryEntryDescriptor.cpp`).
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_SessionHistoryEntryDescriptor {
    pub step: i32,
    pub url: URL_URL,
    pub document_state: Web_HTML_SessionHistoryDocumentStateDescriptor,
    pub classic_history_api_state: Web_HTML_StorageSerializationRecord,
    pub navigation_api_state: Web_HTML_StorageSerializationRecord,
    pub navigation_api_key: Utf16String,
    pub navigation_api_id: Utf16String,
    pub scroll_restoration_mode: Web_HTML_ScrollRestorationMode,
    pub scroll_position_data: Web_HTML_SessionHistoryEntryScrollPositionData,
    pub directive_state_id: Web_HTML_CrossProcessId,
    pub directive_state_value: Option<Utf8String>,
}

/// `Web::HTML::FileFilter`: the kinds of file an `<input type=file>` accepts. Empty means any file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_HTML_FileFilter {
    pub filters: Vec<Web_HTML_FileFilter_FilterType>,
}

wire_enum!(Web_DragEvent_Type: u8 { DragStart, DragMove, DragEnd, Drop });

/// `Web::DragEvent` as `LibWebCommon/Page/DragEvent.cpp` encodes it (its browser data is not sent): a drag of files
/// from another application over a page and its drop.
#[derive(Debug, Encode, Decode)]
pub struct Web_DragEvent {
    pub r#type: Web_DragEvent_Type,
    pub position: Web_DevicePixelPoint,
    pub screen_position: Web_DevicePixelPoint,
    pub button: Web_UIEvents_MouseButton,
    pub buttons: Web_UIEvents_MouseButton,
    pub modifiers: Web_UIEvents_KeyModifier,
    pub files: Vec<Web_HTML_SelectedFile>,
    pub id: u64,
}

/// `Web::HTML::SelectedFile`'s contents: an `AK::Variant` of a descriptor of the file and its bytes, which go as a
/// `ByteBuffer`, the way a `ByteString` does.
#[derive(Debug, Encode, Decode)]
pub enum Web_HTML_SelectedFileContents {
    File(File),
    Bytes(ByteString),
}

/// `Web::HTML::SelectedFile`: a file the user picked or copied, its name, its contents, and when it was last modified
/// (milliseconds since the epoch, the page's `File.lastModified`), if known.
#[derive(Debug, Encode, Decode)]
pub struct Web_HTML_SelectedFile {
    pub name: Utf16String,
    pub contents: Web_HTML_SelectedFileContents,
    pub last_modified: Option<i64>,
}

/// What a `Web::Clipboard::SystemClipboardRepresentation` holds: an `AK::Variant` of bytes (text, or what a page
/// wrote) and a file.
#[derive(Debug, Encode, Decode)]
pub enum Web_Clipboard_SystemClipboardData {
    Bytes(ByteString),
    File(Web_HTML_SelectedFile),
}

/// `Web::Clipboard::SystemClipboardRepresentation`: one form of a clipboard item, named by its MIME type.
#[derive(Debug, Encode, Decode)]
pub struct Web_Clipboard_SystemClipboardRepresentation {
    pub name: Utf8String,
    pub data: Web_Clipboard_SystemClipboardData,
}

/// `Web::Clipboard::SystemClipboardItem`: the forms of what is on the clipboard.
#[derive(Debug, Default, Encode, Decode)]
pub struct Web_Clipboard_SystemClipboardItem {
    pub system_clipboard_representations: Vec<Web_Clipboard_SystemClipboardRepresentation>,
}

impl Web_Clipboard_SystemClipboardItem {
    /// An item of plain text, as the system clipboard's text is to a page.
    pub fn plain_text(text: &str) -> Self {
        Self {
            system_clipboard_representations: vec![Web_Clipboard_SystemClipboardRepresentation {
                name: Utf8String::from("text/plain"),
                data: Web_Clipboard_SystemClipboardData::Bytes(ByteString(text.as_bytes().to_vec())),
            }],
        }
    }

    /// The item's plain text, if it has any.
    pub fn plain_text_of(&self) -> Option<String> {
        self.system_clipboard_representations.iter().find_map(|each| {
            let name = String::from_utf8_lossy(each.name.as_bytes());
            match &each.data {
                Web_Clipboard_SystemClipboardData::Bytes(bytes) if name.split(';').next() == Some("text/plain") => {
                    Some(String::from_utf8_lossy(&bytes.0).into_owned())
                }
                _ => None,
            }
        })
    }

    /// Clones all byte-backed MIME representations (`text/html`, `text/plain`, etc.) so rich copies survive round-trips.
    pub fn clone_bytes_only(&self) -> Self {
        Self {
            system_clipboard_representations: self
                .system_clipboard_representations
                .iter()
                .filter_map(|rep| match &rep.data {
                    Web_Clipboard_SystemClipboardData::Bytes(bytes) => {
                        Some(Web_Clipboard_SystemClipboardRepresentation {
                            name: Utf8String::from(String::from_utf8_lossy(rep.name.as_bytes()).as_ref()),
                            data: Web_Clipboard_SystemClipboardData::Bytes(ByteString(bytes.0.clone())),
                        })
                    }
                    Web_Clipboard_SystemClipboardData::File(_) => None,
                })
                .collect(),
        }
    }
}

/// `Web::TranslationRun` (`Libraries/LibWebCommon/Page/Translation.cpp`): a stretch of a translation unit's text
/// carrying a run token so translated words map back to their original DOM text node.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_TranslationRun {
    pub text: Utf16String,
    pub token: u32,
    pub keep_as_is: bool,
}

/// `Web::TranslationUnit` (`Libraries/LibWebCommon/Page/Translation.cpp`): one document text unit (e.g. a paragraph).
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_TranslationUnit {
    pub id: u64,
    pub runs: Vec<Web_TranslationRun>,
}

/// `Web::TranslationLanguageSample` (`Libraries/LibWebCommon/Page/Translation.cpp`): document language hint + text sample.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct Web_TranslationLanguageSample {
    pub declared_language: Option<Utf8String>,
    pub text: Utf16String,
}

wire_enum!(WebView_CaptureAuthorization: u8 { NotDetermined, Authorized, Denied });
wire_enum!(WebView_NewWindow: i32 { No, Yes, Private });

// The accessibility tree a view's page has, as LibWebCommon/WebView/AccessibilityNodeData.cpp writes it: the nodes go
// IPC-encoded in shared memory, and the details, text style and text geometry a node shares with others go as whether
// it has any, then the value.
wire_enum!(WebView_AccessibilityNodeData_CheckedState: u8 { NotApplicable, Unchecked, Checked, Mixed });
wire_enum!(WebView_AccessibilityNodeData_ExpandedState: u8 { NotApplicable, Collapsed, Expanded });
wire_enum!(WebView_AccessibilityNodeData_PressedState: u8 { NotApplicable, NotPressed, Pressed, Mixed });

/// `WebView::AccessibilityNodeDetails`: what fewer nodes have, kept apart so that nodes can share it.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct WebView_AccessibilityNodeDetails {
    pub description: Utf8String,
    pub value: Utf8String,
    pub url: Utf8String,
    pub language: Utf8String,
    pub live: Utf8String,
    pub keybinding: Utf8String,
    pub column_span: i32,
    pub row_span: i32,
    pub cell_column_index: i32,
    pub table_row_index: i32,
    pub table_row_count: i32,
    pub table_column_count: i32,
    pub table_caption_id: i64,
    pub table_summary: Utf8String,
    pub column_header_ids: Vec<i64>,
    pub row_header_ids: Vec<i64>,
    pub value_numeric: Option<f64>,
    pub value_minimum: Option<f64>,
    pub value_maximum: Option<f64>,
    pub value_step: Option<f64>,
}

impl Default for WebView_AccessibilityNodeDetails {
    fn default() -> Self {
        Self {
            description: Utf8String::default(),
            value: Utf8String::default(),
            url: Utf8String::default(),
            language: Utf8String::default(),
            live: Utf8String::default(),
            keybinding: Utf8String::default(),
            column_span: 1,
            row_span: 1,
            cell_column_index: -1,
            table_row_index: -1,
            table_row_count: -1,
            table_column_count: -1,
            table_caption_id: -1,
            table_summary: Utf8String::default(),
            column_header_ids: Vec::new(),
            row_header_ids: Vec::new(),
            value_numeric: None,
            value_minimum: None,
            value_maximum: None,
            value_step: None,
        }
    }
}

/// `WebView::AccessibilityTextStyle`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct WebView_AccessibilityTextStyle {
    pub font_family: Utf8String,
    pub font_size: Utf8String,
    pub font_weight: Utf8String,
    pub font_style: Utf8String,
    pub color: Utf8String,
    pub background_color: Utf8String,
    pub text_decoration: Utf8String,
}

/// `WebView::AccessibilityTextGeometry`: the character offsets and lines of a text node, packed into one array.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct WebView_AccessibilityTextGeometry {
    pub data: Vec<i32>,
}

/// `WebView::AccessibilityNodeData`.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct WebView_AccessibilityNodeData {
    pub id: i64,
    pub parent_id: i64,
    pub child_ids: Vec<i64>,
    pub role: Utf16String,
    pub name: Utf8String,
    pub display: Utf16String,
    pub bounds: Gfx_IntRect,
    pub is_focused: bool,
    pub is_disabled: bool,
    pub heading_level: i32,
    pub hierarchical_level: i32,
    pub is_selected: bool,
    pub checked_state: WebView_AccessibilityNodeData_CheckedState,
    pub expanded_state: WebView_AccessibilityNodeData_ExpandedState,
    pub is_editable: bool,
    pub is_multi_line: bool,
    pub is_password: bool,
    pub is_read_only: bool,
    pub is_required: bool,
    pub is_invalid: bool,
    pub is_multi_selectable: bool,
    pub pressed_state: WebView_AccessibilityNodeData_PressedState,
    pub is_visited: bool,
    pub caret_offset: i32,
    pub selection_start: i32,
    pub selection_end: i32,
    pub details: Option<WebView_AccessibilityNodeDetails>,
    pub text_style: Option<WebView_AccessibilityTextStyle>,
    pub text_geometry: Option<WebView_AccessibilityTextGeometry>,
}

/// `WebView::AccessibilityTreeDelta`.
#[derive(Clone, Debug, Default, PartialEq, Encode, Decode)]
pub struct WebView_AccessibilityTreeDelta {
    pub changed_nodes: Vec<WebView_AccessibilityNodeData>,
    pub removed_ids: Vec<i64>,
}

/// `WebView::EncodedAccessibilityTree`: the nodes of a tree, IPC-encoded in shared memory.
#[derive(Clone, Debug, Default, PartialEq, Encode, Decode)]
pub struct WebView_EncodedAccessibilityTree {
    pub buffer: Core_AnonymousBuffer,
}

/// `WebView::EncodedAccessibilityTreeDelta`: a change to a tree, IPC-encoded in shared memory.
#[derive(Clone, Debug, Default, PartialEq, Encode, Decode)]
pub struct WebView_EncodedAccessibilityTreeDelta {
    pub buffer: Core_AnonymousBuffer,
}

impl WebView_EncodedAccessibilityTree {
    pub fn decode_nodes(&self) -> Result<Vec<WebView_AccessibilityNodeData>, DecodeError> {
        self.buffer.decode_contents()
    }
}

impl WebView_EncodedAccessibilityTreeDelta {
    pub fn decode_delta(&self) -> Result<WebView_AccessibilityTreeDelta, DecodeError> {
        self.buffer.decode_contents()
    }
}

impl Core_AnonymousBuffer {
    /// Decodes the IPC-encoded value the shared memory holds.
    pub fn decode_contents<T: Decode>(&self) -> Result<T, DecodeError> {
        let Some((size, fd)) = &self.shared_memory else {
            return Err(DecodeError::UnexpectedEnd);
        };
        let size = usize::try_from(*size).map_err(|_| DecodeError::UnexpectedEnd)?;
        if size == 0 {
            return Err(DecodeError::UnexpectedEnd);
        }
        #[cfg(unix)]
        let bytes = {
            use std::os::fd::AsRawFd;
            // SAFETY: Maps the descriptor read-only for the length the sender gave, and unmaps it before returning.
            let mapping = unsafe {
                libc::mmap(
                    core::ptr::null_mut(),
                    size,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    fd.as_raw_fd(),
                    0,
                )
            };
            if mapping == libc::MAP_FAILED {
                return Err(DecodeError::UnexpectedEnd);
            }
            // SAFETY: The mapping holds `size` readable bytes until it is unmapped below.
            #[allow(
                clippy::disallowed_methods,
                reason = "a successful mapping of a non-empty size is never null"
            )]
            let bytes = unsafe { core::slice::from_raw_parts(mapping.cast::<u8>(), size) }.to_vec();
            // SAFETY: The mapping is the one made above.
            unsafe { libc::munmap(mapping, size) };
            bytes
        };
        #[cfg(windows)]
        let bytes = {
            let cloned = fd.try_clone().map_err(|_| DecodeError::UnexpectedEnd)?;
            libipc_rust::copy_payload_from_section(cloned, size).map_err(|_| DecodeError::UnexpectedEnd)?
        };
        Decoder::new(&bytes, std::iter::empty()).decode()
    }
}

/// The C++ `String` of the wire, for code outside this crate that names it.
pub type IpcUtf8String = Utf8String;

/// When a file was last modified, in milliseconds since the epoch, for `Web_HTML_SelectedFile::last_modified`.
pub fn file_last_modified_millis(file: &std::fs::File) -> Option<i64> {
    let modified = file.metadata().ok()?.modified().ok()?;
    let since_epoch = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since_epoch.as_millis()).ok()
}

// Zendia: `Web::Gamepad` (LibWebCommon/Gamepad/GamepadSnapshot.h), for the gamepads the UI reports.
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_Gamepad_GamepadInputDescriptor {
    pub canonical_index: Option<u32>,
    pub logical_minimum: i16,
    pub logical_maximum: i16,
}

#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_Gamepad_GamepadDescription {
    pub handle: u32,
    pub id: Utf8String,
    pub has_standard_mapping: bool,
    pub supports_dual_rumble: bool,
    pub supports_trigger_rumble: bool,
    pub axes: Vec<Web_Gamepad_GamepadInputDescriptor>,
    pub buttons: Vec<Web_Gamepad_GamepadInputDescriptor>,
}

#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub struct Web_Gamepad_GamepadState {
    pub handle: u32,
    pub axis_values: Vec<i16>,
    pub button_values: Vec<i16>,
}
