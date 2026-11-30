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

//! Forward payment audit events to a loopback collector using RFC 5425 framing.

use std::error::Error;
use std::io;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::net::TcpListener;
use std::time::SystemTime;

use logforth_syslog::Facility;
use logforth_syslog::SdElement;
use logforth_syslog::SdParam;
use logforth_syslog::Severity;
use logforth_syslog::StreamFraming;
use logforth_syslog::StreamSender;
use logforth_syslog::SyslogContext;
use logforth_syslog::format_rfc5424;

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let mut sender = StreamSender::tcp(addr, StreamFraming::OctetCounting)?;

    std::thread::scope(move |scope| {
        let collector = scope.spawn(move || -> Result<(), Box<dyn Error + Send + Sync>> {
            let (stream, _) = listener.accept()?;
            let mut reader = BufReader::new(stream);
            let mut output = io::stdout().lock();
            loop {
                let mut prefix = Vec::new();
                if reader.read_until(b' ', &mut prefix)? == 0 {
                    return Ok(());
                }
                let length = std::str::from_utf8(&prefix)?.trim_end().parse::<usize>()?;
                let mut message = vec![0; length];
                reader.read_exact(&mut message)?;
                output.write_all(&prefix)?;
                output.write_all(&message)?;
                writeln!(output)?;
            }
        });

        let context = SyslogContext::new()
            .with_facility(Facility::Local0)
            .with_hostname("payments-01")
            .with_app_name("payment-worker")
            .with_proc_id(std::process::id().to_string());
        let origin = [SdParam::new("software", "payment-worker")?];
        let mut message = Vec::new();
        for (action, body) in [
            ("authorize", "Authorization received"),
            ("capture", "Capture submitted"),
            (
                "reconcile",
                "Reconciliation started\nChecking unsettled captures",
            ),
        ] {
            let audit = [
                SdParam::new("action", action)?,
                SdParam::new("order", "A-741")?,
            ];
            message.clear();
            format_rfc5424(
                &mut message,
                &context,
                Severity::Notice,
                SystemTime::now(),
                Some("payment"),
                &[
                    SdElement::new("origin", &origin)?,
                    SdElement::new("audit@32473", &audit)?,
                ],
                body.as_bytes(),
            )?;
            sender.send(&message)?;
        }
        sender.flush()?;
        drop(sender);
        collector.join().expect("collector thread panicked")
    })
}
