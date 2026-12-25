/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The setup on Windows. The launcher starts it with `--from <the file that was downloaded>`, and Windows' list of apps
//! with `--remove`. With `--quiet` there is no window: `--folder <folder>` and `--no-desktop-icon` say the rest.
//! Zendia's own "Update and restart" adds `--after <process> --reopen <program> -- <Zendia's arguments>`.

mod package;
mod pc;

use crate::facts::{Doing, Facts, Failure, Have, Looks, News, Order, Task, Trouble, folder_in};
use crate::msi::{self, code};
use crate::play::{Play, Taskbar};
use crate::view::{self, Area, Desktop, Host};
use async_channel::Sender;
use freya::winit::window::Window;
use package::Work;
use pc::Handle;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, POINT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories};
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, FindWindowW, SetForegroundWindow};
use zendia::setup_handoff::{ENV, Handoff, Signal};
use zendia_browser_core::profiles::{legacy_config_dir, xdg_data_root};
use zendia_setup_launcher::{Archive, ArchiveError, Part, SETUP_PROGRAM, status};

const DOWNLOADS: &str = "https://github.com/Planckify-Labs/zendia-desktop/releases/latest";
const LICENCE: &str = "https://opensource.org/license/bsd-2-clause";
/// What the setup needs to run, one name a line, next to it in Zendia's folder.
const LIBRARIES: &str = "zendia-setup.files";
/// How much of installing is unpacking, when that isn't done before.
const UNPACKING: f32 = 0.12;
/// How long Zendia has to draw its window before the setup stops waiting.
const TO_OPEN: Duration = Duration::from_secs(12);
/// How long a Zendia that asked for an update has to end.
const TO_END: Duration = Duration::from_secs(60);
const NO_CONSOLE: u32 = 0x0800_0000;

#[derive(Default)]
struct Wanted {
    from: Option<PathBuf>,
    remove: bool,
    /// Runs from a folder of its own, so Zendia's can go.
    away: bool,
    quiet: bool,
    folder: Option<PathBuf>,
    no_desktop_icon: bool,
    /// The browser that asked for this update, to wait for before anything is replaced.
    after: Option<u32>,
    /// That browser's program, when Zendia is to open again afterwards.
    reopen: Option<PathBuf>,
    /// What Zendia is opened with again: everything after `--`.
    for_zendia: Vec<OsString>,
}

impl Wanted {
    fn read(arguments: &[OsString]) -> Self {
        let mut wanted = Self::default();
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            match argument.to_string_lossy().as_ref() {
                "--from" => wanted.from = arguments.next().map(PathBuf::from),
                "--folder" => wanted.folder = arguments.next().map(PathBuf::from),
                "--remove" => wanted.remove = true,
                "--away" => wanted.away = true,
                "--quiet" => wanted.quiet = true,
                "--no-desktop-icon" => wanted.no_desktop_icon = true,
                "--after" => wanted.after = arguments.next().and_then(|id| id.to_str()?.parse().ok()),
                "--reopen" => wanted.reopen = arguments.next().map(PathBuf::from),
                "--" => wanted.for_zendia = arguments.by_ref().cloned().collect(),
                _ => {}
            }
        }
        wanted
    }
}

pub fn run(arguments: &[OsString]) -> i32 {
    // SAFETY: Neither takes anything of ours. Libraries come from this program's own folder or from Windows', and what
    //         Windows says of its screens is in their real px, also before there is a window.
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let wanted = Wanted::read(arguments);
    if wanted.remove && !wanted.away && !wanted.quiet {
        return match go_away() {
            Ok(()) => status::DONE,
            // It still works from here, only this program itself stays behind.
            Err(_) => work(&wanted),
        };
    }
    if let Some(process) = wanted.after {
        wait_for_end(process);
    }
    let ended = work(&wanted);
    if let Some(old) = &wanted.reopen {
        open_again(old, ended, &wanted.for_zendia);
    }
    if wanted.away {
        clear_up();
    }
    ended
}

