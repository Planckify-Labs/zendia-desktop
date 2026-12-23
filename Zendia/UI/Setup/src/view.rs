/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Puts the tile ([`crate::play`]) in a window that is nothing but it: the window is clear, and what shows of it is
//! glass over a picture of the desktop.
//!
//! One task a window moves everything, once a frame for as long as something moves. At rest it asks for no frames. When
//! the tile grows into Zendia's window, a second, larger window takes over: resizing the first would show.

use crate::draw::{Ground, MARGIN, behind, plain, window_for};
use crate::facts::{Looks, News, Order};
use crate::play::{Act, Key as StageKey, Play, Role, Taskbar};
use crate::scene::Landing;
use async_channel::{Receiver, Sender};
use freya::engine::prelude::Canvas;
use freya::prelude::*;
use freya::winit::dpi::{LogicalSize, PhysicalPosition};
use freya::winit::window::{Window, WindowLevel};
use freya_winit::WinitPlatformExt;
use freya_winit::backdrop::WindowBackdrop;
use skia_safe::Image;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use zendia::ui::liquid_glass::glass::Visual;
use zendia::ui::onboarding::stage::open::first_look;

/// A box on the screen, in its px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A picture of the desktop, taken before the window covered some of it.
#[derive(Clone)]
pub struct Desktop {
    pub image: Image,
    /// What of the screen it shows.
    pub area: Area,
    /// Whether the window has to draw it too, for there is no real desktop under it.
    pub shown: bool,
}

/// Whoever the stage is on: Windows, or a pretence of it.
pub trait Host {
    /// Where the screen has room, and how many of its px are one of ours.
    fn room(&self) -> Option<(Area, f32)>;
    /// `dark` is what the window system says of its apps.
    fn looks(&self, dark: bool) -> Looks;
    /// Takes the desktop's picture, while no window of ours is on it.
    fn desktop(&self) -> Option<Desktop>;
    /// Where the window's contents begin on the screen.
    fn origin(&self) -> Option<(f32, f32)>;
    /// The window is there, but not shown yet.
    fn meet(&self, window: &Window);
    /// Carries out what is asked for. How it went comes back as [`News`].
    fn carry_out(&self, order: Order);
    /// Where Zendia's window will be, on the screen.
    fn landing(&self) -> Option<Area>;
    fn taskbar(&self, taskbar: Taskbar);
    /// Whether the window is still being dragged.
    fn drags(&self) -> bool;
    /// No window could be shown.
    fn no_window(&self) {}
}

/// What the windows of one setup share.
pub struct Stage {
    pub play: RefCell<Play>,
    host: Rc<dyn Host>,
    heard: Receiver<News>,
    wake: Sender<News>,
    desktop: RefCell<Option<Desktop>>,
    /// How much smaller than it should be it is, on a screen that is too low for it.
    zoom: f32,
}

/// Where the tile is in one window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    size: (f32, f32),
    middle: (f32, f32),
}

type BehindKey = ((i32, i32), (i32, i32), bool);

/// What is behind the window, for as long as it stays where it is.
#[derive(Default)]
struct Behind {
    /// Where the window was, how large, and whether it was dark.
    key: Option<BehindKey>,
    image: Option<Image>,
}

/// The second window: where it is, and where Zendia's will be.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Larger {
    /// The tile's middle on the screen.
    middle: (f32, f32),
    landing: Area,
    first_run: bool,
    smaller: u64,
}

