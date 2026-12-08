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

use std::cell::Cell;
use std::fmt;
use std::time::SystemTime;

use logforth_core::Logger;
use logforth_core::append::Append;
use logforth_core::diagnostic::Diagnostic;
use logforth_core::diagnostic::StaticDiagnostic;
use logforth_core::error::Error;
use logforth_core::error::ErrorSink;
use logforth_core::filter::Filter;
use logforth_core::filter::LevelFilter;
use logforth_core::kv::DebugValue;
use logforth_core::kv::DisplayValue;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::layout::PlainTextLayout;
use logforth_core::record::Level;
use logforth_core::record::RecordBuilder;
use tests_integration::FailingAppender;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

#[test]
fn boxed_traits_forward_records_and_errors_through_dispatch() {
    let layout: Box<dyn Layout> = Box::new(PlainTextLayout::new());
    let recording = RecordingAppender::with_layout(layout);
    let append: Box<dyn Append> = Box::new(recording.clone());
    let filter: Box<dyn Filter> = Box::new(LevelFilter::Equal(Level::Info));
    let diagnostic: Box<dyn Diagnostic> = Box::new(StaticDiagnostic::new([("tenant", "acme")]));
    let errors = RecordingErrorSink::default();
    let error_sink: Box<dyn ErrorSink> = Box::new(errors.clone());

    let logger = logforth_core::builder()
        .error_sink(error_sink)
        .dispatch(|d| {
            d.filter(filter)
                .diagnostic(diagnostic)
                .append(append)
                .append(FailingAppender::new("disk full"))
        })
        .build();
    for level in [Level::Debug, Level::Info] {
        logger.log(
            &RecordBuilder::new()
                .time(SystemTime::UNIX_EPOCH)
                .level(level)
                .payload(format_args!("hello"))
                .build(),
        );
    }

    assert_eq!(recording.lines(), ["0   INFO hello tenant=acme"]);
    let reports = errors.errors();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].contains("disk full"));
}

#[test]
fn hot_path_handles_preserve_compact_memory_layout() {
    assert_eq!(size_of::<Logger>(), size_of::<usize>());
    assert_eq!(size_of::<Error>(), size_of::<usize>());
    assert_eq!(size_of::<Result<(), Error>>(), size_of::<usize>());
    assert_eq!(size_of::<Option<Level>>(), size_of::<u8>());
}

#[test]
fn debug_and_display_value_wrappers_accept_non_sync_local_formatters() {
    struct LocalCellFormatter(Cell<u32>);

    impl fmt::Debug for LocalCellFormatter {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "dbg:{}", self.0.get())
        }
    }

    impl fmt::Display for LocalCellFormatter {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "disp:{}", self.0.get())
        }
    }

    let local = LocalCellFormatter(Cell::new(7));
    let dbg_view = ValueView::Debug(DebugValue::new(&local));
    let disp_view = ValueView::Display(DisplayValue::new(&local));

    assert_eq!(dbg_view.to_string(), "dbg:7");
    assert_eq!(disp_view.to_string(), "disp:7");
    assert_eq!(dbg_view.to_owned().view().to_str(), Some("dbg:7"));
    assert_eq!(disp_view.to_owned().view().to_str(), Some("disp:7"));
}
