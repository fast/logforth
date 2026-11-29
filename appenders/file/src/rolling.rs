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

use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Write;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use jiff::SignedDuration;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use logforth_core::Error;

use crate::rotation::Rotation;

const RETRY_COOLDOWN: SignedDuration = SignedDuration::from_secs(1);

#[derive(Debug)]
pub struct RollingFileWriter {
    files: SegmentFiles,
    max_files: Option<NonZeroUsize>,
    timezone: TimeZone,
    active: Segment,
    period_bounds: Option<Range<Timestamp>>,
    retry_cooldown: Option<Range<Timestamp>>,
}

impl RollingFileWriter {
    pub fn write_all(&mut self, buf: &[u8]) -> Result<(), Error> {
        if self.files.rotation == Rotation::Never
            && self.retry_cooldown.is_none()
            && !self.size_exceeded(buf.len())
        {
            return self.write_record(buf);
        }
        let now = match current_timestamp() {
            Ok(now) => now,
            Err(err) => {
                self.write_record(buf)?;
                return Err(err);
            }
        };
        self.write_all_at(buf, now)
    }

    fn write_all_at(&mut self, buf: &[u8], now: Timestamp) -> Result<(), Error> {
        match self.rotate_if_needed(now, buf.len()) {
            Ok(rotated) => {
                let write_res = self.write_record(buf);
                if rotated {
                    let prune_res = self.prune_if_needed();
                    return write_res.and(prune_res);
                }
                write_res
            }
            Err(err) => {
                self.retry_cooldown = Some(retry_window(now));
                self.write_record(buf)?;
                Err(err)
            }
        }
    }

    fn size_exceeded(&self, buf_len: usize) -> bool {
        self.files.max_size.is_some_and(|max| {
            self.active.size > 0 && self.active.size.saturating_add(buf_len as u64) > max.get()
        })
    }

    fn should_rotate(&self, now: Timestamp, buf_len: usize) -> bool {
        if self
            .retry_cooldown
            .as_ref()
            .is_some_and(|window| window.contains(&now))
        {
            return false;
        }
        self.period_bounds
            .as_ref()
            .is_some_and(|bounds| !bounds.contains(&now))
            || self.size_exceeded(buf_len)
    }

    fn rotate_if_needed(&mut self, now: Timestamp, buf_len: usize) -> Result<bool, Error> {
        if !self.should_rotate(now, buf_len) {
            return Ok(false);
        }
        let period = self.files.rotation.period_at(now, &self.timezone)?;
        let key = period.as_ref().map(|p| p.key);
        let bounds = period.map(|p| p.bounds);
        if key == self.active.name.period && !self.size_exceeded(buf_len) {
            self.period_bounds = bounds;
            self.retry_cooldown = None;
            return Ok(false);
        }
        let segment = if key == self.active.name.period {
            self.files.create_segment(key, self.active.name.seq)?
        } else {
            self.files.open_segment(key, buf_len)?
        };
        self.active = segment;
        self.period_bounds = bounds;
        self.retry_cooldown = None;
        Ok(true)
    }

    fn write_record(&mut self, buf: &[u8]) -> Result<(), Error> {
        self.active.file.write_all(buf).map_err(|err| {
            // A failed write_all may already have appended part of the record.
            if let Ok(metadata) = self.active.file.metadata() {
                self.active.size = metadata.len();
            }
            file_error("write log file", &self.active.path, err)
        })?;
        self.active.size = self.active.size.saturating_add(buf.len() as u64);
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), Error> {
        self.active
            .file
            .flush()
            .map_err(|err| file_error("flush log file", &self.active.path, err))
    }

    fn prune_if_needed(&self) -> Result<(), Error> {
        let Some(max_files) = self.max_files else {
            return Ok(());
        };
        let mut matching = self.files.list_matching_files()?;
        let excess = matching.len().saturating_sub(max_files.get());
        if excess == 0 {
            return Ok(());
        }
        matching.sort_unstable_by_key(|(name, _)| *name);
        let mut removed = 0;
        let mut first_err = None;
        for (_, path) in matching
            .into_iter()
            .filter(|(_, path)| *path != self.active.path)
        {
            if removed >= excess {
                break;
            }
            match fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(err) if err.kind() == io::ErrorKind::NotFound => removed += 1,
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(file_error("remove old log file", &path, err));
                    }
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct RollingFileWriterBuilder {
    files: SegmentFiles,
    max_files: Option<NonZeroUsize>,
    timezone: TimeZone,
}

impl RollingFileWriterBuilder {
    pub fn new(basedir: impl Into<PathBuf>, filename: impl Into<String>) -> Self {
        Self {
            files: SegmentFiles {
                basedir: basedir.into(),
                filename: filename.into(),
                filename_suffix: None,
                rotation: Rotation::Never,
                max_size: None,
            },
            max_files: None,
            timezone: TimeZone::system(),
        }
    }

    pub fn rotation(mut self, rotation: Rotation) -> Self {
        self.files.rotation = rotation;
        self
    }

    pub fn timezone(mut self, tz: TimeZone) -> Self {
        self.timezone = tz;
        self
    }

    pub fn filename_suffix(mut self, suffix: impl Into<String>) -> Self {
        let suffix = suffix.into();
        self.files.filename_suffix = if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix('.').unwrap_or(&suffix).to_owned())
        };
        self
    }