/// Shows the stage until it is done. Returns once its windows are gone.
pub fn show(play: Play, host: Rc<dyn Host>, wake: Sender<News>, heard: Receiver<News>) {
    let (wide, tall) = window_for(play.tallest());
    let desktop = host.desktop();
    let shown = desktop.as_ref().is_some_and(|desktop| desktop.shown);
    let room = host.room();
    let zoom = match room {
        Some((area, scale)) if !shown => ((area.h / scale) / (tall - 2.0 * MARGIN + 16.0)).clamp(0.5, 1.0),
        _ => 1.0,
    };
    let size = match &desktop {
        Some(desktop) if shown => (desktop.area.w, desktop.area.h),
        _ => ((wide * zoom).ceil(), (tall * zoom).ceil()),
    };
    let stage = Rc::new(Stage {
        play: RefCell::new(play),
        host: Rc::clone(&host),
        heard,
        wake,
        desktop: RefCell::new(desktop),
        zoom,
    });
    let place = room.filter(|_| !shown).map(|(area, scale)| {
        (
            area.x + (area.w - size.0 * scale) / 2.0,
            area.y + (area.h - size.1 * scale) / 2.0,
        )
    });
    let window = window(&stage, size, place, None);
    let fallback = Rc::clone(&host);
    launch(
        zendia::ui::liquid_glass::with_glass_fonts(LaunchConfig::new())
            .with_window(window)
            .with_panic_handler(move |error| {
                // The launcher then shows the package's own wizard.
                eprintln!("zendia-setup: {error}");
                fallback.no_window();
                std::process::exit(101);
            }),
    );
}

fn window(stage: &Rc<Stage>, size: (f32, f32), place: Option<(f32, f32)>, larger: Option<Larger>) -> WindowConfig {
    let app = StageApp {
        stage: Rc::clone(stage),
        larger,
    };
    let host = Rc::clone(&stage.host);
    let closing = Rc::clone(stage);
    let position = place.map(|(x, y)| PhysicalPosition::new(x.round() as i32, y.round() as i32));
    zendia::ui::identity::window_config(app)
        .with_title("Zendia Setup")
        .with_size(f64::from(size.0), f64::from(size.1))
        .with_decorations(false)
        .with_resizable(false)
        .with_transparency(true)
        // The glass is drawn from a picture of the desktop. Windows' own blur would fill the whole window behind it.
        .with_backdrop(WindowBackdrop::None)
        .with_background(Color::TRANSPARENT)
        .with_window_attributes(move |attributes, _| {
            let attributes = match position {
                Some(position) => attributes.with_position(position),
                None => attributes,
            };
            match larger {
                Some(_) => attributes.with_window_level(WindowLevel::AlwaysOnTop),
                None => attributes,
            }
        })
        .with_window_handle(move |window| {
            // On another screen it may have been given another size, and so another place.
            if let Some(position) = position {
                let _ = window.request_inner_size(LogicalSize::new(size.0, size.1));
                window.set_outer_position(position);
            }
            host.meet(window);
        })
        .with_on_close(move |_, _| {
            closing.play.borrow_mut().leave();
            let _ = closing.wake.try_send(News::Due);
            CloseDecision::KeepOpen
        })
}

struct StageApp {
    stage: Rc<Stage>,
    larger: Option<Larger>,
}

/// What is told to people who don't see it.
#[derive(Clone, PartialEq)]
struct Told {
    act: Act,
    id: AccessibilityId,
    label: String,
    role: Role,
    area: (f32, f32, f32, f32),
}

/// One window's own.
struct Pane {
    stage: Rc<Stage>,
    place: Cell<Place>,
    behind: RefCell<Behind>,
    running: Cell<bool>,
    last: Cell<Instant>,
    /// Counts the rests, so nothing is woken by what was due before the last one.
    rests: Cell<u64>,
    dragged: Cell<bool>,
    root: AccessibilityId,
    ids: RefCell<BTreeMap<Act, AccessibilityId>>,
}

#[derive(Clone, Copy)]
struct Shown {
    pane: State<Rc<Pane>>,
    told: State<Vec<Told>>,
    says: State<String>,
    cursor: State<CursorIcon>,
}

/// Frames that have to pass without anything moving before the stage rests: what a frame begins to move, only the next
/// one sees.
const QUIET: u32 = 3;

