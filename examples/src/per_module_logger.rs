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

//! How to give each module its own default log level while still honoring `RUST_LOG`?
//!
//! Build a module-scoped `LazyLock<Logger>` from a shared `Arc` appender and each module's chosen
//! fallback `Level`. When `RUST_LOG` is set, prepending the module's default level before the
//! environment directives lets targeted `module=level` rules override individual modules while an
//! unqualified global level replaces the fallback across all modules.

mod logging {
    use std::sync::Arc;
    use std::sync::LazyLock;

    use logforth::Append;
    use logforth::Logger;
    use logforth::append::Stdout;
    use logforth::filter::rustlog::RustLogFilterBuilder;
    use logforth::layout::TextLayout;
    use logforth::record::Level;
    use logforth::record::LevelFilter;

    static SINK: LazyLock<Arc<Stdout>> =
        LazyLock::new(|| Arc::new(Stdout::new().with_layout(TextLayout::new().no_color().utc())));

    pub fn module_logger(default_level: Level) -> Logger {
        let filter = match std::env::var("RUST_LOG") {
            Ok(spec) if !spec.trim().is_empty() => {
                // With the local fallback first, per_module_logger::heartbeat=debug overrides
                // only heartbeat, while a later unqualified level like error replaces the fallback.
                RustLogFilterBuilder::from_spec(format!("{},{spec}", default_level.name()))
                    .expect("invalid RUST_LOG specification")
                    .build()
            }
            _ => RustLogFilterBuilder::new()
                .fallback(LevelFilter::MoreSevereEqual(default_level))
                .build(),
        };
        logforth::builder()
            .dispatch(|d| d.filter(filter).append(Arc::clone(&SINK)))
            .build()
    }

    pub fn flush() {
        if let Err(err) = SINK.flush() {
            eprintln!("failed to flush stdout sink: {err}");
        }
    }
}

mod consensus {
    use std::sync::LazyLock;

    use logforth::Logger;
    use logforth::record::Level;

    use crate::logging;

    static LOGGER: LazyLock<Logger> = LazyLock::new(|| logging::module_logger(Level::Debug));

    pub fn elect_leader() {
        logforth::debug!(LOGGER, "counting votes");
        logforth::info!(LOGGER, "leader elected");
    }
}

mod storage {
    use std::sync::LazyLock;

    use logforth::Logger;
    use logforth::record::Level;

    use crate::logging;

    static LOGGER: LazyLock<Logger> = LazyLock::new(|| logging::module_logger(Level::Info));

    pub fn checkpoint() {
        logforth::debug!(LOGGER, "writing dirty pages");
        logforth::info!(LOGGER, "checkpoint complete");
    }
}

mod heartbeat {
    use std::sync::LazyLock;

    use logforth::Logger;
    use logforth::record::Level;

    use crate::logging;

    static LOGGER: LazyLock<Logger> = LazyLock::new(|| logging::module_logger(Level::Warn));

    pub fn probe_peer() {
        logforth::debug!(LOGGER, "sending heartbeat");
        logforth::info!(LOGGER, "waiting for peer");
        logforth::warn!(LOGGER, "peer missed heartbeat");
    }
}

fn main() {
    consensus::elect_leader();
    storage::checkpoint();
    heartbeat::probe_peer();
    logging::flush();
}
