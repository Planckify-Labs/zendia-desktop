/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! AD-HOC (cgx-webext): What LibWeb's C++ asks of script for the isolated worlds of browser extensions and of the
//! embedder (Libraries/LibWeb/Internals/ExtensionWorld.cpp, ExtensionBridge.cpp, and WebContent's embedder worlds):
//! the realm of a world, running script in it for its completion value, the wrapper of an object in it, the object
//! behind a wrapper, and calling a callback. Values cross as the raw bits that C++'s JS::Value has too.

use core::cell::RefCell;
use core::ffi::c_void;
use core::ptr::NonNull;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use ak::{Utf16FlyString, Utf16String, Utf16StringUnits};
use libjs_rust::api::{
    Array, Attribute, ErrorKind, ForeignCellSlot, FunctionObject, Gc, NAMES, NativeFunction, Object, PrimitiveString,
    ProgramType, Promise, PromiseState, PropertyAttributes, PropertyKey, Realm, Script, ThrowCompletionOr, Trace,
    Value, Visitor, Vm, call, length_of_array_like, wrappable_of,
};
use libjs_rust::compile::{CompiledScript, compile_script, parse};
use libjs_rust::source_code::SourceCode;

use crate::bindings::callback::CallbackFunction;
use crate::bindings::conversions::ToJs;
use crate::bindings::cpp_cell::{LentCppCell, cpp_class};
use crate::bindings::environment_settings_object::{is_extension_realm, settings_object_of_realm};
use crate::bindings::world::with_call_context;
use crate::bindings::wrapper::wrap_wrappable_in_realm;
use crate::html::environments::{
    realm_execution_context, realm_execution_context_of_cell, realm_execution_context_of_raw_settings_object,
};
use crate::html::structured_serialize::{structured_deserialize_for_storage, structured_serialize_for_storage};

unsafe extern "C" {
    fn web_zendia_window_proxy_if_window(wrappable: *mut c_void) -> *mut c_void;
}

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