impl Pane {
    fn scale(&self) -> f32 {
        self.stage.zoom
    }

    /// From the window's px to the tile's.
    fn within(&self, x: f32, y: f32) -> (f32, f32) {
        let (middle, zoom) = (self.place.get().middle, self.scale());
        ((x - middle.0) / zoom, (y - middle.1) / zoom)
    }

    fn paint(&self, canvas: &Canvas, dpr: f32) {
        let place = self.place.get();
        let play = self.stage.play.borrow();
        let dark = play.looks().dark;
        let size = ((place.size.0 * dpr).round() as i32, (place.size.1 * dpr).round() as i32);
        let desktop = self.stage.desktop.borrow();
        let origin = self.stage.host.origin().unwrap_or_default();
        let key = ((origin.0 as i32, origin.1 as i32), size, dark);
        let mut under = self.behind.borrow_mut();
        if under.key != Some(key) || under.image.is_none() {
            under.key = Some(key);
            under.image = match &*desktop {
                Some(desktop) => {
                    let share = desktop.image.width() as f32 / desktop.area.w.max(1.0);
                    let share = if desktop.shown { share / dpr } else { share };
                    let at = (origin.0 - desktop.area.x, origin.1 - desktop.area.y);
                    behind(canvas, &desktop.image, at, share, size)
                }
                None => plain(canvas, dark, size),
            };
        }
        let Some(image) = &under.image else {
            return;
        };
        if desktop.as_ref().is_some_and(|desktop| desktop.shown) {
            canvas.draw_image(image, (0.0, 0.0), None);
        }
        let zoom = self.scale();
        let ground = Ground {
            under: image,
            real: desktop.is_some(),
            size: (place.size.0 / zoom, place.size.1 / zoom),
            middle: (place.middle.0 / zoom, place.middle.1 / zoom),
            dpr: dpr * zoom,
        };
        play.paint(canvas, &ground);
    }
}

impl Shown {
    fn pane(&self) -> Rc<Pane> {
        self.pane.peek().clone()
    }

    /// Does something to the stage, which then moves for as long as it takes. `change` says whether it did anything.
    fn with(self, change: impl FnOnce(&mut Play) -> bool) {
        let pane = self.pane();
        let mut play = pane.stage.play.borrow_mut();
        // While it rests, so does its clock, and what's begun now has to begin now.
        let mut moves = !pane.running.get() && play.advance(pane.last.replace(Instant::now()).elapsed().as_secs_f32());
        moves |= change(&mut play);
        self.point(&play);
        if moves {
            let _ = pane.stage.wake.try_send(News::Due);
        }
    }

    fn point(mut self, play: &Play) {
        self.cursor.set_if_modified(match play.hovered() {
            Some(Act::Disc) if play.carrying() => CursorIcon::Grabbing,
            Some(Act::Disc) if !play.disc_acts() => CursorIcon::Grab,
            Some(_) => CursorIcon::Pointer,
            None => CursorIcon::default(),
        });
    }

    async fn run(self, ticker: RenderingTicker, window: PlatformWindow, larger: Option<Larger>) {
        let pane = self.pane();
        let stage = Rc::clone(&pane.stage);
        if let Some(larger) = larger {
            self.take_over(&ticker, &window, larger).await;
        }
        loop {
            pane.running.set(true);
            let mut quiet = 0;
            window.send(UserEvent::RequestRedraw);
            while quiet < QUIET {
                ticker.tick().await;
                while let Ok(news) = stage.heard.try_recv() {
                    stage.play.borrow_mut().hear(news);
                }
                let moving = self.frame() | self.follows_drag();
                quiet = if moving { 0 } else { quiet + 1 };
                window.send(UserEvent::RequestRedraw);
                let grows = stage.play.borrow_mut().grows();
                if let Some(first_run) = grows
                    && self.grow(window.id, first_run).await
                {
                    // The larger window goes on from here.
                    return;
                }
            }
            self.publish();
            pane.running.set(false);
            pane.rests.set(pane.rests.get() + 1);
            let due = stage.play.borrow().wakes_in();
            if let Some(due) = due {
                let (rest, waker, watched) = (pane.rests.get(), stage.wake.clone(), Rc::clone(&pane));
                spawn(async move {
                    timer(Duration::from_secs_f32(due.min(3600.0))).await;
                    if watched.rests.get() == rest {
                        let _ = waker.try_send(News::Due);
                    }
                });
            }
            let Ok(news) = stage.heard.recv().await else {
                return;
            };
            stage.play.borrow_mut().hear(news);
        }
    }

