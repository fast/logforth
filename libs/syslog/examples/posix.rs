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
    use logforth_syslog::posix::LogOptions;
    use logforth_syslog::posix::closelog;
    use logforth_syslog::posix::openlog;
    use logforth_syslog::posix::syslog;

    openlog(
        Some(c"payment-worker"),
        LogOptions::PID | LogOptions::NDELAY,
        Facility::Daemon,
    );
    syslog(None, Severity::Informational, "Payment worker ready");
    syslog(
        Some(Facility::Auth),
        Severity::Warning,
        "Refund rejected: operator lacks refund permission",
    );
    syslog(
        None,
        Severity::Notice,
        "Payment queue drained; worker stopping",
    );
    closelog();
}

#[cfg(not(unix))]
fn main() {}