/// A borrowed view of a C++ `AK::Utf16View` crossed as `(latin1, utf16, length)`.
#[derive(Clone, Copy)]
enum RawView<'a> {
    Latin1(&'a [u8]),
    Utf16(&'a [u16]),
}

impl<'a> RawView<'a> {
    /// # Safety
    /// Either `latin1` or `utf16` (whichever is non-null when `length > 0`) must point to `length` valid code units.
    #[inline]
    unsafe fn from_ffi(latin1: *const u8, utf16: *const u16, length: usize) -> Self {
        if length == 0 {
            return Self::Latin1(&[]);
        }
        if !latin1.is_null() {
            Self::Latin1(unsafe { core::slice::from_raw_parts(latin1, length) })
        } else {
            Self::Utf16(unsafe { core::slice::from_raw_parts(utf16, length) })
        }
    }

    #[inline]
    fn len(self) -> usize {
        match self {
            Self::Latin1(s) => s.len(),
            Self::Utf16(s) => s.len(),
        }
    }

    /// Fast sampled + length fingerprint for rejecting non-matching cached scripts in O(1) before full byte comparison.
    #[inline]
    fn quick_hash(self) -> u64 {
        let len = self.len();
        let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (len as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mix = |h: &mut u64, unit: u16| {
            *h ^= u64::from(unit);
            *h = h.wrapping_mul(0x100_0000_01b3);
        };
        let sample = |index: usize| match self {
            Self::Latin1(s) => u16::from(s[index]),
            Self::Utf16(s) => s[index],
        };
        if len > 0 {
            let head = len.min(64);
            for i in 0..head {
                mix(&mut h, sample(i));
            }
            if len > 64 {
                let tail_start = len - 64;
                for i in tail_start..len {
                    mix(&mut h, sample(i));
                }
                let mid = len / 2;
                for i in mid.saturating_sub(16)..(mid + 16).min(len) {
                    mix(&mut h, sample(i));
                }
            }
        }
        h
    }

    #[inline]
    fn equals_string(self, other: &Utf16String) -> bool {
        if self.len() != other.length_in_code_units() {
            return false;
        }
        match (self, other.as_units()) {
            (Self::Latin1(a), Utf16StringUnits::Ascii(b) | Utf16StringUnits::Latin1(b)) => a == b,
            (Self::Utf16(a), Utf16StringUnits::Utf16(b)) => a == b,
            (Self::Latin1(a), Utf16StringUnits::Utf16(b)) => a.iter().zip(b.iter()).all(|(&x, &y)| u16::from(x) == y),
            (Self::Utf16(a), Utf16StringUnits::Ascii(b) | Utf16StringUnits::Latin1(b)) => {
                a.iter().zip(b.iter()).all(|(&x, &y)| x == u16::from(y))
            }
        }
    }

    #[inline]
    fn to_utf16_string(self) -> Utf16String {
        match self {
            Self::Latin1(s) => Utf16String::from_latin1(s),
            Self::Utf16(s) => Utf16String::from_utf16(s),
        }
    }

    #[inline]
    fn to_fly_string(self) -> Utf16FlyString {
        match self {
            Self::Latin1(s) => Utf16FlyString::from_utf16_string(&Utf16String::from_latin1(s)),
            Self::Utf16(s) => Utf16FlyString::from_utf16(s),
        }
    }
}

/// Runs the source as a classic script in the world, and writes its completion value to `result`. Returns false if
/// it did not parse or threw, and then writes the error's value.
///
/// # Safety
///
/// `execution_context` must be a live RealmExecutionContext cell, and `latin1`/`utf16` point at `length` code units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_evaluate_in_world(
    execution_context: NonNull<c_void>,
    latin1: *const u8,
    utf16: *const u16,
    length: usize,
    result: &mut u64,
) -> bool {
    // SAFETY: Guaranteed by the caller.
    let context = unsafe { realm_execution_context_of_cell(execution_context) };
    let source = unsafe { RawView::from_ffi(latin1, utf16, length) };
    // SAFETY: Guaranteed by the caller.
    unsafe { evaluate_in_context(context, source, result) }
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
/// `settings_object` must be a live HTML::EnvironmentSettingsObject, and `latin1`/`utf16` point at `length` code units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_evaluate_in_settings_object_realm(
    settings_object: NonNull<c_void>,
    latin1: *const u8,
    utf16: *const u16,
    length: usize,
    result: &mut u64,
) -> bool {
    // SAFETY: Guaranteed by the caller.
    let context = unsafe { realm_execution_context_of_raw_settings_object(settings_object.as_ptr()) };
    let source = unsafe { RawView::from_ffi(latin1, utf16, length) };
    // SAFETY: Guaranteed by the caller.
    unsafe { evaluate_in_context(context, source, result) }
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
/// `latin1`/`utf16` must point at `length` code units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_invoke_callback_with_string(
    callback: &LentCppCell<cpp_class::CallbackType>,
    latin1: *const u8,
    utf16: *const u16,
    length: usize,
) {
    let vm = Vm::of_this_thread();
    let callback = CallbackFunction::from_lent(callback);
    // SAFETY: Guaranteed by the caller.
    let message = unsafe { RawView::from_ffi(latin1, utf16, length) }.to_utf16_string();
    let Ok(argument) = with_call_context(vm, callback.callback_realm(), |cx| message.to_js(cx)) else {
        return;
    };
    callback.invoke_and_report(vm, Value::UNDEFINED, &[argument][..]);
}

/// The code of a large script the embedder ran, for the next document to run without parsing it again: the browser's own
/// page runtime is over half a megabyte, and every frame of every page runs it.
struct KeptScript {
    quick_hash: u64,
    source: Utf16String,
    source_code: Rc<SourceCode>,
    compiled: CompiledScript,
}

/// Scripts shorter than this, in code units, parse too fast to be worth keeping.
const SHORTEST_KEPT_SCRIPT: usize = 4 * 1024;
const MOST_KEPT_SCRIPTS: usize = 8;

thread_local! {
    /// The most recently run one is first.
    static KEPT_SCRIPTS: RefCell<VecDeque<KeptScript>> = const { RefCell::new(VecDeque::new()) };
}

/// The Script Record of `source` in `realm`, or `None` if it has a syntax error.
fn script_in_realm(vm: &Vm, source: RawView<'_>, realm: Gc<Realm>) -> Option<Gc<Script>> {
    if source.len() < SHORTEST_KEPT_SCRIPT {
        let owned = source.to_utf16_string();
        return Script::parse(vm, &owned, realm).ok();
    }
    let quick_hash = source.quick_hash();
    let kept = KEPT_SCRIPTS.with_borrow_mut(|scripts| {
        let found = scripts
            .iter()
            .position(|script| script.quick_hash == quick_hash && source.equals_string(&script.source))?;
        if found != 0 {
            let script = scripts.remove(found)?;
            scripts.push_front(script);
        }
        Some((share(&scripts[0].compiled), Rc::clone(&scripts[0].source_code)))
    });
    let (compiled, source_code) = match kept {
        Some(kept) => kept,
        None => {
            let owned = source.to_utf16_string();
            let parsed = parse(&owned, ProgramType::Script, 1);
            if parsed.has_errors() {
                return None;
            }
            let compiled = compile_script(parsed);
            let source_code = SourceCode::create(Utf16String::default(), owned.clone());
            KEPT_SCRIPTS.with_borrow_mut(|scripts| {
                scripts.truncate(MOST_KEPT_SCRIPTS - 1);
                scripts.push_front(KeptScript {
                    quick_hash,
                    source: owned,
                    source_code: Rc::clone(&source_code),
                    compiled: share(&compiled),
                });
            });
            (compiled, source_code)
        }
    };
    // NB: Only the code is shared. Creating the script makes the realm its own functions and caches.
    Some(Script::create(
        vm,
        realm,
        compiled,
        source_code,
        "",
        ForeignCellSlot::empty(),
    ))
}

fn share(compiled: &CompiledScript) -> CompiledScript {
    CompiledScript {
        executable: Arc::clone(&compiled.executable),
        declarations: Arc::clone(&compiled.declarations),
    }
}

/// Runs the source as a classic script in the realm of the execution context.
///
/// # Safety
///
/// The context must be live.
unsafe fn evaluate_in_context(
    context: NonNull<libjs_rust::api::ExecutionContext>,
    source: RawView<'_>,
    result: &mut u64,
) -> bool {
    let vm = Vm::of_this_thread();
    // SAFETY: The cell keeps the context and its realm alive.
    let realm = unsafe { context.as_ref() }
        .realm()
        .expect("a realm execution context has a realm");
    let Some(script) = script_in_realm(vm, source, realm) else {
        *result = Value::UNDEFINED.to_raw();
        return false;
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_is_extension_realm(realm: NonNull<c_void>) -> bool {
    let realm = unsafe { Gc::<Realm>::from_non_null(realm.cast()) };
    is_extension_realm(realm)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_global_this_value(realm: NonNull<c_void>) -> NonNull<c_void> {
    let realm = unsafe { Gc::<Realm>::from_non_null(realm.cast()) };
    realm.global_environment().global_this_value().as_non_null().cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_make_string(latin1: *const u8, utf16: *const u16, length: usize) -> u64 {
    let vm = Vm::of_this_thread();
    let string = unsafe { RawView::from_ffi(latin1, utf16, length) }.to_utf16_string();
    Value::from_string(PrimitiveString::create(vm, string)).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_value_is_function(value: u64) -> bool {
    unsafe { Value::from_raw(value) }.is_function()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_call(
    function: u64,
    this_value: u64,
    args: *const u64,
    arg_count: usize,
    result: &mut u64,
) -> bool {
    let vm = Vm::of_this_thread();
    let function = unsafe { Value::from_raw(function) };
    let this_value = unsafe { Value::from_raw(this_value) };
    let arg_values: Vec<Value> = if arg_count == 0 {
        Vec::new()
    } else {
        unsafe { core::slice::from_raw_parts(args, arg_count) }
            .iter()
            .map(|&raw| unsafe { Value::from_raw(raw) })
            .collect()
    };
    match call(vm, function, this_value, &arg_values) {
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_delete_property(
    object: NonNull<c_void>,
    latin1: *const u8,
    utf16: *const u16,
    length: usize,
) -> bool {
    let vm = Vm::of_this_thread();
    let object = unsafe { Gc::<Object>::from_non_null(object.cast()) };
    let fly = unsafe { RawView::from_ffi(latin1, utf16, length) }.to_fly_string();
    let property_key = PropertyKey::from(fly);
    object.internal_delete(vm, &property_key).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_promise_inspect(value: u64, state_out: &mut u8, result_out: &mut u64) -> bool {
    let value = unsafe { Value::from_raw(value) };
    if !value.is_object() {
        return false;
    }
    let Some(promise) = value.as_object().downcast::<Promise>() else {
        return false;
    };
    *state_out = match promise.state() {
        PromiseState::Pending => 0,
        PromiseState::Fulfilled => 1,
        PromiseState::Rejected => 2,
    };
    *result_out = promise.result().to_raw();
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_promise_perform_then(promise_value: u64, on_fulfilled: u64, on_rejected: u64) {
    let vm = Vm::of_this_thread();
    let promise_value = unsafe { Value::from_raw(promise_value) };
    if !promise_value.is_object() {
        return;
    }
    let Some(promise) = promise_value.as_object().downcast::<Promise>() else {
        return;
    };
    let on_fulfilled = unsafe { Value::from_raw(on_fulfilled) };
    let on_rejected = unsafe { Value::from_raw(on_rejected) };
    promise.perform_then(vm, on_fulfilled, on_rejected, None);
}

struct FirefoxWorldCapture {
    world_realm: Gc<Realm>,
    page_window_proxy: Gc<Object>,
}

unsafe impl Trace for FirefoxWorldCapture {
    fn trace(&self, visitor: &mut Visitor) {
        visitor.visit(self.world_realm);
        visitor.visit(self.page_window_proxy);
    }
}

struct ExportedFunctionCapture {
    function: Gc<Object>,
}

unsafe impl Trace for ExportedFunctionCapture {
    fn trace(&self, visitor: &mut Visitor) {
        visitor.visit(self.function);
    }
}

fn is_own_window(capture: &FirefoxWorldCapture, object: Gc<Object>) -> bool {
    object == capture.world_realm.global_object()
        || object == capture.world_realm.global_environment().global_this_value()
}

fn resolve_target_scope(vm: &Vm, capture: &FirefoxWorldCapture, target_scope: Value) -> ThrowCompletionOr<Gc<Object>> {
    if !target_scope.is_object() {
        return vm.throw_completion_with_utf16_message(
            ErrorKind::TypeError,
            Utf16String::from_utf8("Expected an object as the target scope"),
        );
    }
    let object = target_scope.as_object();
    if is_own_window(capture, object) {
        return Ok(capture.page_window_proxy);
    }
    Ok(object)
}

fn option_flag(vm: &Vm, options: Value, name: &str) -> ThrowCompletionOr<bool> {
    if !options.is_object() {
        return Ok(false);
    }
    let key = PropertyKey::from(Utf16FlyString::from_utf8(name));
    Ok(options.as_object().get(vm, &key)?.to_boolean())
}

fn export_function(
    vm: &Vm,
    target_realm: Gc<Realm>,
    function: Gc<Object>,
    name: &Utf16FlyString,
) -> ThrowCompletionOr<Gc<Object>> {
    let length_val = function.get(vm, &NAMES.length)?;
    let length = if length_val.is_number() {
        length_val.as_f64() as i32
    } else {
        0
    };
    let name_key = PropertyKey::from(name.clone());
    let exported = NativeFunction::create(
        vm,
        ExportedFunctionCapture { function },
        |vm, capture| {
            let mut arguments = Vec::with_capacity(vm.argument_count());
            for i in 0..vm.argument_count() {
                arguments.push(vm.argument(i));
            }
            call(vm, Value::from_object(capture.function), vm.this_value(), &arguments)
        },
        length,
        &name_key,
        Some(target_realm),
        None,
        None,
    );
    Ok(exported.upcast())
}

fn clone_into(
    vm: &Vm,
    capture: &FirefoxWorldCapture,
    target: Gc<Realm>,
    value: Value,
    clone_functions: bool,
    seen: &mut HashMap<*const Object, Gc<Object>>,
) -> ThrowCompletionOr<Value> {
    if !value.is_object() {
        return Ok(value);
    }
    let object = value.as_object();
    let ptr = object.as_non_null().as_ptr() as *const Object;
    if let Some(&existing) = seen.get(&ptr) {
        return Ok(Value::from_object(existing));
    }

    if object.is_function() {
        if !clone_functions {
            return vm.throw_completion_with_utf16_message(
                ErrorKind::TypeError,
                Utf16String::from_utf8("Permission denied to pass a function; use the cloneFunctions option"),
            );
        }
        let exported = export_function(vm, target, object, &Utf16FlyString::default())?;
        seen.insert(ptr, exported);
        return Ok(Value::from_object(exported));
    }

    let own_realm = capture.world_realm;
    if value.is_array(vm)? {
        let result = Array::create(vm, target, 0, None)?;
        let result_obj: Gc<Object> = result.upcast();
        seen.insert(ptr, result_obj);
        let length = length_of_array_like(vm, &object)?;
        for i in 0..length {
            let key = PropertyKey::from_value(vm, Value::from_f64(i as f64))?;
            let element = object.get(vm, &key)?;
            let cloned = clone_into(vm, capture, target, element, clone_functions, seen)?;
            result_obj.create_data_property_or_throw(vm, &key, cloned)?;
        }
        return Ok(Value::from_object(result_obj));
    }

    let prototype = object.shape().prototype();
    if prototype.is_none() || prototype == Some(own_realm.intrinsics().object_prototype(vm)) {
        let result = Object::create(vm, target, Some(target.intrinsics().object_prototype(vm)));
        seen.insert(ptr, result);
        let keys = object.internal_own_property_keys(vm)?;
        for index in 0..keys.len() {
            let Some(key_val) = keys.get(index) else {
                continue;
            };
            let property_key = PropertyKey::from_value(vm, key_val)?;
            if property_key.is_symbol() {
                continue;
            }
            let Some(descriptor) = object.internal_get_own_property(vm, &property_key)? else {
                continue;
            };
            if descriptor.enumerable != Some(true) {
                continue;
            }
            let element = object.get(vm, &property_key)?;
            let cloned = clone_into(vm, capture, target, element, clone_functions, seen)?;
            result.create_data_property_or_throw(vm, &property_key, cloned)?;
        }
        return Ok(Value::from_object(result));
    }

    // Structured-clone non-plain objects (Date, Map, Set, RegExp, TypedArray, ArrayBuffer, ...) into `target` realm
    // so `cloneInto` produces genuine page-realm instances (`firefox.cloneInto-structured-types`).
    if let Ok(bytes) = with_call_context(vm, own_realm, |cx| structured_serialize_for_storage(cx, value))
        && let Ok(cloned) = with_call_context(vm, target, |cx| structured_deserialize_for_storage(cx, &bytes))
    {
        return Ok(cloned);
    }

    Ok(value)
}

fn to_page(vm: &Vm, capture: &FirefoxWorldCapture, value: Value) -> Value {
    if !value.is_object() {
        return value;
    }
    let object = value.as_object();
    if is_own_window(capture, object) {
        return Value::from_object(capture.page_window_proxy);
    }
    if let Some(wrappable) = wrappable_of(&object) {
        let window_proxy = unsafe { web_zendia_window_proxy_if_window(wrappable.as_ptr()) };
        if let Some(proxy_ptr) = NonNull::new(window_proxy) {
            let proxy = unsafe { Gc::<Object>::from_non_null(proxy_ptr.cast()) };
            return Value::from_object(proxy);
        }
        let main_realm = capture.page_window_proxy.shape().realm();
        let wrapper = unsafe { wrap_wrappable_in_realm(vm, main_realm, wrappable) };
        return Value::from_object(wrapper);
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_zendia_install_firefox_helpers(
    world_realm: NonNull<c_void>,
    page_window_proxy: NonNull<c_void>,
) {
    let vm = Vm::of_this_thread();
    let realm = unsafe { Gc::<Realm>::from_non_null(world_realm.cast()) };
    let page_window_proxy = unsafe { Gc::<Object>::from_non_null(page_window_proxy.cast()) };
    let global = realm.global_object();
    let hidden = PropertyAttributes::new(Attribute::CONFIGURABLE | Attribute::WRITABLE);

    let clone_into_name = PropertyKey::from(Utf16FlyString::from_utf8("cloneInto"));
    let clone_into_fn = NativeFunction::create(
        vm,
        FirefoxWorldCapture {
            world_realm: realm,
            page_window_proxy,
        },
        |vm, capture| {
            let scope = resolve_target_scope(vm, capture, vm.argument(1))?;
            let clone_functions = option_flag(vm, vm.argument(2), "cloneFunctions")?;
            let mut seen = HashMap::new();
            clone_into(
                vm,
                capture,
                scope.shape().realm(),
                vm.argument(0),
                clone_functions,
                &mut seen,
            )
        },
        3,
        &clone_into_name,
        Some(realm),
        None,
        None,
    );
    global.define_direct_property(vm, &clone_into_name, Value::from_object(clone_into_fn), hidden);

    let export_fn_name = PropertyKey::from(Utf16FlyString::from_utf8("exportFunction"));
    let export_fn = NativeFunction::create(
        vm,
        FirefoxWorldCapture {
            world_realm: realm,
            page_window_proxy,
        },
        |vm, capture| {
            let function = vm.argument(0);
            if !function.is_function() {
                return vm.throw_completion_with_utf16_message(
                    ErrorKind::TypeError,
                    Utf16String::from_utf8("Expected a function to export"),
                );
            }
            let scope = resolve_target_scope(vm, capture, vm.argument(1))?;
            let options = vm.argument(2);
            let define_as_key = PropertyKey::from(Utf16FlyString::from_utf8("defineAs"));
            let mut name = Utf16FlyString::default();
            let mut has_define_as = false;
            if options.is_object() {
                let define_as = options.as_object().get(vm, &define_as_key)?;
                if !define_as.is_undefined() {
                    name = Utf16FlyString::from_utf16_string(&define_as.to_utf16_string(vm)?);
                    has_define_as = true;
                }
            }
            if name.is_empty() {
                let fn_name = function.as_object().get(vm, &NAMES.name)?;
                if fn_name.is_string() {
                    name = Utf16FlyString::from_utf16_string(&fn_name.to_utf16_string(vm)?);
                }
            }
            let exported = export_function(vm, scope.shape().realm(), function.as_object(), &name)?;
            if !name.is_empty() && has_define_as {
                let key = PropertyKey::from(name);
                scope.create_data_property_or_throw(vm, &key, Value::from_object(exported))?;
            }
            Ok(Value::from_object(exported))
        },
        3,
        &export_fn_name,
        Some(realm),
        None,
        None,
    );
    global.define_direct_property(vm, &export_fn_name, Value::from_object(export_fn), hidden);

    let create_obj_name = PropertyKey::from(Utf16FlyString::from_utf8("createObjectIn"));
    let create_obj_fn = NativeFunction::create(
        vm,
        FirefoxWorldCapture {
            world_realm: realm,
            page_window_proxy,
        },
        |vm, capture| {
            let scope = resolve_target_scope(vm, capture, vm.argument(0))?;
            let target = scope.shape().realm();
            let result = Object::create(vm, target, Some(target.intrinsics().object_prototype(vm)));
            let options = vm.argument(1);
            if options.is_object() {
                let define_as_key = PropertyKey::from(Utf16FlyString::from_utf8("defineAs"));
                let define_as = options.as_object().get(vm, &define_as_key)?;
                if !define_as.is_undefined() {
                    let key = PropertyKey::from_utf16_string(&define_as.to_utf16_string(vm)?);
                    scope.create_data_property_or_throw(vm, &key, Value::from_object(result))?;
                }
            }
            Ok(Value::from_object(result))
        },
        2,
        &create_obj_name,
        Some(realm),
        None,
        None,
    );
    global.define_direct_property(vm, &create_obj_name, Value::from_object(create_obj_fn), hidden);

    // `x.wrappedJSObject` on EventTarget.prototype
    let event_target_key = PropertyKey::from(Utf16FlyString::from_utf8("EventTarget"));
    let Ok(event_target) = global.get(vm, &event_target_key) else {
        return;
    };
    if !event_target.is_object() {
        return;
    }
    let Ok(prototype) = event_target.as_object().get(vm, &NAMES.prototype) else {
        return;
    };
    if !prototype.is_object() {
        return;
    }
    let wrapped_key = PropertyKey::from(Utf16FlyString::from_utf8("wrappedJSObject"));
    let getter = NativeFunction::create(
        vm,
        FirefoxWorldCapture {
            world_realm: realm,
            page_window_proxy,
        },
        |vm, capture| Ok(to_page(vm, capture, vm.this_value())),
        0,
        &wrapped_key,
        Some(realm),
        Some("get"),
        None,
    );
    let getter_fn: Gc<FunctionObject> = getter.upcast();
    prototype.as_object().define_direct_accessor(
        vm,
        &wrapped_key,
        Some(getter_fn),
        None,
        PropertyAttributes::new(Attribute::CONFIGURABLE),
    );
}