    /// One frame. Returns whether anything moved.
    fn frame(self) -> bool {
        let pane = self.pane();
        let stage = &pane.stage;
        let (moving, orders, taskbar) = {
            let mut play = stage.play.borrow_mut();
            let moving = play.advance(pane.last.replace(Instant::now()).elapsed().as_secs_f32());
            self.point(&play);
            (moving, play.take_orders(), play.taskbar())
        };
        stage.host.taskbar(taskbar);
        for order in orders {
            let leaves = matches!(order, Order::Close | Order::OpenInstalled);
            stage.host.carry_out(order);
            if leaves {
                Platform::get().exit();
            }
        }
        moving
    }

    fn follows_drag(self) -> bool {
        let pane = self.pane();
        if !pane.dragged.get() {
            return false;
        }
        let still_held = pane.stage.host.drags();
        pane.dragged.set(still_held);
        true
    }

    /// Goes to be Zendia's window. Returns whether another window does that from now on.
    async fn grow(self, id: u64, first_run: bool) -> bool {
        let pane = self.pane();
        let stage = Rc::clone(&pane.stage);
        let shown = stage.desktop.borrow().as_ref().is_some_and(|desktop| desktop.shown);
        let dpr = scale_factor();
        let origin = stage.host.origin().unwrap_or_default();
        let place = pane.place.get();
        let middle = (origin.0 + place.middle.0 * dpr, origin.1 + place.middle.1 * dpr);
        let Some(landing) = stage.host.landing() else {
            stage.play.borrow_mut().land(None);
            return false;
        };
        let larger = Larger {
            middle,
            landing,
            first_run,
            smaller: id,
        };
        if shown {
            stage.play.borrow_mut().land(Some(self.landing_of(&larger, dpr)));
            return false;
        }
        // As large as the tile now and Zendia's window later, and the shadows of both.
        let around = MARGIN * dpr;
        let (wide, tall) = (place.size.0 * dpr / 2.0, place.size.1 * dpr / 2.0);
        let left = (landing.x - around).min(middle.0 - wide);
        let top = (landing.y - around).min(middle.1 - tall);
        let right = (landing.x + landing.w + around).max(middle.0 + wide);
        let bottom = (landing.y + landing.h + around).max(middle.1 + tall);
        let size = (((right - left) / dpr).ceil(), ((bottom - top) / dpr).ceil());
        Platform::get()
            .launch_window(window(&stage, size, Some((left, top)), Some(larger)))
            .await;
        true
    }

    fn landing_of(self, larger: &Larger, dpr: f32) -> Landing {
        let scale = dpr * self.pane().scale();
        let Area { x, y, w, h } = larger.landing;
        let (w, h) = (w / scale, h / scale);
        let (x, y) = (
            (x - larger.middle.0) / scale + w / 2.0,
            (y - larger.middle.1) / scale + h / 2.0,
        );
        let sun_and_drop = larger
            .first_run
            .then(|| first_look(w, h).map(|(cx, cy, r)| (x - w / 2.0 + cx, y - h / 2.0 + cy, r)));
        Landing {
            x,
            y,
            w,
            h,
            sun_and_drop,
        }
    }

