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

//! Decode incoming HTTP access-log lines from a `BufRead` stream. Emit slow requests and those
//! with 5xx responses as normalized logfmt with credentials redacted. Report malformed lines
//! by line number and byte column.

use std::error::Error;
use std::io;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;

use logforth_logfmt::DecodeError;
use logforth_logfmt::Decoder;
use logforth_logfmt::Encoder;

const UPSTREAM: &str = r#"method=GET path=/healthz status=200 duration_ms=0.42
method=GET path=/v1/search status=200 duration_ms=782.51 retried user_id=null tag="null" authorization="Bearer secret-token"
level=WARN query=sort=asc&limit=10 status=400
method=POST path=/v1/orders status=503 duration_ms=82.04 timeout err="dial tcp 10.0.0.8:5432: i/o timeout\nattempt=2"
"#;

fn scrub_record(line: &str, out_buf: &mut Vec<u8>) -> Result<bool, Box<dyn Error>> {
    let mut enc = Encoder::new(out_buf);
    let mut keep = false;
    for pair in Decoder::new(line) {
        let (key, value) = pair?;
        match key {
            "status" => keep |= value.parse::<u16>().is_ok_and(|s| (500..600).contains(&s)),
            "duration_ms" => keep |= value.parse::<f64>().is_ok_and(|ms| ms >= 500.0),
            _ => {}
        }
        if matches!(key, "authorization" | "cookie") {
            enc.encode_str(key, "[REDACTED]")?;
        } else {
            // Flat forwarding normalizes retried to retried= and user_id=null to user_id="null".
            enc.encode_str(key, &value)?;
        }
    }
    if keep {
        enc.encode_str("collector", "edge-1")?;
        out_buf.push(b'\n');
    }
    Ok(keep)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut input = BufReader::new(UPSTREAM.as_bytes());
    let mut line = String::new();
    let mut out_buf = Vec::new();
    let mut out = io::stdout().lock();
    let mut line_number = 0;
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            break;
        }
        line_number += 1;
        out_buf.clear();
        match scrub_record(&line, &mut out_buf) {
            Ok(true) => out.write_all(&out_buf)?,
            Ok(false) => {}
            Err(err) => {
                let err = err.downcast::<DecodeError>()?;
                eprintln!(
                    "line {line_number}, byte column {}: {}",
                    err.offset() + 1,
                    err.kind()
                );
            }
        }
    }
    Ok(())
}
