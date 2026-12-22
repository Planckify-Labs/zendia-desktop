/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Has Windows Installer put the package in, or take it out, without a window of its own. Until it is done, it can be
//! told to stop, and then puts everything back.

use super::pc::wide;
use crate::facts::{Doing, Task};
use crate::msi::{Progress, Said, code, property};
use std::ffi::c_void;
use std::path::Path;
use std::sync::Mutex;
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLLEVEL_DEFAULT, INSTALLSTATE_ABSENT, INSTALLUILEVEL_NONE, MSIHANDLE, MsiCloseHandle, MsiConfigureProductExW,
    MsiDatabaseOpenViewW, MsiFormatRecordW, MsiInstallProductW, MsiOpenDatabaseW, MsiRecordGetFieldCount,
    MsiRecordGetInteger, MsiRecordGetStringW, MsiSetExternalUIRecord, MsiSetInternalUI, MsiViewExecute, MsiViewFetch,
};

/// The kinds of messages, which are the highest byte of what comes with one.
const ERROR: u32 = 0x01;
const FATAL: u32 = 0x00;
const FILES_IN_USE: u32 = 0x05;
const ACTION: u32 = 0x08;
const ACTION_DATA: u32 = 0x09;
const PROGRESS: u32 = 0x0a;
const RM_FILES_IN_USE: u32 = 0x19;
const HEARD: [u32; 7] = [
    ERROR,
    FATAL,
    FILES_IN_USE,
    ACTION,
    ACTION_DATA,
    PROGRESS,
    RM_FILES_IN_USE,
];

const LEAVE_IT_TO_WINDOWS: i32 = 0;
const FINE: i32 = 1;
const STOP: i32 = 2;

/// What is put in, or taken out.
pub enum Work<'a> {
    Install {
        package: &'a Path,
        folder: &'a Path,
        desktop_icon: bool,
        /// The product that is here, if one is.
        product: Option<&'a str>,
    },
    Remove {
        product: &'a str,
    },
}

#[derive(Default)]
pub struct Outcome {
    pub code: u32,
    pub said: Vec<Said>,
    /// The apps that had files open.
    pub holding: Vec<String>,
}

impl Outcome {
    pub fn is_done(&self) -> bool {
        matches!(self.code, code::DONE | code::RESTARTS | code::NEEDS_RESTART)
    }
}

struct Listener<'a> {
    heard: Mutex<(Progress, Outcome)>,
    /// Told how far it is. Says whether to go on.
    went_on: &'a (dyn Fn(f32, Doing) -> bool + Sync),
}

pub fn run(work: &Work, went_on: &(dyn Fn(f32, Doing) -> bool + Sync)) -> Outcome {
    let (task, replaces) = match work {
        Work::Install { product, .. } => (Task::Install, product.is_some()),
        Work::Remove { .. } => (Task::Remove, false),
    };
    let listener = Listener {
        heard: Mutex::new((Progress::new(task, replaces), Outcome::default())),
        went_on,
    };
    let filter = HEARD.iter().fold(0, |filter, kind| filter | 1 << kind);
    // SAFETY: `listener` stays until nobody listens any more, and all texts end with a zero.
    let code = unsafe {
        MsiSetInternalUI(INSTALLUILEVEL_NONE, std::ptr::null_mut());
        MsiSetExternalUIRecord(Some(hear), filter, (&raw const listener).cast(), None);
        let code = match work {
            Work::Install {
                package,
                folder,
                desktop_icon,
                product,
            } => {
                let mut line = vec![
                    property("INSTALLFOLDER", &folder.to_string_lossy()),
                    property("DESKTOPICON", if *desktop_icon { "1" } else { "0" }),
                    // What needs a restart is left for the next one.
                    "REBOOT=ReallySuppress".to_string(),
                    // Zendia is closed by now, and nothing else is closed without a question.
                    "MSIRESTARTMANAGERCONTROL=Disable".to_string(),
                ];
                if product.is_some() && product_of(package).as_deref() == *product {
                    // The very same package: all of its files are written again.
                    line.push("REINSTALL=ALL REINSTALLMODE=amus".to_string());
                }
                let (package, line) = (wide(package), wide(line.join(" ")));
                MsiInstallProductW(package.as_ptr(), line.as_ptr())
            }
            Work::Remove { product } => {
                let (product, line) = (
                    wide(product),
                    wide("REBOOT=ReallySuppress MSIRESTARTMANAGERCONTROL=Disable"),
                );
                MsiConfigureProductExW(
                    product.as_ptr(),
                    INSTALLLEVEL_DEFAULT,
                    INSTALLSTATE_ABSENT,
                    line.as_ptr(),
                )
            }
        };
        MsiSetExternalUIRecord(None, 0, std::ptr::null(), None);
        code
    };
    let (_, outcome) = listener.heard.into_inner().unwrap_or_else(|error| error.into_inner());
    Outcome { code, ..outcome }
}