/// Waits until the browser that asked for the update has written down what it had open and ended.
fn wait_for_end(process: u32) {
    // SAFETY: It takes numbers. The handle is closed with its owner.
    if let Some(process) = unsafe { Handle::new(OpenProcess(PROCESS_SYNCHRONIZE, 0, process)) } {
        // One that stays is closed by the install, as any running Zendia is.
        pc::first_of(&[&process], TO_END);
    }
}

/// Opens Zendia again after an update it asked for: the new one, or `old` if nothing was installed.
fn open_again(old: &Path, ended: i32, arguments: &[OsString]) {
    let new = pc::installed()
        .map(|installed| installed.folder.join("bin").join("zendia.exe"))
        .filter(|program| ended == status::DONE && program.is_file());
    let program = new.as_deref().unwrap_or(old);
    let mut command = Command::new(program);
    command.args(arguments).env("ZENDIA_RESTORE_SESSION_ONCE", "1");
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    // There is no window to tell it in, and nothing else to try.
    let _ = command.spawn();
}

fn work(wanted: &Wanted) -> i32 {
    let name = pc::wide("Local\\ZendiaSetup");
    // SAFETY: The name ends with a zero. The error is read before anything else can change it.
    let (only_one, is_second) = unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        (Handle::new(mutex), GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if is_second {
        let title = pc::wide("Zendia Setup");
        // SAFETY: The title ends with a zero, and a window that is not there only makes the second call fail.
        unsafe { SetForegroundWindow(FindWindowW(std::ptr::null(), title.as_ptr())) };
        return status::CLOSED;
    }
    let (news, heard) = async_channel::unbounded();
    let worker = Arc::new(Worker::new(wanted, news.clone()));
    if wanted.quiet {
        drop(heard);
        let facts = worker.facts().clone();
        return match facts.task {
            Task::Install => worker.install(facts.desktop_icon),
            Task::Remove => worker.remove(true),
        };
    }
    let is_removal = wanted.remove;
    let host = Rc::new(OnWindows {
        worker: Arc::clone(&worker),
        window: Cell::new(0),
        show: RefCell::new(None),
        is_removal,
    });
    let looks = host.looks(false);
    let facts = worker.facts().clone();
    worker.unpack();
    view::show(Play::new(facts, looks, pc::system()), host, news, heard);
    drop(only_one);
    if worker.is_done.load(Ordering::SeqCst) {
        status::DONE
    } else {
        status::CLOSED
    }
}

/* From a folder of its own */

/// Runs this program again from a new folder, for the one it is in is to go.
fn go_away() -> std::io::Result<()> {
    let program = std::env::current_exe()?;
    let here = program.parent().unwrap_or(Path::new("."));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let away = std::env::temp_dir().join(format!("ZendiaSetup-{}-{}", std::process::id(), now.as_nanos()));
    let libraries = std::fs::read_to_string(here.join(LIBRARIES))?;
    std::fs::create_dir(&away)?;
    for name in std::iter::once(SETUP_PROGRAM).chain(libraries.lines().map(str::trim)) {
        if !name.is_empty() && !name.contains(['/', '\\', ':']) && !away.join(name).exists() {
            std::fs::copy(here.join(name), away.join(name))?;
        }
    }
    let program = Command::new(away.join(SETUP_PROGRAM))
        .args(["--remove", "--away"])
        .current_dir(&away)
        .spawn()?;
    // SAFETY: It takes a number.
    unsafe { AllowSetForegroundWindow(program.id()) };
    Ok(())
}

/// Has Windows delete the folder this program ran from, once it has ended.
fn clear_up() {
    let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(Path::to_path_buf))
    else {
        return;
    };
    let temporary = std::env::temp_dir();
    let is_ours = folder
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("ZendiaSetup-"));
    if !is_ours {
        return;
    }
    let _ = Command::new(system_program("cmd.exe"))
        .raw_arg(r#"/d /c ping -n 4 127.0.0.1 >nul & rd /s /q "%ZENDIA_SETUP_DIR%""#)
        .env("ZENDIA_SETUP_DIR", folder)
        .current_dir(temporary)
        .creation_flags(NO_CONSOLE)
        .spawn();
}