    /// The larger window goes on where the smaller one was, once it shows the very same.
    async fn take_over(self, ticker: &RenderingTicker, window: &PlatformWindow, larger: Larger) {
        let pane = self.pane();
        for _ in 0..3 {
            window.send(UserEvent::RequestRedraw);
            ticker.tick().await;
        }
        Platform::get().close_window(larger.smaller.into());
        pane.last.set(Instant::now());
        let landing = self.landing_of(&larger, scale_factor());
        pane.stage.play.borrow_mut().land(Some(landing));
    }

    /// Tells the window what's on the stage, for people who don't see it.
    fn publish(mut self) {
        let pane = self.pane();
        let play = pane.stage.play.borrow();
        let (middle, zoom) = (pane.place.get().middle, pane.scale());
        let id_of = |act: Act| {
            *pane
                .ids
                .borrow_mut()
                .entry(act)
                .or_insert_with(AccessibilityId::new_unique)
        };
        let told: Vec<Told> = play
            .hits
            .borrow()
            .iter()
            .map(|hit| Told {
                act: hit.act,
                id: id_of(hit.act),
                label: hit.label.clone(),
                role: hit.role,
                area: (
                    middle.0 + hit.left * zoom,
                    middle.1 + hit.top * zoom,
                    hit.width * zoom,
                    hit.height * zoom,
                ),
            })
            .collect();
        let focus = play
            .focus
            .filter(|focus| told.iter().any(|told| told.act == *focus))
            .map_or(pane.root, id_of);
        self.told.set_if_modified(told);
        self.says.set_if_modified(play.says());
        if *Platform::get().current_window().focused_accessibility_id.peek() != focus {
            focus.request_focus();
        }
    }
}

fn scale_factor() -> f32 {
    (*Platform::get().current_window().scale_factor.peek()).max(0.1) as f32
}

fn role_of(role: Role) -> AccessibilityRole {
    match role {
        Role::Button | Role::Opener(_) => AccessibilityRole::Button,
        Role::Toggle(_) => AccessibilityRole::CheckBox,
        Role::Link => AccessibilityRole::Link,
    }
}

fn stage_key(event: &KeyboardEventData) -> Option<StageKey> {
    match &event.key {
        Key::Named(NamedKey::Enter) => Some(StageKey::Enter),
        Key::Named(NamedKey::Escape) => Some(StageKey::Escape),
        Key::Named(NamedKey::Tab) => Some(StageKey::Tab {
            back: event.modifiers.contains(Modifiers::SHIFT),
        }),
        Key::Character(text) if text == " " => Some(StageKey::Space),
        _ => None,
    }
}

impl App for StageApp {
    fn render(&self) -> impl IntoElement {
        let window = Platform::get().current_window();
        let size = *window.root_size.read();
        let size = (size.width, size.height);
        let dpr = (*window.scale_factor.read()).max(0.1) as f32;
        let larger = self.larger;
        let stage = Rc::clone(&self.stage);
        let shown = Shown {
            pane: use_state(|| {
                Rc::new(Pane {
                    stage,
                    place: Cell::new(Place {
                        size,
                        middle: (size.0 / 2.0, size.1 / 2.0),
                    }),
                    behind: RefCell::default(),
                    running: Cell::new(false),
                    last: Cell::new(Instant::now()),
                    rests: Cell::new(0),
                    dragged: Cell::new(false),
                    root: AccessibilityId::new_unique(),
                    ids: RefCell::default(),
                })
            }),
            told: use_state(Vec::new),
            says: use_state(String::new),
            cursor: use_state(CursorIcon::default),
        };
        let pane = shown.pane();
        // The tile's middle stays where it is on the screen, whichever window it is in.
        let middle = match larger {
            Some(larger) => {
                let origin = self.stage.host.origin().unwrap_or_default();
                ((larger.middle.0 - origin.0) / dpr, (larger.middle.1 - origin.1) / dpr)
            }
            None => (size.0 / 2.0, size.1 / 2.0),
        };
        pane.place.set(Place { size, middle });

        let looks = {
            let dark = *window.preferred_theme.read() == PreferredTheme::Dark;
            // What the desktop is set to is asked again whenever somebody comes back from changing it.
            let _ = window.is_app_focused.read();
            self.stage.host.looks(dark)
        };
        shown.with(|play| play.look(looks));

        use_hook(move || {
            // Read where frames come from here, not in the task: there the window may not be known.
            let ticker = RenderingTicker::get();
            let window = Platform::get().current_window();
            spawn(shown.run(ticker, window, larger));
            shown.pane().root.request_focus();
        });

        let callback = use_hook(|| {
            let pane = Rc::clone(&pane);
            RenderCallback::new(move |ctx| {
                let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                    return;
                };
                let place = Visual::of(canvas, ctx.size.width, ctx.size.height, ctx.scale_factor).device;
                let restore = canvas.save();
                canvas.reset_matrix();
                canvas.translate((place.left, place.top));
                pane.paint(canvas, ctx.scale_factor as f32);
                canvas.restore_to_count(restore);
            })
        });