unsafe extern "system" fn hear(listener: *mut c_void, kind: u32, record: MSIHANDLE) -> i32 {
    // SAFETY: `run` gives us its listener, and takes it back before that goes.
    let Some(listener) = (unsafe { listener.cast_const().cast::<Listener>().as_ref() }) else {
        return LEAVE_IT_TO_WINDOWS;
    };
    let mut heard = listener.heard.lock().unwrap_or_else(|error| error.into_inner());
    let (progress, outcome) = &mut *heard;
    // SAFETY: Asking a record for a field it does not have is allowed.
    let number = |field: u32| unsafe { MsiRecordGetInteger(record, field) };
    match kind >> 24 {
        PROGRESS => progress.told(std::array::from_fn(|field| {
            let number = number(field as u32 + 1);
            // A field that is empty says so with the least number there is.
            if number == i32::MIN { 0 } else { number }
        })),
        ACTION => progress.began(&text_of(record, 1)),
        ACTION_DATA => progress.went_on(),
        ERROR | FATAL => {
            // SAFETY: As above.
            let fields = unsafe { MsiRecordGetFieldCount(record) }.min(12);
            outcome.said.push(Said {
                number: number(1),
                names: (2..=fields).map(|field| text_of(record, field)).collect(),
                text: whole_text(record),
            });
            return LEAVE_IT_TO_WINDOWS;
        }
        FILES_IN_USE | RM_FILES_IN_USE => {
            // SAFETY: As above.
            let fields = unsafe { MsiRecordGetFieldCount(record) }.min(20);
            // Every other field is a name, and the ones between are process numbers.
            outcome.holding = (1..=fields)
                .map(|field| text_of(record, field))
                .filter(|name| !name.is_empty() && name.parse::<u32>().is_err())
                .collect();
            return LEAVE_IT_TO_WINDOWS;
        }
        _ => return LEAVE_IT_TO_WINDOWS,
    }
    let (done, doing) = (progress.done(), progress.doing());
    drop(heard);
    if (listener.went_on)(done, doing) { FINE } else { STOP }
}

fn text_of(record: MSIHANDLE, field: u32) -> String {
    read(|text, length| {
        // SAFETY: `length` is how much room `text` has.
        unsafe { MsiRecordGetStringW(record, field, text, length) }
    })
}

fn whole_text(record: MSIHANDLE) -> String {
    read(|text, length| {
        // SAFETY: As above. Without an installation, only the record's own fields are put in.
        unsafe { MsiFormatRecordW(0, record, text, length) }
    })
}

/// A text of a length only Windows knows: asked for again with more room if the first was too little.
fn read(ask: impl Fn(*mut u16, *mut u32) -> u32) -> String {
    const MORE: u32 = 234;
    let mut length = 512u32;
    for _ in 0..2 {
        let mut text = vec![0u16; length as usize];
        match ask(text.as_mut_ptr(), &mut length) {
            0 => return String::from_utf16_lossy(&text[..(length as usize).min(text.len())]),
            MORE => length = length.saturating_add(1).min(1 << 16),
            _ => break,
        }
    }
    String::new()
}

/// Which product a package is.
fn product_of(package: &Path) -> Option<String> {
    struct Opened(MSIHANDLE);
    impl Drop for Opened {
        fn drop(&mut self) {
            // SAFETY: It is open, and closed once.
            unsafe { MsiCloseHandle(self.0) };
        }
    }
    let (package, query) = (
        wide(package),
        wide("SELECT `Value` FROM `Property` WHERE `Property` = 'ProductCode'"),
    );
    // SAFETY: Both texts end with a zero. "Read only" is the null where the name of another file could be.
    unsafe {
        let mut handle = 0;
        let is_open = |status: u32, handle: MSIHANDLE| (status == 0 && handle != 0).then(|| Opened(handle));
        let database = is_open(
            MsiOpenDatabaseW(package.as_ptr(), std::ptr::null(), &mut handle),
            handle,
        )?;
        let view = is_open(MsiDatabaseOpenViewW(database.0, query.as_ptr(), &mut handle), handle)?;
        if MsiViewExecute(view.0, 0) != 0 {
            return None;
        }
        let record = is_open(MsiViewFetch(view.0, &mut handle), handle)?;
        let product = text_of(record.0, 1);
        (!product.is_empty()).then_some(product)
    }
}
