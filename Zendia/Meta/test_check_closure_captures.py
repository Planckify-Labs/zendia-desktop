#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Tests for check_closure_captures.py. Run this file directly.

Each case makes a closure and returns it. The compiler has the last word on what is right: a program made of all cases
tells whether the owner was dropped before its closure was called, and the check has to say the same from the text alone.
"""

import re
import shutil
import subprocess
import sys
import tempfile
import unittest

from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from check_closure_captures import Checker  # noqa: E402
from check_closure_captures import read_code  # noqa: E402

PRELUDE = """
#![allow(dead_code, unused_variables, clippy::all)]
use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;

thread_local!(static DROPPED: Cell<bool> = const { Cell::new(false) });
type Closure = Box<dyn FnOnce()>;
type Handle = *mut c_void;
fn use_it<T>(_: T) {}

struct Owner { pointer: *mut c_void, name: String, id: u64, handle: Handle, maybe: Option<*const u8> }
impl Owner {
    fn new() -> Self { Owner { pointer: std::ptr::null_mut(), name: String::new(), id: 1, handle: std::ptr::null_mut(), maybe: None } }
    fn get(&self) -> *mut c_void { self.pointer }
    fn into_closure(self) -> Closure { BY_SELF }
}
impl Drop for Owner { fn drop(&mut self) { DROPPED.set(true) } }

struct Tuple(*mut c_void);
impl Drop for Tuple { fn drop(&mut self) { DROPPED.set(true) } }

// Frees nothing itself, but holds something that does.
struct Holder { owner: Owner, count: u32 }
"""

# What each function returns, and whether the owner is gone when its closure is called.
CASES = {
    "reads_a_pointer": ("let a = Owner::new(); Box::new(move || use_it(a.pointer))", True),
    "reads_a_pointer_in_a_block": ("let a = Owner::new(); Box::new(move || { let b = 1; unsafe { use_it(a.pointer) }; })", True),
    "reads_a_number": ("let a = Owner::new(); Box::new(move || use_it(a.id))", True),
    "reads_an_alias": ("let a = Owner::new(); Box::new(move || use_it(a.handle))", True),
    "reads_an_option": ("let a = Owner::new(); Box::new(move || use_it(a.maybe))", True),
    "calls_a_method_of_a_pointer": ("let a = Owner::new(); Box::new(move || use_it(a.pointer.is_null()))", True),
    "reads_a_tuple_field": ("let a = Tuple(std::ptr::null_mut()); Box::new(move || use_it(a.0))", True),
    "reads_through_a_holder": (
        "let a = Holder { owner: Owner::new(), count: 1 }; Box::new(move || use_it(a.owner.pointer))", True),
    "reads_a_parameter": ("fn make(a: Owner) -> Closure { Box::new(move || use_it(a.pointer)) } make(Owner::new())", True),
    "reads_self": ("Owner::new().into_closure()", True),
    "reads_a_declared_variable": ("let a: Owner = Default::default(); Box::new(move || use_it(a.pointer))", True),
    "takes_a_closure_parameter": ("let a = Owner::new(); let f = move |x: u8| { use_it((x, a.pointer)) }; Box::new(move || f(1))", True),
    "is_made_in_a_then": ("true.then(|| { let a = Owner::new(); Box::new(move || use_it(a.pointer)) as Closure }).unwrap()", True),
    "calls_a_method": ("let a = Owner::new(); Box::new(move || use_it(a.get()))", False),
    "calls_a_method_and_reads": ("let a = Owner::new(); Box::new(move || { use_it(a.pointer); use_it(a.get()) })", False),
    "takes_the_whole": ("let a = Owner::new(); Box::new(move || { let a = &a; use_it(a.pointer) })", False),
    "moves_a_field_that_is_not_copied": ("let a = Owner::new(); Box::new(move || use_it(a.name.len()))", False),
    "reads_both_kinds": ("let a = Owner::new(); Box::new(move || use_it((a.pointer, a.name.len())))", False),
    "shares_the_owner": ("let a = Rc::new(Owner::new()); Box::new(move || use_it(a.pointer))", False),
    "boxes_the_owner": ("let a = Box::new(Owner::new()); Box::new(move || use_it(a.pointer))", False),
    "shares_it_under_the_same_name": (
        "let a = Owner::new(); let a = Rc::new(a); Box::new(move || use_it(a.pointer))", False),
    "holder_is_taken_whole": (
        "let a = Holder { owner: Owner::new(), count: 1 }; Box::new(move || { let a = a; use_it(a.owner.pointer) })", False),
    "only_a_comment_reads_it": ('let a = Owner::new(); Box::new(move || { /* a.pointer */ use_it("a.pointer"); a.get(); })', False),
}  # fmt: skip
PRELUDE = PRELUDE.replace("BY_SELF", "Box::new(move || use_it(self.pointer))")
PRELUDE += "impl Default for Owner { fn default() -> Self { Self::new() } }\n"


class CheckClosureCaptures(unittest.TestCase):
    @staticmethod
    def check(text: str) -> list:
        return Checker([read_code(Path("a.rs"), text)]).check()

    def test_the_check_agrees_with_what_is_expected(self) -> None:
        for name, (body, is_dropped_early) in CASES.items():
            with self.subTest(name):
                # `into_closure` in the prelude is a finding of its own.
                prelude = PRELUDE if name == "reads_self" else PRELUDE.replace("self.pointer))", "self.get()))")
                findings = self.check(f"{prelude}\nfn {name}() -> Closure {{ {body} }}\n")
                self.assertEqual(bool(findings), is_dropped_early, findings)

    @unittest.skipUnless(shutil.which("rustc"), "there is no Rust compiler")
    def test_the_compiler_agrees_with_what_is_expected(self) -> None:
        functions = "\n".join(f"fn {name}() -> Closure {{ {body} }}" for name, (body, _) in CASES.items())
        calls = "\n".join(
            f'DROPPED.set(false); let closure = {name}(); println!("{name} {{}}", DROPPED.get()); closure();'
            for name in CASES
        )
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "cases.rs"
            source.write_text(f"{PRELUDE}\n{functions}\nfn main() {{ {calls} }}\n")
            program = Path(folder) / "cases"
            command = ["rustc", "--edition=2024", "-Awarnings", "-o", str(program), str(source)]
            compiled = subprocess.run(command, stderr=subprocess.PIPE, text=True, check=False)
            self.assertEqual(compiled.returncode, 0, compiled.stderr)
            output = subprocess.run([str(program)], stdout=subprocess.PIPE, text=True, check=True).stdout
        outcomes = {name: value == "true" for name, value in re.findall(r"^(\w+) (true|false)$", output, re.MULTILINE)}
        self.assertEqual(outcomes, {name: is_dropped_early for name, (_, is_dropped_early) in CASES.items()})

    def test_a_finding_names_the_line(self) -> None:
        text = "struct A { p: *mut u8 }\nimpl Drop for A { fn drop(&mut self) {} }\nfn f() {\n    let a = A { p };\n    g(move || a.p);\n}\n"
        (finding,) = self.check(text)
        self.assertEqual((finding.line, finding.variable, finding.used, finding.owner), (5, "a", "a.p", "A"))


if __name__ == "__main__":
    unittest.main()
