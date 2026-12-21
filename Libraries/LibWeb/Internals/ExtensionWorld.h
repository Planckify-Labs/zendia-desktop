/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/String.h>
#include <LibGC/Ptr.h>
#include <LibJS/Heap/Cell.h>
#include <LibJS/Runtime/Completion.h>
#include <LibJS/Runtime/Value.h>
#include <LibWeb/Export.h>
#include <LibWeb/Forward.h>

namespace Web::Internals {

// AD-HOC (cgx-webext): The isolated world of one browser extension in one document, which is where the extension's
//                      content scripts run (Chrome's model: one world per document and extension).
//
// It has the document's DOM and its own JavaScript: a realm of its own whose global object is another wrapper of the
// document's Window, a WindowProxy of its own, a WrapperWorld of type Extension (so DOM objects have their own wrappers
// with their own prototypes and expandos), and an environment settings object of its own, which is the page's in every
// respect but its realm and its module map. The page's script cannot reach any of it, and a built-in that the page
// replaced is not replaced here.
class WEB_API ExtensionWorld final : public JS::Cell {
    GC_CELL(ExtensionWorld, JS::Cell);
    GC_DECLARE_ALLOCATOR(ExtensionWorld);

public:
    // `window` must belong to a document that has a browsing context.
    static GC::Ref<ExtensionWorld> create(HTML::Window& window, String extension_id);
    virtual ~ExtensionWorld() override;

    // Whether the realm belongs to an extension world, which the page's CSP and Trusted Types policy do not govern.
    static bool is_extension_realm(JS::Realm const&);
    // The extension world a realm belongs to, if it is one's.
    static GC::Ptr<ExtensionWorld> from_realm(JS::Realm const&);

    String const& extension_id() const { return m_extension_id; }
    HTML::Window& window() const { return m_window; }
    JS::Realm& realm() const;
    // The window's settings object, which the realm of a world other than the main one has too.
    HTML::EnvironmentSettingsObject& settings() const;
    // The RealmExecutionContext cell of the world's realm, which a script that runs in the world names as its world
    // realm (HTML::ClassicScript::create()).
    GC::Ref<GC::Cell> world_realm() const { return m_execution_context; }
    // Runs the source as a classic script in the world, for its completion value.
    JS::ThrowCompletionOr<JS::Value> evaluate(Utf16View source) const;
    // The wrapper of the object in the world.
    JS::Value wrap(Bindings::Wrappable&) const;
    // The object behind a wrapper, in any world.
    static GC::Ptr<Bindings::Wrappable> wrappable_of(JS::Value);

    // The same, for the main world of a settings object: its realm, running script in it, and the wrapper there.
    static JS::Realm& main_realm_of(HTML::EnvironmentSettingsObject&);
    static JS::ThrowCompletionOr<JS::Value> evaluate_in_main_world(HTML::EnvironmentSettingsObject&, Utf16View source);
    static JS::Value wrap_in_realm(JS::Realm&, Bindings::Wrappable&);
    // Invokes a callback with one string argument, reporting what it throws.
    static void invoke_with_string(WebIDL::CallbackType&, Utf16View);
    // Helpers bridging to LibJS Rust for extension & embedder worlds.
    static JS::Value make_string(Utf16View);
    static bool is_function(JS::Value);
    static JS::ThrowCompletionOr<JS::Value> call(JS::Value function, JS::Value this_value, ReadonlySpan<JS::Value> arguments = {});
    static void delete_property(JS::Object&, Utf16View key);
    enum class PromiseState : u8 {
        Pending = 0,
        Fulfilled = 1,
        Rejected = 2,
    };
    static Optional<PromiseState> inspect_promise(JS::Value, JS::Value& result_out);
    static void perform_promise_then(JS::Value promise, JS::Value on_fulfilled, JS::Value on_rejected);
    Bindings::WrapperWorld& wrapper_world() const { return m_wrapper_world; }
    // The WindowProxy that is this world's `window`.
    JS::Object& window_proxy_object() const;

    // Firefox extensions' content scripts have `cloneInto`, `exportFunction`, `createObjectIn` and `wrappedJSObject`, which
    // are how they pass objects and functions to the page. Defines them in this world.
    void install_firefox_helpers();

    // Releases what the world keeps alive in the document's objects. After this, wrappers made in the world are not
    // cached or preserved. The document calls it when it is destroyed.
    void detach();
    bool is_detached() const;

    virtual void visit_edges(Cell::Visitor&) override;

private:
    ExtensionWorld(HTML::Window&, String extension_id, Bindings::WrapperWorld&, GC::Ref<GC::Cell> execution_context);

    String m_extension_id;
    GC::Ref<HTML::Window> m_window;
    GC::Ref<Bindings::WrapperWorld> m_wrapper_world;
    GC::Ref<GC::Cell> m_execution_context;
    bool m_detached { false };
};

}