        let at = move |event: &Event<PointerEventData>| {
            let location = event.global_location();
            shown.pane().within(location.x as f32, location.y as f32)
        };
        let told = shown.told.read().clone();
        let told = told.into_iter().map(|told| {
            let (left, top, width, height) = told.area;
            let (act, role) = (told.act, told.role);
            rect()
                .key(told.id)
                .position(Position::new_absolute().left(left).top(top))
                .width(Size::px(width))
                .height(Size::px(height))
                .interactive(Interactive::No)
                .a11y_id(told.id)
                .a11y_focusable(true)
                .a11y_role(role_of(role))
                .a11y_alt(told.label)
                .a11y_builder(move |node| {
                    node.add_action(AccessibilityAction::Click);
                    match role {
                        Role::Toggle(on) => node.set_toggled(on.into()),
                        Role::Opener(open) => node.set_expanded(open),
                        _ => {}
                    }
                })
                .on_accessibility_action(move |event: Event<AccessibilityActionEventData>| {
                    if event.action == AccessibilityAction::Click {
                        shown.with(|play| {
                            play.act(act);
                            true
                        });
                    }
                })
                .into_element()
        });

        rect()
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .cursor(*shown.cursor.read())
            .a11y_id(pane.root)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Main)
            .a11y_alt(shown.says.read().clone())
            .on_pointer_down(move |event: Event<PointerEventData>| {
                if event.button().is_some_and(|button| button != MouseButton::Left) {
                    return;
                }
                let (x, y) = at(&event);
                let mut moves_window = false;
                shown.with(|play| {
                    let took = play.pointer_down(x, y);
                    moves_window = !took && play.on_tile(x, y);
                    true
                });
                let pane = shown.pane();
                if moves_window && larger.is_none() && pane.stage.host.origin().is_some() {
                    pane.dragged.set(true);
                    Platform::get().with_window(Platform::window_id(), |window| {
                        freya_winit::backdrop::start_windows_drag_window(window);
                    });
                    let _ = pane.stage.wake.try_send(News::Due);
                }
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let (x, y) = at(&event);
                shown.with(|play| play.pointer_moved(x, y));
            })
            .on_global_pointer_up(move |event: Event<PointerEventData>| {
                let (x, y) = at(&event);
                shown.with(|play| play.pointer_up(x, y));
            })
            .on_pointer_leave(move |_: Event<PointerEventData>| shown.with(Play::pointer_gone))
            .on_global_key_down(move |event: Event<KeyboardEventData>| {
                if let Some(key) = stage_key(&event) {
                    event.stop_propagation();
                    event.prevent_default();
                    shown.with(|play| play.key(key));
                }
            })
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .interactive(Interactive::No)
                    .background(Fill::Callback(callback)),
            )
            .children(told)
    }
}
