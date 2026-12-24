/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The first run: a drop of glass over a valley asks for a name, a light and what to bring, becomes the sidebar and
//! then the whole window, shows what the browser can do by letting people do it, and makes way for the browser.
//!
//! [`stage`] draws and plays all of it and knows nothing of the browser, [`view`] puts it in a window, and [`browser`]
//! tells it about the browser and carries out what it asks for. [`sounds`] plays what the stage says is to be heard.

pub mod browser;
pub mod logos;
pub mod sounds;
pub mod stage;
pub mod view;

pub use browser::OnboardingLayer;
pub use view::{Onboarding, try_use_onboarding, use_provide_onboarding};
