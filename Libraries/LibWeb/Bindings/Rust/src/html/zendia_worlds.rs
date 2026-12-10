/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! AD-HOC (cgx-webext): What LibWeb's C++ asks of script for the isolated worlds of browser extensions and of the
//! embedder (Libraries/LibWeb/Internals/ExtensionWorld.cpp, ExtensionBridge.cpp, and WebContent's embedder worlds):
//! the realm of a world, running script in it for its completion value, the wrapper of an object in it, the object
//! behind a wrapper, and calling a callback. Values cross as the raw bits that C++'s JS::Value has too.

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{Gc, Object, Realm, Script, Value, Vm, wrappable_of};

use crate::bindings::CallContext;
use crate::bindings::callback::CallbackFunction;
use crate::bindings::conversions::ToJs;
use crate::bindings::cpp_cell::{LentCppCell, cpp_class};
use crate::bindings::environment_settings_object::settings_object_of_realm;
use crate::bindings::wrapper::wrap_wrappable_in_realm;
use crate::html::environments::{
    realm_execution_context, realm_execution_context_of_cell, realm_execution_context_of_raw_settings_object,
};

/// The realm of the world whose RealmExecutionContext cell C++ passes.
///
/// # Safety
///
/// `execution_context` must be a live RealmExecutionContext cell.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_realm_of_world(execution_context: NonNull<c_void>) -> NonNull<c_void> {
    // SAFETY: Guaranteed by the caller, and the cell keeps the context and its realm alive.
    let realm = unsafe { realm_execution_context_of_cell(execution_context).as_ref() }
        .realm()
        .expect("a realm execution context has a realm");
    realm.as_non_null().cast()
}

/// Runs the source as a classic script in the world, and writes its completion value to `result`. Returns false if
/// it did not parse or threw, and then writes the error's value.
///
/// # Safety
///
/// `execution_context` must be a live RealmExecutionContext cell, and `source` point at `length` code units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_evaluate_in_world(
    execution_context: NonNull<c_void>,
    source: *const u16,
    length: usize,
    result: &mut u64,
) -> bool {
    // SAFETY: Guaranteed by the caller.
    let context = unsafe { realm_execution_context_of_cell(execution_context) };
    // SAFETY: Guaranteed by the caller.
    unsafe { evaluate_in_context(context, source, length, result) }
}

/// The realm of a settings object, which is that of the main world.
///
/// # Safety
///
/// `settings_object` must be a live HTML::EnvironmentSettingsObject.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_realm_of_settings_object(settings_object: NonNull<c_void>) -> NonNull<c_void> {
    // SAFETY: Guaranteed by the caller.
    let context = unsafe { realm_execution_context_of_raw_settings_object(settings_object.as_ptr()) };
    // SAFETY: The settings object keeps its realm execution context alive.
    let realm = unsafe { context.as_ref() }
        .realm()
        .expect("a realm execution context has a realm");
    realm.as_non_null().cast()
}

/// web_zendia_evaluate_in_world(), in the realm of a settings object.
///
/// # Safety
///
/// `settings_object` must be a live HTML::EnvironmentSettingsObject, and `source` point at `length` code units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_evaluate_in_settings_object_realm(
    settings_object: NonNull<c_void>,
    source: *const u16,
    length: usize,
    result: &mut u64,
) -> bool {
    // SAFETY: Guaranteed by the caller.
    let context = unsafe { realm_execution_context_of_raw_settings_object(settings_object.as_ptr()) };
    // SAFETY: Guaranteed by the caller.
    unsafe { evaluate_in_context(context, source, length, result) }
}

/// The wrapper in the realm of the C++ object (a Bindings::Wrappable), as a value.
///
/// # Safety
///
/// `realm` must be a live realm of LibWeb, and `wrappable` a live Bindings::Wrappable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_wrap_in_realm(realm: NonNull<c_void>, wrappable: NonNull<c_void>) -> u64 {
    let vm = Vm::of_this_thread();
    // SAFETY: Guaranteed by the caller.
    let realm = unsafe { Gc::<Realm>::from_non_null(realm.cast()) };
    // SAFETY: Guaranteed by the caller.
    let wrapper = unsafe { wrap_wrappable_in_realm(vm, realm, wrappable) };
    Value::from_object(wrapper).to_raw()
}

/// The C++ object (a Bindings::Wrappable) of a wrapper, or null if the value is no wrapper of one.
///
/// # Safety
///
/// `value` must be the bits of a live value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_wrappable_of(value: u64) -> *mut c_void {
    // SAFETY: Guaranteed by the caller.
    let value = unsafe { Value::from_raw(value) };
    if !value.is_object() {
        return core::ptr::null_mut();
    }
    let object: Gc<Object> = value.as_object();
    wrappable_of(&object).map_or(core::ptr::null_mut(), |wrappable| wrappable.as_ptr())
}

/// Invokes the callback with one string argument, reporting what it throws.
///
/// # Safety
///
/// `message` must point at `length` code units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_invoke_callback_with_string(
    callback: &LentCppCell<cpp_class::CallbackType>,
    message: *const u16,
    length: usize,
) {
    let vm = Vm::of_this_thread();
    let callback = CallbackFunction::from_lent(callback);
    let cx = CallContext::new(vm, callback.callback_realm());
    // SAFETY: Guaranteed by the caller.
    let message = Utf16String::from_utf16(unsafe { core::slice::from_raw_parts(message, length) });
    let Ok(argument) = message.to_js(&cx) else {
        return;
    };
    callback.invoke_and_report(vm, Value::UNDEFINED, &[argument][..]);
}

/// Runs the source as a classic script in the realm of the execution context.
///
/// # Safety
///
/// The context must be live, and `source` point at `length` code units.
unsafe fn evaluate_in_context(
    context: NonNull<libjs_rust::api::ExecutionContext>,
    source: *const u16,
    length: usize,
    result: &mut u64,
) -> bool {
    let vm = Vm::of_this_thread();
    // SAFETY: Guaranteed by the caller.
    let source = Utf16String::from_utf16(unsafe { core::slice::from_raw_parts(source, length) });
    // SAFETY: The cell keeps the context and its realm alive.
    let realm = unsafe { context.as_ref() }
        .realm()
        .expect("a realm execution context has a realm");
    let script = match Script::parse(vm, &source, realm) {
        Ok(script) => script,
        Err(_) => {
            *result = Value::UNDEFINED.to_raw();
            return false;
        }
    };
    // NB: The embedder runs this from outside any script, so the stack may be empty. The entry execution context is
    //     the realm execution context of a settings object, which a world's realm is not, so the principal realm's goes
    //     under it, as when the page's script calls into the world.
    let entry = realm_execution_context(&settings_object_of_realm(vm, realm));
    let pushes_entry = entry != context;
    if pushes_entry {
        vm.push_execution_context(entry);
    }
    vm.push_execution_context(context);
    let completion = vm.run_script(script, None);
    assert_eq!(vm.pop_execution_context(), context);
    if pushes_entry {
        assert_eq!(vm.pop_execution_context(), entry);
    }
    match completion {
        Ok(value) => {
            *result = value.to_raw();
            true
        }
        Err(throw) => {
            *result = throw.value().to_raw();
            false
        }
    }
}
