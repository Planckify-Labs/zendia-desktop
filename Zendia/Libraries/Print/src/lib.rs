/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! `println!` and `eprintln!` for processes that may outlive the terminal they were started from.
//!
//! The ones from the standard library panic when the output is gone, as it is once that terminal or the program that
//! read our output has closed, and the panic ends the browser. A crate takes these for all its modules with
//! `#[macro_use] extern crate zendia_print;`.

use std::fmt::Arguments;
use std::io::Write;

/// Writes one line, and drops it when nobody can read it any more.
pub fn write_line(mut output: impl Write, line: Arguments<'_>) {
    let mut line = line.to_string();
    line.push('\n');
    let _ = output.write_all(line.as_bytes());
}

#[macro_export]
macro_rules! println {
    ($($argument:tt)*) => {
        $crate::write_line(::std::io::stdout().lock(), ::std::format_args!($($argument)*))
    };
}

#[macro_export]
macro_rules! eprintln {
    ($($argument:tt)*) => {
        $crate::write_line(::std::io::stderr().lock(), ::std::format_args!($($argument)*))
    };
}

#[cfg(test)]
mod tests {
    use super::write_line;
    use std::io::{Error, ErrorKind, Result, Write};

    struct ClosedOutput;

    impl Write for ClosedOutput {
        fn write(&mut self, _: &[u8]) -> Result<usize> {
            Err(Error::from(ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> Result<()> {
            Err(Error::from(ErrorKind::BrokenPipe))
        }
    }

    #[test]
    fn a_line_nobody_can_read_is_dropped() {
        write_line(ClosedOutput, format_args!("gone"));
    }

    #[test]
    fn a_line_is_written_with_its_end() {
        let mut output = Vec::new();
        write_line(&mut output, format_args!("{} {}", "one", 2));
        assert_eq!(output, b"one 2\n");
    }
}
