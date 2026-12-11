/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! HTTP logins (Basic and Digest): the engine asks for one (`zendia_http_auth_requested`), the core answers from
//! the session's logins or asks in the tab (`http_auth.rs`), and its answer goes back (`zendia_answer_http_auth`).

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use libipc_rust::wire::Utf8String;

impl HubTabAdapter {
    /// A request of the view's page needs an HTTP login (`zendia_http_auth_requested`). The core answers at once
    /// (a login given this session, or none it can give) or asks in the tab.
    pub fn on_http_auth_requested(&self, view_id: u64, answer_id: u64, details_json: &str) {
        let Some(request) =
            zendia_browser_core::http_auth::HttpAuthRequest::from_engine_json(view_id, answer_id, details_json)
        else {
            send_http_auth_answer(view_id, answer_id, &zendia_browser_core::http_auth::engine_answer(None));
            return;
        };
        let tab_id = self.tab_id_for_view(view_id);
        if let Some(answer) = self.core.feed_http_auth(tab_id, request) {
            send_http_auth_answer(view_id, answer_id, &answer);
        }
    }
}

/// Gives the engine its answer to an HTTP login (`TabSource::answer_http_auth`).
pub(super) fn send_http_auth_answer(view_id: u64, answer_id: u64, answer: &str) {
    hub::connection().post_or_log(server::ZendiaAnswerHttpAuth {
        view_id,
        answer_id,
        answer_json: Utf8String::from(answer),
    });
}
