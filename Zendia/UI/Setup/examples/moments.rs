/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Draws every moment of the setup to pictures, to look at them without Windows:
//! `cargo run -p zendia-setup --example moments -- <folder> [desktop.png]`.

use skia_safe::{Color, Data, EncodedImageFormat, Image, Point, Rect, SamplingOptions};
use std::path::{Path, PathBuf};
use zendia::ui::onboarding::stage::open::first_look;
use zendia::ui::onboarding::stage::pen::{Pen, hex};
use zendia_setup::draw::{Ground, window_for};
use zendia_setup::facts::{Doing, Facts, Failure, Have, Looks, News, Place, Task, Trouble};
use zendia_setup::play::{Act, Key, Play};
use zendia_setup::scene::Landing;

const GB: u64 = 1 << 30;

fn facts() -> Facts {
    Facts {
        task: Task::Install,
        version: "0.2.0".into(),
        size: 750 << 20,
        needs: 900 << 20,
        have: None,
        place: Place {
            folder: r"C:\Users\Ann\AppData\Local\Programs\Zendia".into(),
            free: 214 * GB,
        },
        elsewhere: None,
        desktop_icon: true,
        damaged: false,
    }
}

fn having(version: &str) -> Facts {
    Facts {
        have: Some(Have {
            version: version.into(),
            running: true,
        }),
        ..facts()
    }
}

type Then = fn(&mut Play);

fn moments() -> Vec<(&'static str, Facts, Then)> {
    vec![
        ("ready", facts(), |_| {}),
        ("options", facts(), |play| play.act(Act::Options)),
        ("keys", facts(), |play| {
            play.act(Act::Options);
            pass(play, 1.0);
            shot_hits(play);
            for _ in 0..4 {
                play.key(Key::Tab { back: false });
            }
        }),
        ("installing", facts(), |play| {
            play.act(Act::Disc);
            play.hear(News::Progress {
                done: 0.42,
                doing: Doing::Copying,
            });
            pass(play, 1.5);
        }),
        ("lifted", facts(), |play| {
            play.act(Act::Disc);
            play.hear(News::Progress {
                done: 0.6,
                doing: Doing::Copying,
            });
            pass(play, 1.5);
            shot_hits(play);
            let (x, y, _) = play.now().disc_at();
            play.pointer_down(x, y);
            play.pointer_moved(x + 60.0, y - 130.0);
        }),
        ("stopping", facts(), |play| {
            play.act(Act::Disc);
            pass(play, 0.3);
            play.act(Act::Close);
        }),
        ("settled", facts(), |play| {
            play.act(Act::Disc);
            play.hear(News::Installed);
            pass(play, 2.6);
        }),
        ("opening", facts(), |play| open(play, true, 0.2)),
        ("open", facts(), |play| open(play, true, 0.68)),
        ("update", having("0.1.1"), |_| {}),
        ("updating-open", having("0.1.1"), |play| open(play, false, 0.3)),
        ("repair", having("0.2.0"), |_| {}),
        ("newer", having("0.3.0"), |_| {}),
        (
            "space",
            Facts {
                place: Place {
                    free: 310 << 20,
                    ..facts().place
                },
                elsewhere: Some(Place {
                    folder: r"D:\Zendia".into(),
                    free: 412 * GB,
                }),
                ..facts()
            },
            |_| {},
        ),
        ("failed", facts(), |play| {
            play.act(Act::Disc);
            play.hear(News::Failed(Failure {
                trouble: Trouble::InUse {
                    app: None,
                    file: Some("zendia.exe".into()),
                },
                code: 1603,
                said: Vec::new(),
            }));
        }),
        (
            "damaged",
            Facts {
                damaged: true,
                ..facts()
            },
            |_| {},
        ),
        (
            "remove",
            Facts {
                task: Task::Remove,
                ..having("0.2.0")
            },
            |_| {},
        ),
        (
            "removing",
            Facts {
                task: Task::Remove,
                ..having("0.2.0")
            },
            |play| {
                play.act(Act::Disc);
                play.hear(News::Progress {
                    done: 0.5,
                    doing: Doing::Removing,
                });
                pass(play, 1.5);
            },
        ),
        (
            "removed",
            Facts {
                task: Task::Remove,
                ..having("0.2.0")
            },
            |play| {
                play.act(Act::Disc);
                play.hear(News::Removed);
            },
        ),
    ]
}

