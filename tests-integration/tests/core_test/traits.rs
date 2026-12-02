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

use logforth_core::Error;
use logforth_core::Logger;
use logforth_core::kv::DebugValue;
use logforth_core::kv::DisplayValue;
use logforth_core::kv::SerdeValue;
#[cfg(target_pointer_width = "64")]
use logforth_core::kv::Value;
use logforth_core::kv::ValueView;
use logforth_core::record::Level;

#[test]
fn hot_path_handles_preserve_compact_memory_layout() {
    #[cfg(target_pointer_width = "64")]
    assert_eq!(size_of::<Value<'_>>(), 3 * size_of::<usize>());
    assert_eq!(size_of::<Logger>(), size_of::<usize>());
    assert_eq!(size_of::<Error>(), size_of::<usize>());
    assert_eq!(size_of::<Result<(), Error>>(), size_of::<usize>());
    assert_eq!(size_of::<Option<Level>>(), size_of::<u8>());
}

#[test]
fn value_wrappers_accept_non_sync_local_values() {
    #[derive(serde::Serialize)]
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
    let serde_view = SerdeValue::new(&local);

    let dbg_view = ValueView::Debug(DebugValue::new(&local));
    let disp_view = ValueView::Display(DisplayValue::new(&local));

    assert_eq!(dbg_view.to_string(), "dbg:7");
    assert_eq!(disp_view.to_string(), "disp:7");
    assert_eq!(dbg_view.to_owned().view().to_str(), Some("dbg:7"));
    assert_eq!(disp_view.to_owned().view().to_str(), Some("disp:7"));

    local.0.set(9);
    assert_eq!(serde_view.to_owned().view().to_u64(), Some(9));
}
