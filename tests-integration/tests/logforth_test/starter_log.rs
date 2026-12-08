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

use std::process::Command;

use logforth::Logger;
use logforth::diagnostic::Diagnostic;
use logforth::error::Error;
use logforth::filter::LevelFilter;
use logforth::layout::Layout;
use logforth::layout::text::TextLayout;
use logforth::layout::text::color;
use logforth::record::Level;
use logforth::record::Record;
use logforth::starter_log;
use logforth::starter_log::LogStarterExt;
use tests_integration::RecordingErrorSink;

#[test]
fn starter_log_custom_layout_filter_and_error_sink_wiring() {
    #[derive(Debug)]
    struct FailingLayout;

    impl Layout for FailingLayout {
        fn format(&self, _: &Record, _: &dyn Diagnostic, _: &mut Vec<u8>) -> Result<(), Error> {
            Err(Error::new("layout failed"))
        }
    }

    for preset in [
        starter_log::stdout(),
        starter_log::stderr(),
        starter_log::testing(),
    ] {
        let error_sink = RecordingErrorSink::default();
        let logger = preset
            .filter(LevelFilter::MoreSevereEqual(Level::Warn))
            .layout(FailingLayout)
            .error_sink(error_sink.clone())
            .try_build()
            .unwrap();
        logforth::info!(logger, "filtered");
        assert!(error_sink.errors().is_empty());
        logforth::error!(logger, "layout fails");
        assert_eq!(error_sink.errors().len(), 1);
    }
}

fn in_child(test: &str, rust_log: &str, check: impl FnOnce()) {
    const CHILD: &str = "LOGFORTH_TEST_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        check();
    } else {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(CHILD, test)
            .env("RUST_LOG", rust_log)
            .status()
            .unwrap();
        assert!(status.success(), "{test} exited with {status}");
    }
}

#[test]
fn child_starter_log_valid_rust_log_sets_max_level_and_rejects_second_install() {
    in_child(
        "starter_log::child_starter_log_valid_rust_log_sets_max_level_and_rejects_second_install",
        "info,my_app::query=warn",
        || {
            starter_log::testing().install();
            assert_eq!(log::max_level(), log::LevelFilter::Info);
            assert!(log::log_enabled!(target: "my_app::query", log::Level::Info));
            assert!(!log::log_enabled!(target: "my_app::http", log::Level::Debug));
            assert!(logforth::builder().try_install().is_err());
            assert!(Logger::noop().try_install().is_err());
            assert!(starter_log::stderr().try_install().is_err());
        },
    );
}

#[test]
fn child_starter_log_invalid_rust_log_fails_fast_unless_filter_overridden() {
    in_child(
        "starter_log::child_starter_log_invalid_rust_log_fails_fast_unless_filter_overridden",
        "info,crate1=invalid",
        || {
            assert!(starter_log::testing().try_install().is_err());
            assert!(starter_log::stdout().try_build().is_err());
            assert_eq!(log::max_level(), log::LevelFilter::Off);
            assert!(
                starter_log::testing()
                    .filter(LevelFilter::MoreSevereEqual(Level::Warn))
                    .try_install()
                    .is_ok()
            );
            assert_eq!(log::max_level(), log::LevelFilter::Warn);
        },
    );
}

#[test]
fn child_starter_log_colors_piped_streams() {
    const TEST: &str = "starter_log::child_starter_log_colors_piped_streams";
    const CHILD: &str = "LOGFORTH_TEST_CHILD";
    const EXPECT_COLOR: &str = "LOGFORTH_TEST_EXPECT_COLOR";
    if std::env::var(CHILD).as_deref() == Ok(TEST) {
        let default_colored = std::env::var(EXPECT_COLOR)
            .unwrap()
            .parse::<bool>()
            .unwrap();
        assert_eq!(color::stdout(), default_colored);
        assert_eq!(color::stderr(), default_colored);

        for (name, preset) in [
            (
                "stdout",
                starter_log::stdout as fn() -> starter_log::LogStarter,
            ),
            ("stderr", starter_log::stderr),
            ("testing", starter_log::testing),
        ] {
            logforth::error!(preset().build(), "default-{name}");
            if let Ok(mode) = std::env::var("LOGFORTH_TEST_LAYOUT") {
                let layout = TextLayout::new().no_timestamp();
                let layout = if mode == "colored" {
                    layout.color(true)
                } else {
                    layout
                };
                logforth::error!(preset().layout(layout).build(), "explicit-{name}");
            }
        }
        return;
    }

    for (no_color, force, default_colored, explicit) in [
        (None, None, false, None),
        (None, Some("1"), true, Some("plain")),
        (None, Some("0"), false, None),
        (Some("1"), Some("1"), false, Some("colored")),
        (Some(""), Some("1"), true, None),
    ] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", TEST, "--nocapture"])
            .env(CHILD, TEST)
            .env(EXPECT_COLOR, default_colored.to_string())
            .env("RUST_LOG", "error")
            .env_remove("NO_COLOR")
            .env_remove("CLICOLOR_FORCE")
            .env_remove("LOGFORTH_TEST_LAYOUT");
        if let Some(mode) = explicit {
            command.env("LOGFORTH_TEST_LAYOUT", mode);
        }
        if let Some(value) = no_color {
            command.env("NO_COLOR", value);
        }
        if let Some(value) = force {
            command.env("CLICOLOR_FORCE", value);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stdout}\n{stderr}");
        for (name, stream) in [
            ("stdout", &stdout),
            ("stderr", &stderr),
            ("testing", &stderr),
        ] {
            let check = |layout, colored| {
                let marker = format!(" {layout}-{name}");
                let line = stream.lines().find(|line| line.ends_with(&marker)).unwrap();
                assert_eq!(
                    line.contains("\x1b["),
                    colored,
                    "NO_COLOR={no_color:?}, CLICOLOR_FORCE={force:?}, line={line:?}"
                );
            };
            check("default", default_colored);
            if let Some(mode) = explicit {
                check("explicit", mode == "colored");
            }
        }
    }
}