fn open(play: &mut Play, first_run: bool, secs: f32) {
    play.act(Act::Disc);
    play.hear(News::Installed);
    play.hear(News::Opened { first_run });
    pass(play, 6.0);
    assert_eq!(play.grows(), Some(first_run));
    let (w, h) = (1000.0, 680.0);
    let sun_and_drop = first_run.then(|| first_look(w, h).map(|(x, y, r)| (x - w / 2.0, y - h / 2.0, r)));
    play.land(Some(Landing {
        x: 0.0,
        y: 0.0,
        w,
        h,
        sun_and_drop,
    }));
    pass(play, secs);
}

fn pass(play: &mut Play, secs: f32) {
    for _ in 0..(secs * 60.0) as usize {
        play.advance(1.0 / 60.0);
        play.take_orders();
    }
}

/// Draws it once, so it knows where everything is.
fn shot_hits(play: &Play) {
    if let Some(desk) = desktop(None, (4, 4), 1.0) {
        picture(play, &desk, (528.0, 748.0), 1.0);
    }
}

/// A wallpaper with everything glass can be over: dark, light, colours and fine lines.
fn desktop(from: Option<&Path>, size: (i32, i32), dpr: f32) -> Option<Image> {
    let mut surface = skia_safe::surfaces::raster_n32_premul(size)?;
    let (w, h) = (size.0 as f32, size.1 as f32);
    let canvas = surface.canvas();
    let given = from
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| Image::from_encoded(Data::new_copy(&bytes)));
    if let Some(image) = given {
        let scale = (w / image.width() as f32).max(h / image.height() as f32);
        let (wide, tall) = (image.width() as f32 * scale, image.height() as f32 * scale);
        let area = Rect::from_xywh((w - wide) / 2.0, (h - tall) / 2.0, wide, tall);
        canvas.draw_image_rect_with_sampling_options(
            image,
            None,
            area,
            SamplingOptions::default(),
            &skia_safe::Paint::default(),
        );
        return Some(surface.image_snapshot());
    }
    let kept = std::cell::RefCell::default();
    let pen = Pen::new(canvas, dpr, &kept);
    pen.washed(
        Rect::from_wh(w, h),
        0.0,
        (0.0, 0.0),
        (w, h),
        &[hex(0x0b3a53), hex(0x1f9aa5), hex(0xf1d9a8), hex(0xffffff)],
    );
    let mut line = skia_safe::Paint::default();
    line.set_color(Color::from_argb(150, 10, 20, 40));
    line.set_stroke_width(2.0);
    for step in 0..60 {
        let x = step as f32 * w / 60.0;
        canvas.draw_line(Point::new(x, 0.0), Point::new(x + h * 0.4, h), &line);
    }
    Some(surface.image_snapshot())
}

fn picture(play: &Play, desk: &Image, (w, h): (f32, f32), dpr: f32) -> Option<Image> {
    let mut surface = skia_safe::surfaces::raster_n32_premul(((w * dpr) as i32, (h * dpr) as i32))?;
    let canvas = surface.canvas();
    canvas.draw_image(desk, (0.0, 0.0), None);
    let ground = Ground {
        under: desk,
        real: true,
        size: (w, h),
        middle: (w / 2.0, h / 2.0),
        dpr,
    };
    play.paint(canvas, &ground);
    Some(surface.image_snapshot())
}

fn main() {
    let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
    let folder = arguments.next().expect("a folder to put the pictures in");
    let wallpaper = arguments.next();
    std::fs::create_dir_all(&folder).expect("the folder");
    let dpr = 1.0;
    for dark in [false, true] {
        for (name, facts, then) in moments() {
            let looks = Looks {
                dark,
                ..Looks::default()
            };
            let mut play = Play::new(facts, looks, "Windows 11".into());
            pass(&mut play, 0.1);
            then(&mut play);
            if !name.contains("open") {
                pass(&mut play, 1.2);
            }
            let size = if name.contains("open") {
                (1112.0, 792.0)
            } else {
                window_for(play.tallest())
            };
            let px = ((size.0 * dpr) as i32, (size.1 * dpr) as i32);
            let desk = desktop(wallpaper.as_deref(), px, dpr).expect("a desktop");
            let image = picture(&play, &desk, size, dpr).expect("a picture");
            let bytes = image.encode(None, EncodedImageFormat::PNG, None).expect("a file");
            let path = folder.join(format!("{name}-{}.png", if dark { "dark" } else { "light" }));
            std::fs::write(&path, bytes.as_bytes()).expect("written");
        }
    }
}
