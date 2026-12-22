/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the stage is told about the browser it's in, and what it asks of it. The stage knows nothing else of the
//! browser, so what's answered here takes effect in one place: whoever takes the [`Order`]s.

/// Something another browser can bring.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Thing {
    Spaces,
    Bookmarks,
    History,
    Passwords,
    Cookies,
}

impl Thing {
    pub fn icon(self) -> &'static str {
        match self {
            Thing::Spaces => "new-space",
            Thing::Bookmarks => "bookmarked",
            Thing::History => "history",
            Thing::Passwords => "key",
            Thing::Cookies => "cookies",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Thing::Spaces => "Spaces",
            Thing::Bookmarks => "Bookmarks",
            Thing::History => "History",
            Thing::Passwords => "Passwords",
            Thing::Cookies => "Cookies",
        }
    }

    /// Where it turns up once it's here.
    pub fn then(self) -> &'static str {
        match self {
            Thing::Spaces => "spaces are the new dots at the bottom",
            Thing::Bookmarks => "bookmark folders are in the sidebar",
            Thing::History => "history turns up as you type an address",
            Thing::Passwords => "passwords fill in on their sites",
            Thing::Cookies => "sites still know you",
        }
    }
}

/// Another browser found on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub key: String,
    /// Whose mark it shows (`marks::svg`).
    pub mark: String,
    pub name: String,
    pub profiles: Vec<Profile>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub brings: Vec<Thing>,
}

impl Source {
    pub fn brings(&self, profile: usize) -> &[Thing] {
        self.profiles.get(profile).map_or(&[], |profile| &profile.brings)
    }

    /// Firefox and those made from it have a lock of their own, which trying again won't open.
    pub fn locks_itself(&self) -> bool {
        matches!(self.mark.as_str(), "firefox" | "zen")
    }
}

/// How bringing things over went.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moved {
    pub things: Vec<Thing>,
    pub folders: Vec<String>,
    pub spaces: usize,
    /// The passwords are locked away and stayed where they are.
    pub locked: bool,
    /// Nothing could be read at all, and why.
    pub failed: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub accent: [f32; 3],
    pub here: bool,
    /// The command that installs it.
    pub get: String,
}

/// A site that can be caught, by the name of its mark.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub mark: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Who {
    #[default]
    Pip,
    Duo,
    Drop,
}

impl Who {
    pub fn name(self) -> &'static str {
        match self {
            Who::Pip => "Pip",
            Who::Duo => "Duo",
            Who::Drop => "Drop",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Who::Pip => Who::Duo,
            Who::Duo => Who::Drop,
            Who::Drop => Who::Pip,
        }
    }
}

/// The browser's own sidebar, for the one on the stage to be like.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sidebar {
    pub right: bool,
    /// How wide its glass is, px.
    pub wide: f32,
    /// The colours of the window's buttons, which a sidebar on the right has at its top.
    pub buttons: [[f32; 3]; 3],
}

/// The window's buttons, in the order they stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

impl WindowButton {
    pub const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    pub fn name(self) -> &'static str {
        match self {
            Self::Minimize => "Minimize window",
            Self::Maximize => "Maximize or restore window",
            Self::Close => "Close window",
        }
    }
}

/// The browser, as it is when onboarding opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// The hour of the day, for the greeting.
    pub hour: u32,
    /// Whether the system is dark, until the sun says otherwise.
    pub dark: bool,
    /// Whether the user asked for no motion.
    pub still: bool,
    pub sources: Vec<Source>,
    pub agents: Vec<Agent>,
    pub looking: bool,
    pub sites: Vec<Site>,
    pub engines: Vec<String>,
    pub is_default_browser: bool,
    pub sidebar: Sidebar,
}

/// What was answered. Kept while moving back and forth.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answers {
    pub name: String,
    pub light: usize,
    /// Whether the browser is in use already, so only what's chosen here changes it.
    pub used: bool,
    /// Whether the sun was hung low. Until it's hung, the system says.
    pub dark: Option<bool>,
    pub sites: Vec<usize>,
    pub agent: usize,
    pub engine: usize,
    pub keys: bool,
    pub who: Who,
    /// Whether the last question has been answered.
    pub asked: bool,
}

/// Something for the browser to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    Name(String),
    /// Which of the lights the space takes, and whether by night. Until the sun is hung, the system goes on saying that.
    Light {
        light: usize,
        dark: bool,
        hung: bool,
    },
    /// Bring `things` over; answered with [`Moved`].
    Bring {
        source: String,
        profile: Option<String>,
        things: Vec<Thing>,
    },
    /// Let the user pick a file with this in it; answered with [`Moved`], or not at all.
    PickFile(Thing),
    Sites(Vec<usize>),
    Agent(String),
    LookForAgents,
    Copy(String),
    Keys(bool),
    Who(Who),
    Engine(usize),
    DefaultBrowser,
    Window(WindowButton),
    /// Onboarding makes way: the browser is to be there from now on.
    Reveal,
    Visit(String),
    Done,
}
