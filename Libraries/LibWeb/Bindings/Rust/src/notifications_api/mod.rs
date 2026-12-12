/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The Notifications API, https://notifications.spec.whatwg.org/

pub(crate) mod notification;
pub(crate) mod notification_permission;
// Zendia: The events of a service worker registration's notifications.
pub(crate) mod notification_event;
