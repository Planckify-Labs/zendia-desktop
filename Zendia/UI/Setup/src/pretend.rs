/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A pretence of Windows, for looking at the setup and trying it on any system. Nothing is installed or removed:
//! `zendia-setup --pretend update --night --desktop wallpaper.png`.

use crate::facts::{Doing, Facts, Failure, Have, Looks, News, Order, Place, Task, Trouble, folder_in};
use crate::play::Taskbar;
use crate::view::{Area, Desktop, Host};
use async_channel::Sender;
use freya::winit::window::Window;
use skia_safe::{Data, Image};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

const GB: u64 = 1 << 30;
/// The desktop it pretends there is.
const SCREEN: (f32, f32) = (1280.0, 800.0);

/// What to pretend: a fresh PC, or one where something is different.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pretence {
    pub what: String,
    /// Forces a side, where the desktop's own is not wanted.
    pub dark: Option<bool>,
    pub still: bool,
    pub solid: bool,
    pub desktop: Option<PathBuf>,
}

impl Pretence {
    pub const ALL: [&'static str; 9] = [
        "install", "update", "again", "newer", "space", "blocked", "damaged", "remove", "slow",
    ];

    pub fn facts(&self) -> Facts {
        let version = env!("CARGO_PKG_VERSION").to_string();
        let have = |version: &str| {
            Some(Have {
                version: version.into(),
                running: true,
            })
        };
        let mut facts = Facts {
            task: Task::Install,
            version: version.clone(),
            size: 380 << 20,
            needs: 760 << 20,
            have: None,
            place: Place {
                folder: r"C:\Users\Ann\AppData\Local\Programs\Zendia".into(),
                free: 214 * GB,
            },
            elsewhere: None,
            desktop_icon: true,
            damaged: self.what == "damaged",
        };
        match self.what.as_str() {
            "update" => facts.have = have("0.0.9"),
            "again" => facts.have = have(&version),
            "newer" => facts.have = have("9.0.0"),
            "remove" => (facts.task, facts.have) = (Task::Remove, have(&version)),
            "space" => {
                facts.place.free = 310 << 20;
                facts.elsewhere = Some(Place {
                    folder: r"D:\Zendia".into(),
                    free: 412 * GB,
                });
            }
            _ => {}
        }
        facts
    }
}

pub struct Pretender {
    pretence: Pretence,
    news: Sender<News>,
    facts: RefCell<Facts>,
    stopped: Arc<AtomicBool>,
}

impl Pretender {
    pub fn new(pretence: Pretence, news: Sender<News>) -> Self {
        Self {
            facts: RefCell::new(pretence.facts()),
            pretence,
            news,
            stopped: Arc::default(),
        }
    }

    fn work(&self, removes: bool) {
        self.stopped.store(false, Ordering::SeqCst);
        let (news, stopped) = (self.news.clone(), Arc::clone(&self.stopped));
        let fails = self.pretence.what == "blocked";
        let pause = if self.pretence.what == "slow" { 200 } else { 35 };
        std::thread::spawn(move || {
            let tell = |told: News| news.send_blocking(told).is_ok();
            for step in 0..=100u32 {
                sleep(Duration::from_millis(u64::from(pause + (step * 37) % 60)));
                if stopped.load(Ordering::SeqCst) {
                    sleep(Duration::from_millis(900));
                    tell(News::Stopped);
                    return;
                }
                if fails && step == 60 {
                    tell(News::Failed(Failure {
                        trouble: Trouble::InUse {
                            app: None,
                            file: Some("zendia.exe".into()),
                        },
                        code: 1603,
                        said: vec!["Error 1306. Another application has exclusive access to zendia.exe.".into()],
                    }));
                    return;
                }
                let doing = match step {
                    _ if removes => Doing::Removing,
                    0..=12 => Doing::Unpacking,
                    13..=88 => Doing::Copying,
                    _ => Doing::Adding,
                };
                if !tell(News::Progress {
                    done: step as f32 / 100.0,
                    doing,
                }) {
                    return;
                }
            }
            tell(if removes { News::Removed } else { News::Installed });
        });
    }

    fn learn(&self, change: impl FnOnce(&mut Facts)) {
        let mut facts = self.facts.borrow_mut();
        change(&mut facts);
        let _ = self.news.try_send(News::Learned(facts.clone()));
    }
}

impl Host for Pretender {
    fn room(&self) -> Option<(Area, f32)> {
        None
    }

    fn looks(&self, dark: bool) -> Looks {
        Looks {
            dark: self.pretence.dark.unwrap_or(dark),
            still: self.pretence.still,
            solid: self.pretence.solid,
            contrast: false,
        }
    }

    fn desktop(&self) -> Option<Desktop> {
        let given = self
            .pretence
            .desktop
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| Image::from_encoded(Data::new_copy(&bytes)));
        Some(Desktop {
            image: given.or_else(sands)?,
            area: Area {
                x: 0.0,
                y: 0.0,
                w: SCREEN.0,
                h: SCREEN.1,
            },
            shown: true,
        })
    }

    fn origin(&self) -> Option<(f32, f32)> {
        None
    }

    fn meet(&self, _: &Window) {}

    fn carry_out(&self, order: Order) {
        println!("{order:?}");
        match order {
            Order::Install { .. } => self.work(false),
            Order::Remove { .. } => self.work(true),
            Order::Stop => self.stopped.store(true, Ordering::SeqCst),
            Order::Open => {
                let (news, first_run) = (self.news.clone(), self.pretence.what != "update");
                std::thread::spawn(move || {
                    sleep(Duration::from_millis(900));
                    let _ = news.send_blocking(News::Opened { first_run });
                });
            }
            Order::PickFolder => self.learn(|facts| {
                facts.place = Place {
                    folder: folder_in(std::path::Path::new(r"D:\Apps")),
                    free: 412 * GB,
                };
            }),
            Order::PutIn(place) => self.learn(|facts| (facts.place, facts.elsewhere) = (place, None)),
            Order::Look => self.learn(|_| {}),
            _ => {}
        }
    }

    fn landing(&self) -> Option<Area> {
        Some(Area {
            x: 120.0,
            y: 60.0,
            w: SCREEN.0 - 240.0,
            h: SCREEN.1 - 120.0,
        })
    }

    fn taskbar(&self, _: Taskbar) {}

    fn drags(&self) -> bool {
        false
    }
}

/// A plain picture of nothing in particular, light at one end and dark at the other.
fn sands() -> Option<Image> {
    use zendia::ui::onboarding::stage::pen::{Pen, hex};
    let mut surface = skia_safe::surfaces::raster_n32_premul((SCREEN.0 as i32, SCREEN.1 as i32))?;
    let kept = RefCell::default();
    let pen = Pen::new(surface.canvas(), 1.0, &kept);
    let whole = skia_safe::Rect::from_wh(SCREEN.0, SCREEN.1);
    let inks = [hex(0x0b3a53), hex(0x1f9aa5), hex(0xf1d9a8), hex(0xffffff)];
    pen.washed(whole, 0.0, (0.0, 0.0), SCREEN, &inks);
    Some(surface.image_snapshot())
}
