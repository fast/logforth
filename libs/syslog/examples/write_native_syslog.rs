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

//! Report daemon lifecycle and authorization events to the local syslog service.

#[cfg(unix)]
fn main() {
    use logforth_syslog::Facility;
    use logforth_syslog::Severity;
    use logforth_syslog::native;
    use logforth_syslog::native::LogOptions;

    native::open(
        Some(c"payment-worker"),
        LogOptions::PID | LogOptions::NDELAY,
        Facility::Daemon,
    );
    native::write(None, Severity::Informational, "Payment worker ready");
    native::write(
        Some(Facility::Auth),
        Severity::Warning,
        "Refund rejected: operator lacks refund permission",
    );
    native::write(
        None,
        Severity::Notice,
        "Payment queue drained; worker stopping",
    );
    native::close();
}

#[cfg(not(unix))]
fn main() {}
