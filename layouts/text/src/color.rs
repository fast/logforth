// Copyright 2024 FastLabs Developers
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Presets for deciding whether to enable ANSI coloring on standard streams.
//!
//! Each call checks the environment and the target stream. A non-empty `NO_COLOR` disables
//! coloring. Otherwise, a non-empty `CLICOLOR_FORCE` other than `"0"` enables it. In all
//! other cases, the result comes from [`std::io::IsTerminal::is_terminal`] on the stream.
//!
//! # Examples
//!
//! ```
//! use logforth_layout_text::TextLayout;
//! use logforth_layout_text::color;
//!
//! let layout = TextLayout::new().color(color::stderr());
//! ```

use std::ffi::OsStr;
use std::io::IsTerminal as _;

/// Returns whether ANSI coloring should be enabled on standard output.
pub fn stdout() -> bool {
    resolve_color(
        std::io::stdout().is_terminal(),
        std::env::var_os("NO_COLOR").as_deref(),
        std::env::var_os("CLICOLOR_FORCE").as_deref(),
    )
}

/// Returns whether ANSI coloring should be enabled on standard error.
pub fn stderr() -> bool {
    resolve_color(
        std::io::stderr().is_terminal(),
        std::env::var_os("NO_COLOR").as_deref(),
        std::env::var_os("CLICOLOR_FORCE").as_deref(),
    )
}

fn resolve_color(
    is_terminal: bool,
    no_color: Option<&OsStr>,
    clicolor_force: Option<&OsStr>,
) -> bool {
    if no_color.is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if clicolor_force.is_some_and(|v| !v.is_empty() && v != "0") {
        return true;
    }
    is_terminal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_precedence() {
        for (terminal, no_color, force, expected) in [
            (false, None, None, false),
            (true, None, None, true),
            (false, None, Some(""), false),
            (false, None, Some("0"), false),
            (true, None, Some("0"), true),
            (false, Some(""), Some("yes"), true),
            (true, Some("0"), None, false),
            (true, Some("1"), Some("yes"), false),
        ] {
            assert_eq!(
                resolve_color(terminal, no_color.map(OsStr::new), force.map(OsStr::new)),
                expected,
                "terminal={terminal}, NO_COLOR={no_color:?}, CLICOLOR_FORCE={force:?}"
            );
        }
    }
}