fn system_program(name: &str) -> PathBuf {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    windows.join("System32").join(name)
}

/* The work */

enum Unpacking {
    NotBegun,
    Going(f32),
    Done(PathBuf),
    Broken(ArchiveError),
}

/// Does what takes a while, on threads of its own.
struct Worker {
    news: Sender<News>,
    facts: Mutex<Facts>,
    archive: Option<Arc<Archive>>,
    package: Mutex<Unpacking>,
    unpacked: Condvar,
    is_stopped: AtomicBool,
    /// A Zendia was running, and was closed for this.
    has_closed: AtomicBool,
    is_done: AtomicBool,
}

impl Worker {
    fn new(wanted: &Wanted, news: Sender<News>) -> Self {
        let archive = wanted.from.as_deref().map(Archive::open);
        let is_damaged = !wanted.remove && !matches!(archive, Some(Ok(_)));
        let archive = archive.and_then(Result::ok).map(Arc::new);
        let installed = pc::installed();
        let contents = archive.as_ref().map(|archive| &archive.contents);
        let packed: u64 = archive
            .iter()
            .flat_map(|archive| archive.of(Part::Package))
            .map(|entry| entry.size)
            .sum();
        let size = contents.map_or(0, |contents| contents.installed_bytes);
        let version = match (contents, &installed) {
            (Some(contents), _) => contents.version.clone(),
            (None, Some(installed)) => installed.version.clone(),
            (None, None) => env!("CARGO_PKG_VERSION").into(),
        };
        let folder = match (&installed, &wanted.folder) {
            (Some(installed), _) => installed.folder.clone(),
            (None, Some(folder)) => folder.clone(),
            (None, None) => pc::usual_folder(),
        };
        let mut facts = Facts {
            task: if wanted.remove { Task::Remove } else { Task::Install },
            version,
            size,
            // Windows keeps the package, and we unpack it first.
            needs: size + 2 * packed,
            have: installed.map(|installed| Have {
                running: pc::runs_in(&installed.folder),
                version: installed.version,
            }),
            place: pc::place(folder),
            elsewhere: None,
            desktop_icon: !wanted.no_desktop_icon && !pc::wants_no_desktop_icon(),
            damaged: is_damaged,
        };
        look_for_room(&mut facts);
        Self {
            news,
            facts: Mutex::new(facts),
            archive,
            package: Mutex::new(Unpacking::NotBegun),
            unpacked: Condvar::new(),
            is_stopped: AtomicBool::new(false),
            has_closed: AtomicBool::new(false),
            is_done: AtomicBool::new(false),
        }
    }

    fn facts(&self) -> MutexGuard<'_, Facts> {
        self.facts.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn tell(&self, news: News) {
        let _ = self.news.try_send(news);
    }

    fn learn(&self, change: impl FnOnce(&mut Facts)) {
        let mut facts = self.facts();
        change(&mut facts);
        look_for_room(&mut facts);
        self.tell(News::Learned(facts.clone()));
    }

    /// Runs `work` beside the window.
    fn beside(self: &Arc<Self>, work: impl FnOnce(&Arc<Self>) + Send + 'static) {
        let worker = Arc::clone(self);
        if std::thread::Builder::new().spawn(move || work(&worker)).is_err() {
            self.fail(Failure {
                trouble: Trouble::Other,
                code: 0,
                said: vec!["No thread could be started.".into()],
            });
        }
    }

    fn fail(&self, failure: Failure) -> i32 {
        self.tell(News::Failed(failure));
        status::FAILED
    }

    /// Takes the package out of the download, unless that is done or being done. It begins before anybody waits for it.
    fn unpack(self: &Arc<Self>) {
        let Some(archive) = self.archive.clone() else {
            return;
        };
        {
            let mut state = self.package.lock().unwrap_or_else(|error| error.into_inner());
            if matches!(*state, Unpacking::Going(_) | Unpacking::Done(_)) {
                return;
            }
            *state = Unpacking::Going(0.0);
        }
        self.beside(move |worker| worker.unpack_from(&archive));
    }