    pub fn max_log_files(mut self, n: NonZeroUsize) -> Self {
        self.max_files = Some(n);
        self
    }

    pub fn max_file_size(mut self, n: NonZeroU64) -> Self {
        self.files.max_size = Some(n);
        self
    }

    pub fn build(self) -> Result<RollingFileWriter, Error> {
        let now = if self.files.rotation == Rotation::Never {
            Timestamp::UNIX_EPOCH
        } else {
            current_timestamp()?
        };
        self.build_at(now)
    }

    fn build_at(self, now: Timestamp) -> Result<RollingFileWriter, Error> {
        let Self {
            mut files,
            max_files,
            timezone,
        } = self;
        validate_component("filename", &files.filename)?;
        if let Some(suffix) = &files.filename_suffix {
            validate_component("filename suffix", suffix)?;
        }
        if files.basedir.as_os_str().is_empty() {
            files.basedir = PathBuf::from(".");
        }
        files.basedir = path::absolute(&files.basedir)
            .map_err(|err| file_error("resolve log directory", &files.basedir, err))?;
        fs::create_dir_all(&files.basedir)
            .map_err(|err| file_error("create log directory", &files.basedir, err))?;
        let period = files.rotation.period_at(now, &timezone)?;
        let active = files.open_segment(period.as_ref().map(|p| p.key), 1)?;
        let writer = RollingFileWriter {
            files,
            max_files,
            timezone,
            active,
            period_bounds: period.map(|p| p.bounds),
            retry_cooldown: None,
        };
        if writer.files.rotation != Rotation::Never || writer.files.max_size.is_some() {
            // Startup cleanup is best-effort so locked historical files never block initialization.
            let _ = writer.prune_if_needed();
        }
        Ok(writer)
    }
}

fn current_timestamp() -> Result<Timestamp, Error> {
    Timestamp::try_from(SystemTime::now())
        .map_err(|err| Error::new("failed to read system timestamp").with_source(err))
}

fn retry_window(now: Timestamp) -> Range<Timestamp> {
    now..now.checked_add(RETRY_COOLDOWN).unwrap_or(Timestamp::MAX)
}

fn validate_component(label: &str, value: &str) -> Result<(), Error> {
    if value.contains(['/', '\\', '\0']) || Path::new(value).file_name() != Some(value.as_ref()) {
        return Err(Error::new(format!("invalid {label}: {value:?}")));
    }
    Ok(())
}

fn file_error(operation: &str, path: &Path, err: io::Error) -> Error {
    Error::new(format!("failed to {operation}: {}", path.display())).with_source(err)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SegmentName {
    period: Option<DateTime>,
    seq: Option<NonZeroU64>,
}

#[derive(Debug)]
struct Segment {
    name: SegmentName,
    path: PathBuf,
    file: File,
    size: u64,
}

impl Segment {
    fn open(path: PathBuf, name: SegmentName, size: u64) -> Result<Self, Error> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|err| file_error("open log file", &path, err))?;
        Ok(Self {
            name,
            path,
            file,
            size,
        })
    }
}

#[derive(Debug)]
struct SegmentFiles {
    basedir: PathBuf,
    filename: String,
    filename_suffix: Option<String>,
    rotation: Rotation,
    max_size: Option<NonZeroU64>,
}

impl SegmentFiles {
    fn path(&self, name: SegmentName) -> PathBuf {
        let mut filename = self.filename.clone();
        if let Some(period) = name.period {
            filename.push('.');
            filename.push_str(&period.strftime(self.rotation.date_format()).to_string());
        }
        if let Some(seq) = name.seq {
            filename.push('.');
            filename.push_str(&seq.to_string());
        }
        if let Some(suffix) = &self.filename_suffix {
            filename.push('.');
            filename.push_str(suffix);
        }
        self.basedir.join(filename)
    }

