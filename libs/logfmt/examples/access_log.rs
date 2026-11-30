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

//! Emit Heroku / Go-kit style HTTP router access logs into reusable byte buffers for an `io::Write`
//! sink.

use std::io;
use std::io::Write;

use logforth_logfmt::EncodeError;
use logforth_logfmt::Encoder;

struct AccessEvent<'a> {
    method: &'a str,
    path: &'a str,
    status: u16,
    bytes: u64,
    duration_ms: f64,
    user_id: Option<&'a str>,
    error: Option<&'a str>,
}

fn write_access_event(buf: &mut Vec<u8>, event: &AccessEvent<'_>) -> Result<(), EncodeError> {
    let mut enc = Encoder::new(buf);
    enc.encode_str("method", event.method)?;
    enc.encode_str("path", event.path)?;
    enc.encode("status", event.status)?;
    enc.encode("bytes", event.bytes)?;
    enc.encode("duration_ms", format_args!("{:.2}", event.duration_ms))?;
    match event.user_id {
        Some(id) => enc.encode_str("user_id", id)?,
        None => enc.encode_null("user_id")?,
    }
    if let Some(error) = event.error {
        enc.encode_str("error", error)?;
    }
    buf.push(b'\n');
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let events = [
        AccessEvent {
            method: "GET",
            path: "/healthz",
            status: 200,
            bytes: 2,
            duration_ms: 0.31,
            user_id: None,
            error: None,
        },
        AccessEvent {
            method: "GET",
            path: "/v1/search?q=rust+logfmt",
            status: 200,
            bytes: 4812,
            duration_ms: 17.8,
            user_id: Some("null"),
            error: None,
        },
        AccessEvent {
            method: "POST",
            path: "/v1/orders",
            status: 502,
            bytes: 74,
            duration_ms: 1012.49,
            user_id: Some("u-1842"),
            error: Some("upstream \"checkout\" closed the connection\nattempt=2"),
        },
    ];

    let mut out = io::stdout().lock();
    let mut line_buf = Vec::new();
    for ev in &events {
        line_buf.clear();
        write_access_event(&mut line_buf, ev)?;
        out.write_all(&line_buf)?;
    }

    let mut batch = Vec::new();
    for ev in &events {
        write_access_event(&mut batch, ev)?;
    }
    out.write_all(&batch)?;
    Ok(())
}