    fn unpack_from(&self, archive: &Archive) {
        let set = |state: Unpacking| {
            *self.package.lock().unwrap_or_else(|error| error.into_inner()) = state;
            self.unpacked.notify_all();
        };
        let folder = std::env::current_exe()
            .ok()
            .and_then(|program| program.parent().map(Path::to_path_buf))
            .unwrap_or_else(std::env::temp_dir);
        let Some(entry) = archive.of(Part::Package).next() else {
            return set(Unpacking::Broken(ArchiveError::Empty));
        };
        let whole = entry.size.max(1) as f32;
        set(
            match archive.extract(entry, &folder, |bytes| {
                set(Unpacking::Going(bytes as f32 / whole));
                true
            }) {
                Ok(package) => Unpacking::Done(package),
                Err(error) => Unpacking::Broken(error),
            },
        );
    }

    /// Waits for the package. `None` if it was told to stop.
    fn package(&self) -> Option<Result<PathBuf, Failure>> {
        let mut state = self.package.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            match &*state {
                Unpacking::Done(package) => return Some(Ok(package.clone())),
                Unpacking::Broken(error) => {
                    let is_full = matches!(error, ArchiveError::Io(error)
                        if error.kind() == std::io::ErrorKind::StorageFull);
                    let trouble = match error {
                        ArchiveError::Io(_) if is_full => Trouble::Full,
                        ArchiveError::Io(_) => Trouble::Other,
                        _ => Trouble::Damaged,
                    };
                    return Some(Err(Failure {
                        trouble,
                        code: 0,
                        said: vec![error.to_string()],
                    }));
                }
                Unpacking::NotBegun => return None,
                Unpacking::Going(share) => self.tell(News::Progress {
                    done: share * UNPACKING,
                    doing: Doing::Unpacking,
                }),
            }
            if self.is_stopped.load(Ordering::SeqCst) {
                return None;
            }
            state = self
                .unpacked
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }

    fn close_zendia(&self, folder: &Path, done: f32) {
        if pc::runs_in(folder) {
            self.tell(News::Progress {
                done,
                doing: Doing::Closing,
            });
            if pc::close_zendia(folder) {
                self.has_closed.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Has Windows Installer work, and tells how far it is from `start` on.
    fn hand_over(&self, work: &Work, start: f32) -> package::Outcome {
        let last = Mutex::new((-1.0f32, Doing::Unpacking));
        package::run(work, &|done, doing| {
            let done = start + (1.0 - start) * done;
            let mut last = last.lock().unwrap_or_else(|error| error.into_inner());
            if done - last.0 >= 0.002 || doing != last.1 {
                *last = (done, doing);
                self.tell(News::Progress { done, doing });
            }
            !self.is_stopped.load(Ordering::SeqCst)
        })
    }

    fn install(self: &Arc<Self>, desktop_icon: bool) -> i32 {
        if self.archive.is_none() {
            return self.fail(Failure {
                trouble: Trouble::Damaged,
                code: 0,
                said: Vec::new(),
            });
        }
        self.unpack();
        let has_to_wait = {
            let state = self.package.lock().unwrap_or_else(|error| error.into_inner());
            !matches!(*state, Unpacking::Done(_))
        };
        let package = match self.package() {
            Some(Ok(package)) => package,
            Some(Err(failure)) => return self.fail(failure),
            None => {
                self.tell(News::Stopped);
                return status::CLOSED;
            }
        };
        let start = if has_to_wait { UNPACKING } else { 0.0 };
        let installed = pc::installed();
        let folder = self.facts().place.folder.clone();
        if let Some(installed) = &installed {
            self.close_zendia(&installed.folder, start);
        }
        let outcome = self.hand_over(
            &Work::Install {
                package: &package,
                folder: &folder,
                desktop_icon,
                product: installed.as_ref().map(|installed| installed.product.as_str()),
            },
            start,
        );
        if outcome.is_done() {
            self.is_done.store(true, Ordering::SeqCst);
            self.tell(News::Installed);
            return status::DONE;
        }
        self.gone_wrong(&outcome, &folder)
    }

    fn gone_wrong(&self, outcome: &package::Outcome, folder: &Path) -> i32 {
        if outcome.code == code::STOPPED || self.is_stopped.load(Ordering::SeqCst) {
            self.tell(News::Stopped);
            return status::CLOSED;
        }
        self.fail(msi::failure(
            outcome.code,
            &outcome.said,
            &outcome.holding,
            &folder.to_string_lossy(),
        ))
    }

    fn remove(&self, keep_data: bool) -> i32 {
        if let Some(installed) = pc::installed() {
            self.close_zendia(&installed.folder, 0.0);
            let work = Work::Remove {
                product: &installed.product,
            };
            let outcome = self.hand_over(&work, 0.0);
            if !outcome.is_done() && outcome.code != code::NOT_THERE {
                return self.gone_wrong(&outcome, &installed.folder);
            }
        }
        if !keep_data {
            // Profiles somebody keeps elsewhere stay: they are not only Zendia's to delete.
            for folder in [legacy_config_dir(), xdg_data_root()].into_iter().flatten() {
                let is_ours = folder
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("zendia"));
                if is_ours {
                    let _ = std::fs::remove_dir_all(&folder);
                }
            }
        }
        self.is_done.store(true, Ordering::SeqCst);
        self.tell(News::Removed);
        status::DONE
    }

    /// Starts Zendia. It doesn't run from our folder, which has to go.
    fn zendia(&self) -> Command {
        let folder = self.facts().place.folder.clone();
        let mut command = Command::new(folder.join("bin").join("zendia.exe"));
        command.current_dir(folder);
        if self.has_closed.load(Ordering::SeqCst) {
            // It was closed for the setup, and goes on where it was.
            command.env("ZENDIA_RESTORE_SESSION_ONCE", "1");
        }
        command
    }

    /// Starts Zendia where `area` is and waits until it has drawn itself.
    fn open(&self, area: Area) {
        let setup = std::process::id();
        let handoff = Handoff {
            setup,
            area: [area.x, area.y, area.w, area.h].map(|number| number.round() as i32),
        };
        let first_page = Handle::event(&Signal::FirstPage.event_name(setup));
        let ready = Handle::event(&Signal::Ready.event_name(setup));
        let started = self.zendia().env(ENV, handoff.to_env()).spawn();
        let mut first_run = false;
        if let (Ok(zendia), Some(first_page), Some(ready)) = (started, first_page, ready) {
            // SAFETY: They take numbers. The handle is closed with its owner.
            let ended = unsafe {
                AllowSetForegroundWindow(zendia.id());
                Handle::new(OpenProcess(PROCESS_SYNCHRONIZE, 0, zendia.id()))
            };
            let signs: Vec<&Handle> = [Some(&first_page), Some(&ready), ended.as_ref()]
                .into_iter()
                .flatten()
                .collect();
            first_run = pc::first_of(&signs, TO_OPEN) == Some(0);
        }
        self.tell(News::Opened { first_run });
    }
}

/// How much room there is now, and where there is more if that is too little.
fn look_for_room(facts: &mut Facts) {
    facts.place = pc::place(std::mem::take(&mut facts.place.folder));
    facts.elsewhere = if facts.task == Task::Install && !facts.fits() && facts.have.is_none() {
        pc::elsewhere(facts.needs, &facts.place)
    } else {
        None
    };
}

/* The window's side */

struct OnWindows {
    worker: Arc<Worker>,
    window: Cell<isize>,
    /// Says that Zendia's window may show.
    show: RefCell<Option<Handle>>,
    is_removal: bool,
}

impl OnWindows {
    fn pick_folder(&self) {
        let owner = Owner(self.window.get());
        self.worker.beside(move |worker| {
            let now = worker.facts().place.folder.clone();
            let there = now.ancestors().skip(1).find(|folder| folder.is_dir());
            let mut dialog = rfd::FileDialog::new().set_title("Where Zendia goes").set_parent(&owner);
            if let Some(there) = there {
                dialog = dialog.set_directory(there);
            }
            if let Some(picked) = dialog.pick_folder() {
                worker.learn(|facts| facts.place.folder = folder_in(&picked));
            }
        });
    }
}

/// Our window, for the folder dialog to be on top of.
struct Owner(isize);

impl freya::winit::raw_window_handle::HasWindowHandle for Owner {
    fn window_handle(
        &self,
    ) -> Result<freya::winit::raw_window_handle::WindowHandle<'_>, freya::winit::raw_window_handle::HandleError> {
        use freya::winit::raw_window_handle::{HandleError, RawWindowHandle, Win32WindowHandle, WindowHandle};
        let window = std::num::NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?;
        // SAFETY: The setup's window stays for as long as it asks for a folder.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(window))) })
    }
}

impl freya::winit::raw_window_handle::HasDisplayHandle for Owner {
    fn display_handle(
        &self,
    ) -> Result<freya::winit::raw_window_handle::DisplayHandle<'_>, freya::winit::raw_window_handle::HandleError> {
        Ok(freya::winit::raw_window_handle::DisplayHandle::windows())
    }
}