    fn open_segment(
        &self,
        period: Option<DateTime>,
        incoming_len: usize,
    ) -> Result<Segment, Error> {
        let Some(max) = self.max_size else {
            let name = SegmentName { period, seq: None };
            return Segment::open(self.path(name), name, 0);
        };
        let highest = self
            .list_matching_files()?
            .into_iter()
            .filter(|(name, _)| name.period == period)
            .max_by_key(|(name, _)| name.seq);
        let mut previous = None;
        if let Some((name, path)) = highest {
            match fs::metadata(&path) {
                Ok(metadata) => {
                    let size = metadata.len();
                    if size == 0 || size.saturating_add(incoming_len as u64) <= max.get() {
                        return Segment::open(path, name, size);
                    }
                    previous = name.seq;
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    previous = name.seq;
                }
                Err(err) => return Err(file_error("read log file metadata", &path, err)),
            }
        }
        self.create_segment(period, previous)
    }

    fn create_segment(
        &self,
        period: Option<DateTime>,
        previous: Option<NonZeroU64>,
    ) -> Result<Segment, Error> {
        let mut seq = previous.map_or(NonZeroU64::MIN, |seq| seq.saturating_add(1));
        loop {
            let name = SegmentName {
                period,
                seq: Some(seq),
            };
            let path = self.path(name);
            match OpenOptions::new().create_new(true).append(true).open(&path) {
                Ok(file) => {
                    return Ok(Segment {
                        name,
                        path,
                        file,
                        size: 0,
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    seq = seq
                        .checked_add(1)
                        .ok_or_else(|| file_error("allocate log file sequence", &path, err))?;
                }
                Err(err) => return Err(file_error("create log file", &path, err)),
            }
        }
    }

    fn list_matching_files(&self) -> Result<Vec<(SegmentName, PathBuf)>, Error> {
        let read_error = |err| file_error("read log directory", &self.basedir, err);
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.basedir).map_err(read_error)? {
            let entry = entry.map_err(read_error)?;
            if let Some(name) = self.parse_segment_filename(&entry) {
                files.push((name, entry.path()));
            }
        }
        Ok(files)
    }

    fn parse_segment_filename(&self, entry: &fs::DirEntry) -> Option<SegmentName> {
        if !entry.file_type().ok()?.is_file() {
            return None;
        }
        let file_name = entry.file_name();
        let rest = file_name
            .to_str()?
            .strip_prefix(&self.filename)?
            .strip_prefix('.')?;
        let middle = match &self.filename_suffix {
            Some(suffix) => rest.strip_suffix(suffix.as_str())?.strip_suffix('.')?,
            None => rest,
        };
        let (period, seq) = match (self.rotation, self.max_size.is_some()) {
            (Rotation::Never, false) => return None,
            (Rotation::Never, true) => (None, Some(parse_seq(middle)?)),
            (rotation, false) => (Some(rotation.parse_period(middle)?), None),
            (rotation, true) => {
                let (period, seq) = middle.split_once('.')?;
                (Some(rotation.parse_period(period)?), Some(parse_seq(seq)?))
            }
        };
        Some(SegmentName { period, seq })
    }
}

fn parse_seq(s: &str) -> Option<NonZeroU64> {
    if s.is_empty() || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use tempfile::TempDir;
    use tempfile::tempdir;

    use super::*;

    fn builder_at(
        dir: &TempDir,
        rotation: Rotation,
        now: &str,
    ) -> (RollingFileWriterBuilder, Timestamp) {
        let builder = RollingFileWriterBuilder::new(dir.path(), "my_app")
            .filename_suffix("log")
            .rotation(rotation)
            .timezone(TimeZone::UTC);
        (builder, now.parse().unwrap())
    }

    #[test]
    fn build_anchors_relative_basedir_to_absolute_path() {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        fs::create_dir_all(&target).unwrap();
        let target = fs::canonicalize(target).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("lf-rel-")
            .tempdir_in(&target)
            .unwrap();
        let name = dir.path().file_name().unwrap();
        let rel = if Path::new("target").join(name).is_dir() {
            Path::new("target").join(name).join("logs")
        } else {
            Path::new("../../target").join(name).join("logs")
        };
        assert!(rel.is_relative());

        let writer = RollingFileWriterBuilder::new(&rel, "my_app")
            .rotation(Rotation::Never)
            .build_at(Timestamp::UNIX_EPOCH)
            .unwrap();
        assert!(writer.files.basedir.is_absolute());
        assert!(dir.path().join("logs/my_app").is_file());
    }

    #[test]
    fn fall_back_reuses_the_local_hour_then_rotates_at_its_second_end() {
        let tz = TimeZone::get("America/New_York").unwrap();
        for max_size in [None, NonZeroU64::new(100)] {
            let dir = tempdir().unwrap();
            let mut b = RollingFileWriterBuilder::new(dir.path(), "my_app")
                .filename_suffix("log")
                .rotation(Rotation::Hourly)
                .timezone(tz.clone());
            if let Some(max) = max_size {
                b = b.max_file_size(max);
            }
            let mut writer = b
                .build_at("2025-11-02T01:00:00-04:00".parse().unwrap())
                .unwrap();
            writer
                .write_all_at(b"EDT ", "2025-11-02T01:00:00-04:00".parse().unwrap())
                .unwrap();
            writer
                .write_all_at(b"EST", "2025-11-02T01:00:00-05:00".parse().unwrap())
                .unwrap();
            writer
                .write_all_at(b"later", "2025-11-02T02:00:00-05:00".parse().unwrap())
                .unwrap();

            let (first, second) = if max_size.is_some() {
                ("my_app.2025-11-02-01.1.log", "my_app.2025-11-02-02.1.log")
            } else {
                ("my_app.2025-11-02-01.log", "my_app.2025-11-02-02.log")
            };
            assert_eq!(fs::read(dir.path().join(first)).unwrap(), b"EDT EST");
            assert_eq!(fs::read(dir.path().join(second)).unwrap(), b"later");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        }
    }

    #[test]
    fn revisiting_period_after_pruning_preserves_ascending_sequence_order() {
        let dir = tempdir().unwrap();
        let tz = TimeZone::get("America/New_York").unwrap();
        let mut writer = RollingFileWriterBuilder::new(dir.path(), "my_app")
            .filename_suffix("log")
            .rotation(Rotation::Minutely)
            .timezone(tz)
            .max_file_size(NonZeroU64::new(4).unwrap())
            .max_log_files(NonZeroUsize::new(3).unwrap())
            .build_at("2025-11-02T01:00:00-04:00".parse().unwrap())
            .unwrap();

        // First 01:00 EDT occurrence creates .1 ("aaaa") and .2 ("bb").
        writer
            .write_all_at(b"aaaa", "2025-11-02T01:00:10-04:00".parse().unwrap())
            .unwrap();
        writer
            .write_all_at(b"bb", "2025-11-02T01:00:20-04:00".parse().unwrap())
            .unwrap();
        // Subsequent minutes prune 01-00.1.log while keeping 01-00.2.log.
        writer
            .write_all_at(b"c", "2025-11-02T01:01:00-04:00".parse().unwrap())
            .unwrap();
        writer
            .write_all_at(b"d", "2025-11-02T01:02:00-04:00".parse().unwrap())
            .unwrap();
        assert!(!dir.path().join("my_app.2025-11-02-01-00.1.log").exists());
        assert!(dir.path().join("my_app.2025-11-02-01-00.2.log").exists());

        // Second 01:00 EST occurrence after fall-back exceeds .2's remaining room ("bb" + "eee" >
        // 4) and must allocate .3 rather than recreating .1 out of order.
        writer
            .write_all_at(b"eee", "2025-11-02T01:00:05-05:00".parse().unwrap())
            .unwrap();
        assert!(!dir.path().join("my_app.2025-11-02-01-00.1.log").exists());
        assert_eq!(
            fs::read(dir.path().join("my_app.2025-11-02-01-00.3.log")).unwrap(),
            b"eee"
        );
    }

    #[test]
    fn pruning_keeps_the_active_file_when_the_clock_moves_back() {
        let dir = tempdir().unwrap();
        let future = dir.path().join("my_app.2026-11-27.log");
        let today = dir.path().join("my_app.2026-11-26.log");
        let past = dir.path().join("my_app.2026-11-25.log");
        fs::write(&future, b"future").unwrap();

        let (b, now) = builder_at(&dir, Rotation::Daily, "2026-11-26T05:00:00Z");
        let mut writer = b.max_log_files(NonZeroUsize::MIN).build_at(now).unwrap();
        writer.write_all_at(b"today", now).unwrap();
        assert!(!future.exists());
        assert_eq!(fs::read(&today).unwrap(), b"today");

        fs::write(&past, b"existing ").unwrap();
        writer
            .write_all_at(b"past", "2026-11-25T05:00:00Z".parse().unwrap())
            .unwrap();
        assert_eq!(fs::read(past).unwrap(), b"existing past");
        assert!(!today.exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_rollover_appends_record_and_waits_one_second_before_retrying() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempdir().unwrap();
        let (b, start) = builder_at(&dir, Rotation::Minutely, "2026-11-25T17:00:59Z");
        let mut writer = b.build_at(start).unwrap();
        let initial = dir.path().join("my_app.2026-11-25-17-00.log");
        let blocked = dir.path().join("my_app.2026-11-25-17-02.log");
        writer.write_all_at(b"first ", start).unwrap();

        let permissions = fs::metadata(dir.path()).unwrap().permissions();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let blocker = fs::create_dir(&blocked);
        let fail_at = "2026-11-25T17:02:00Z".parse().unwrap();
        let result = writer.write_all_at(b"failed ", fail_at);
        fs::set_permissions(dir.path(), permissions).unwrap();
        let err = result.unwrap_err();
        let cause = err.source().unwrap().downcast_ref::<io::Error>().unwrap();
        match blocker {
            Ok(()) => fs::remove_dir(&blocked).unwrap(),
            Err(e) => {
                assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
                assert_eq!(cause.kind(), io::ErrorKind::PermissionDenied);
            }
        }
        assert_eq!(fs::read(&initial).unwrap(), b"first failed ");

        writer
            .write_all_at(b"cooldown", "2026-11-25T17:02:00.999Z".parse().unwrap())
            .unwrap();
        assert!(!blocked.exists());

        writer
            .write_all_at(b"retried", "2026-11-25T17:02:01Z".parse().unwrap())
            .unwrap();
        assert_eq!(fs::read(initial).unwrap(), b"first failed cooldown");
        assert_eq!(fs::read(blocked).unwrap(), b"retried");
    }

    #[cfg(unix)]
    #[test]
    fn post_rollover_prune_error_does_not_arm_cooldown_on_new_segment() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempdir().unwrap();
        let old_seg = dir.path().join("my_app.2026-11-25.1.log");
        let precreated_new = dir.path().join("my_app.2026-11-26.1.log");
        fs::write(&precreated_new, b"").unwrap();

        let (b, start) = builder_at(&dir, Rotation::Daily, "2026-11-25T12:00:00Z");
        let mut writer = b
            .max_file_size(NonZeroU64::new(10).unwrap())
            .max_log_files(NonZeroUsize::MIN)
            .build_at(start)
            .unwrap();
        writer.write_all_at(b"old", start).unwrap();
        // Re-create the empty next-day segment after startup pruning removed it.
        fs::write(&precreated_new, b"").unwrap();

        let permissions = fs::metadata(dir.path()).unwrap().permissions();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let next_day: Timestamp = "2026-11-26T00:00:00Z".parse().unwrap();
        let prune_res = writer.write_all_at(b"0123456789", next_day);
        fs::set_permissions(dir.path(), permissions).unwrap();

        // Only non-root environments fail `unlink` in a 0555 directory.
        if let Err(err) = prune_res {
            assert_eq!(
                err.source()
                    .unwrap()
                    .downcast_ref::<io::Error>()
                    .unwrap()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
            assert!(old_seg.exists());
        }
        assert_eq!(fs::read(&precreated_new).unwrap(), b"0123456789");

        // Writing 100ms later must rotate to .2 immediately without waiting for a 1s cooldown.
        writer
            .write_all_at(b"next", "2026-11-26T00:00:00.100Z".parse().unwrap())
            .unwrap();
        assert_eq!(
            fs::read(dir.path().join("my_app.2026-11-26.2.log")).unwrap(),
            b"next"
        );
        assert!(!old_seg.exists());
        assert!(!precreated_new.exists());
    }

    #[test]
    fn timestamp_overflow_reports_calendar_error_after_writing() {
        let dir = tempdir().unwrap();
        let (b, start) = builder_at(&dir, Rotation::Daily, "2026-11-25T00:00:00Z");
        let mut writer = b.build_at(start).unwrap();
        let err = writer
            .write_all_at(b"still here", Timestamp::MAX)
            .unwrap_err();
        assert!(err.source().unwrap().is::<jiff::Error>());
        assert_eq!(
            fs::read(dir.path().join("my_app.2026-11-25.log")).unwrap(),
            b"still here"
        );
    }
}