impl Host for OnWindows {
    fn room(&self) -> Option<(Area, f32)> {
        pc::screen_at_pointer()
    }

    fn looks(&self, dark: bool) -> Looks {
        let desktop = zendia::ui::liquid_glass::GlassAppearance::from_desktop();
        Looks {
            dark: pc::prefers_dark().unwrap_or(dark),
            still: desktop.reduce_motion,
            solid: pc::is_transparency_off(),
            contrast: desktop.increase_contrast,
        }
    }

    fn desktop(&self) -> Option<Desktop> {
        pc::picture()
    }

    fn origin(&self) -> Option<(f32, f32)> {
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: A window that is not there only makes the call fail.
        let is_there = self.window.get() != 0 && unsafe { ClientToScreen(self.window.get() as _, &mut at) } != 0;
        is_there.then_some((at.x as f32, at.y as f32))
    }

    fn meet(&self, window: &Window) {
        let Some(window) = freya_winit::backdrop::native_win32_hwnd(window) else {
            return;
        };
        self.window.set(window);
        zendia_browser_core::desktop::set_primary_window_hwnd(window);
        // The window is larger than what it shows, so nothing of Windows' own may show where it ends: no round corners,
        // no line around it, and no shadow.
        for (attribute, value) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND as u32),
            (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
            (DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED as u32),
        ] {
            // SAFETY: The value is as large as said. Windows 10 does not know the first two, and those calls fail.
            unsafe {
                DwmSetWindowAttribute(
                    window as _,
                    attribute as u32,
                    (&raw const value).cast(),
                    size_of_val(&value) as u32,
                )
            };
        }
    }

    fn carry_out(&self, order: Order) {
        let worker = &self.worker;
        match order {
            Order::Install { desktop_icon } => {
                worker.is_stopped.store(false, Ordering::SeqCst);
                worker.beside(move |worker| {
                    worker.install(desktop_icon);
                });
            }
            Order::Remove { keep_data } => {
                worker.is_stopped.store(false, Ordering::SeqCst);
                worker.beside(move |worker| {
                    worker.remove(keep_data);
                });
            }
            Order::Stop => worker.is_stopped.store(true, Ordering::SeqCst),
            Order::Open => {
                self.show
                    .replace(Handle::event(&Signal::Show.event_name(std::process::id())));
                let area = self.landing().unwrap_or(Area {
                    x: 0.0,
                    y: 0.0,
                    w: 1280.0,
                    h: 860.0,
                });
                worker.beside(move |worker| worker.open(area));
            }
            Order::Reveal => {
                if let Some(show) = &*self.show.borrow() {
                    show.set();
                }
            }
            Order::OpenInstalled => {
                let _ = worker.zendia().spawn();
            }
            Order::PickFolder => self.pick_folder(),
            Order::PutIn(place) => worker.learn(|facts| facts.place = place),
            Order::Look => worker.learn(|_| {}),
            Order::Copy(text) => {
                let _ = freya::clipboard::Clipboard::set(text);
            }
            Order::Licence => pc::open_page(LICENCE),
            Order::Download => pc::open_page(DOWNLOADS),
            Order::Close => {
                if worker.has_closed.load(Ordering::SeqCst) && !worker.is_done.load(Ordering::SeqCst) {
                    // Nothing came of it, and whoever had Zendia open gets it back.
                    let _ = worker.zendia().spawn();
                }
            }
        }
    }

    fn landing(&self) -> Option<Area> {
        let (screen, scale) = pc::screen_of(self.window.get())?;
        // As large as Zendia opens by itself (`zendia::browser::browser_window_config`).
        let (w, h) = ((1280.0 * scale).min(screen.w), (860.0 * scale).min(screen.h));
        Some(Area {
            x: (screen.x + (screen.w - w) / 2.0).round(),
            y: (screen.y + (screen.h - h) / 2.0).round(),
            w: w.round(),
            h: h.round(),
        })
    }

    fn taskbar(&self, taskbar: Taskbar) {
        // What went wrong is told by the window alone.
        match taskbar {
            Taskbar::Share(share) => zendia_browser_core::desktop::taskbar_progress(Some(share), 1),
            Taskbar::Trouble(_) | Taskbar::Nothing => zendia_browser_core::desktop::taskbar_progress(None, 0),
        }
    }

    fn drags(&self) -> bool {
        // SAFETY: It takes a number. The highest bit says that the button is held.
        unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) < 0 }
    }

    fn no_window(&self) {
        if self.is_removal
            && let Some(installed) = pc::installed()
        {
            // Windows' own window takes it off just as well.
            let _ = Command::new(system_program("msiexec.exe"))
                .arg("/x")
                .arg(installed.product)
                .spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(wanted: &Wanted) -> (Arc<Worker>, async_channel::Receiver<News>) {
        let (news, heard) = async_channel::unbounded();
        (Arc::new(Worker::new(wanted, news)), heard)
    }

    #[test]
    fn what_is_wanted_is_read() {
        let read = |line: &str| Wanted::read(&line.split(' ').map(OsString::from).collect::<Vec<_>>());
        let install = read(r"--from C:\Zendia-setup.exe --quiet --folder D:\Zendia --no-desktop-icon");
        assert_eq!(install.from, Some(PathBuf::from(r"C:\Zendia-setup.exe")));
        assert_eq!(install.folder, Some(PathBuf::from(r"D:\Zendia")));
        assert!(install.quiet && install.no_desktop_icon && !install.remove);
        let remove = read("--remove --away");
        assert!(remove.remove && remove.away && !remove.quiet);
        let update = read(r"--quiet --after 42 --reopen C:\zendia.exe -- --profile-path D:\p --remove");
        assert_eq!(update.after, Some(42));
        assert_eq!(update.reopen, Some(PathBuf::from(r"C:\zendia.exe")));
        // What is Zendia's is left alone.
        assert_eq!(update.for_zendia, ["--profile-path", r"D:\p", "--remove"]);
        assert!(!update.remove);
    }

    #[test]
    fn a_download_that_is_cut_short_is_told() {
        let (worker, heard) = worker(&Wanted {
            from: std::env::current_exe().ok(),
            ..Wanted::default()
        });
        assert!(worker.facts().damaged);
        assert_eq!(worker.install(true), status::FAILED);
        let Ok(News::Failed(failure)) = heard.try_recv() else {
            panic!("nothing was told");
        };
        assert_eq!(failure.trouble, Trouble::Damaged);
    }

    #[test]
    fn there_is_room_where_zendia_goes() {
        let place = pc::place(pc::usual_folder());
        assert!(place.free > 0, "{place:?}");
        assert!(place.folder.ends_with(r"Programs\Zendia"));
        // Not even all drives together have that much.
        assert_eq!(pc::elsewhere(u64::MAX, &place), None);
    }

    #[test]
    fn whoever_signals_first_is_heard() {
        let event = |name: &str| Handle::event(&format!("Local\\ZendiaSetupTest-{}-{name}", std::process::id()));
        let (first, second) = (event("first").unwrap(), event("second").unwrap());
        let soon = Duration::from_millis(50);
        assert_eq!(pc::first_of(&[&first, &second], soon), None);
        // Zendia finds the event by its name.
        event("second").unwrap().set();
        assert_eq!(pc::first_of(&[&first, &second], soon), Some(1));
        first.set();
        assert_eq!(pc::first_of(&[&first, &second], soon), Some(0));
    }

    /// With `ZENDIA_SETUP_TEST_PROGRAM`, a program that does Zendia's side of it, this also starts one.
    #[test]
    fn zendia_opens_where_the_setup_is() {
        let Some(program) = std::env::var_os("ZENDIA_SETUP_TEST_PROGRAM") else {
            return;
        };
        let folder = std::env::temp_dir().join(format!("zendia-handoff-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        std::fs::copy(program, folder.join("bin").join("zendia.exe")).unwrap();
        let (worker, heard) = worker(&Wanted {
            folder: Some(folder.clone()),
            ..Wanted::default()
        });
        let show = Handle::event(&Signal::Show.event_name(std::process::id())).unwrap();
        worker.open(Area {
            x: 10.0,
            y: 20.0,
            w: 1280.0,
            h: 860.0,
        });
        assert_eq!(heard.try_recv(), Ok(News::Opened { first_run: true }));
        assert!(pc::runs_in(&folder));
        show.set();
        // It is closed the way an update closes it.
        assert!(pc::close_zendia(&folder));
        assert!(!pc::runs_in(&folder));
        let _ = std::fs::remove_dir_all(folder);
    }

    /// With `ZENDIA_SETUP_TEST_FILE`, a finished setup, this installs, stops and removes for real.
    #[test]
    fn it_installs_stops_and_removes() {
        let Some(setup) = std::env::var_os("ZENDIA_SETUP_TEST_FILE") else {
            return;
        };
        assert!(pc::installed().is_none(), "this would replace the Zendia that is here");
        let folder = std::env::temp_dir().join(format!("zendia-installed-{}", std::process::id()));
        let wanted = Wanted {
            from: Some(setup.into()),
            folder: Some(folder.clone()),
            ..Wanted::default()
        };

        let (first, heard) = worker(&wanted);
        assert_eq!(first.install(false), status::DONE);
        let (mut last, mut steps, mut ended) = (0.0, 0, None);
        while let Ok(news) = heard.try_recv() {
            match news {
                News::Progress { done, doing } => {
                    assert!(done >= last, "{doing:?} went back from {last} to {done}");
                    (last, steps) = (done, steps + 1);
                }
                news => ended = Some(news),
            }
        }
        assert_eq!(ended, Some(News::Installed));
        println!("{steps} steps, the last at {last}");
        assert!(steps > 5 && last > 0.8, "{steps} steps, the last at {last}");
        assert!(folder.join("bin").join("zendia.exe").is_file());
        assert!(pc::wants_no_desktop_icon());
        assert_eq!(first.remove(true), status::DONE);
        assert!(pc::installed().is_none() && !folder.join("bin").exists());

        // It unpacks next to this program, where the first one's package still is.
        if let Unpacking::Done(package) = &*first.package.lock().unwrap() {
            std::fs::remove_file(package).unwrap();
        }
        let (second, heard) = worker(&wanted);
        let working = std::thread::spawn({
            let second = Arc::clone(&second);
            move || second.install(true)
        });
        // Not before Windows Installer is at it.
        while let Ok(news) = heard.recv_blocking() {
            match news {
                News::Progress { done, .. } if done > 0.3 => break,
                News::Progress { .. } => {}
                news => panic!("it ended before it was stopped: {news:?}"),
            }
        }
        second.is_stopped.store(true, Ordering::SeqCst);
        let ended = working.join().unwrap();
        let last = std::iter::from_fn(|| heard.try_recv().ok()).last();
        if ended == status::DONE {
            // It was too late, as it always is under Wine, which goes on whatever it is told.
            assert_eq!(last, Some(News::Installed));
            assert_eq!(second.remove(true), status::DONE);
        } else {
            assert_eq!((ended, last), (status::CLOSED, Some(News::Stopped)));
        }
        assert!(pc::installed().is_none());
    }
}
