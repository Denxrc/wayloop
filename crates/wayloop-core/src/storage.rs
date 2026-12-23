//! Atomic screenshot storage subsystem with overwrite and path traversal protection.

use crate::error::{CoreError, CoreResult};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Sanitizes filename against path traversal and dangerous characters.
pub fn sanitize_filename(name: &str) -> CoreResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::PathSecurity(
            "Filename cannot be empty".to_string(),
        ));
    }

    if trimmed.contains('\0') {
        return Err(CoreError::PathSecurity(
            "Filename contains invalid null byte".to_string(),
        ));
    }

    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err(CoreError::PathSecurity(format!(
            "Path traversal sequence detected in filename: '{}'",
            trimmed
        )));
    }

    // Filename must not consist solely of dots
    if trimmed.chars().all(|c| c == '.') {
        return Err(CoreError::PathSecurity(
            "Filename cannot consist solely of dots".to_string(),
        ));
    }

    Ok(trimmed.to_string())
}

/// Splits a filename into base stem and optional extension.
pub fn split_filename(filename: &str) -> (&str, Option<&str>) {
    match filename.rfind('.') {
        Some(idx) if idx > 0 && idx < filename.len() - 1 => {
            (&filename[..idx], Some(&filename[idx + 1..]))
        }
        _ => (filename, None),
    }
}

/// Resolves an unused unique file path in the target directory by appending `_1`, `_2` on collision.
pub fn resolve_unique_target_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }

    let (stem, ext_opt) = split_filename(filename);
    let mut counter: u32 = 1;

    loop {
        let new_name = match ext_opt {
            Some(ext) => format!("{}_{}.{}", stem, counter, ext),
            None => format!("{}_{}", stem, counter),
        };
        let path = dir.join(&new_name);
        if !path.exists() {
            return path;
        }
        match counter.checked_add(1) {
            Some(next) => counter = next,
            None => return path,
        }
    }
}

fn candidate_path_for_counter(dir: &Path, safe_filename: &str, counter: u32) -> PathBuf {
    if counter == 0 {
        return dir.join(safe_filename);
    }
    let (stem, ext_opt) = split_filename(safe_filename);
    let name = match ext_opt {
        Some(ext) => format!("{}_{}.{}", stem, counter, ext),
        None => format!("{}_{}", stem, counter),
    };
    dir.join(name)
}

/// Simple UTC calendar date and time structure for filename formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimpleDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl SimpleDateTime {
    /// Obtains the current UTC system time.
    pub fn now_utc() -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self::from_unix_secs(secs)
    }

    /// Converts unix timestamp seconds into calendar date and time components.
    pub fn from_unix_secs(secs: u64) -> Self {
        let second = (secs % 60) as u32;
        let total_minutes = secs / 60;
        let minute = (total_minutes % 60) as u32;
        let total_hours = total_minutes / 60;
        let hour = (total_hours % 24) as u32;
        let mut total_days = (total_hours / 24) as i64;

        // Gregorian calendar calculation starting from 1970-01-01
        let mut year = 1970;
        loop {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            let days_in_year = if leap { 366 } else { 365 };
            if total_days < days_in_year {
                break;
            }
            total_days -= days_in_year;
            year += 1;
        }

        let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
        let days_in_months = [
            31,
            if leap { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ];

        let mut month = 1;
        for &days in &days_in_months {
            if total_days < days as i64 {
                break;
            }
            total_days -= days as i64;
            month += 1;
        }

        let day = (total_days + 1) as u32;

        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    /// Formats filename using `%Y`, `%m`, `%d`, `%H`, `%M`, `%S` specifiers.
    pub fn format(&self, template: &str) -> String {
        template
            .replace("%Y", &format!("{:04}", self.year))
            .replace("%m", &format!("{:02}", self.month))
            .replace("%d", &format!("{:02}", self.day))
            .replace("%H", &format!("{:02}", self.hour))
            .replace("%M", &format!("{:02}", self.minute))
            .replace("%S", &format!("{:02}", self.second))
    }
}

/// Atomically saves image bytes to disk with mode 0600 via temp file and rename.
pub fn save_image_atomically(
    dir: &Path,
    filename_template: &str,
    data: &[u8],
) -> CoreResult<PathBuf> {
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|err| CoreError::Io {
            context: format!("creating save directory {:?}", dir),
            source: err,
        })?;
    }

    let dt = SimpleDateTime::now_utc();
    let raw_filename = dt.format(filename_template);
    let safe_filename = sanitize_filename(&raw_filename)?;

    let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!(".wayloop_tmp_{}_{}.tmp", std::process::id(), counter);
    let temp_path = dir.join(&temp_name);

    // Create temporary file with mode 0600 (owner read/write only)
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp_path)
        .map_err(|err| CoreError::Io {
            context: format!("creating temporary file {:?}", temp_path),
            source: err,
        })?;

    use std::io::Write;
    file.write_all(data).map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        CoreError::Io {
            context: format!("writing data to temporary file {:?}", temp_path),
            source: err,
        }
    })?;

    file.sync_all().map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        CoreError::Io {
            context: format!("flushing cache (fsync) for {:?}", temp_path),
            source: err,
        }
    })?;

    // Atomically publish without overwriting existing files (prevents TOCTOU data loss).
    let mut suffix_counter: u32 = 0;
    let target_path = loop {
        let candidate = candidate_path_for_counter(dir, &safe_filename, suffix_counter);
        match rustix::fs::renameat_with(
            rustix::fs::CWD,
            &temp_path,
            rustix::fs::CWD,
            &candidate,
            rustix::fs::RenameFlags::NOREPLACE,
        ) {
            Ok(()) => break candidate,
            Err(rustix::io::Errno::EXIST) => {
                suffix_counter = suffix_counter.checked_add(1).ok_or_else(|| {
                    let _ = fs::remove_file(&temp_path);
                    CoreError::Storage("Too many filename collisions".to_string())
                })?;
            }
            Err(
                rustix::io::Errno::NOSYS | rustix::io::Errno::INVAL | rustix::io::Errno::OPNOTSUPP,
            ) => {
                // Fallback for filesystems without RENAME_NOREPLACE: link(2) fails atomically on EEXIST.
                match fs::hard_link(&temp_path, &candidate) {
                    Ok(()) => {
                        let _ = fs::remove_file(&temp_path);
                        break candidate;
                    }
                    Err(link_err) if link_err.kind() == std::io::ErrorKind::AlreadyExists => {
                        suffix_counter = suffix_counter.checked_add(1).ok_or_else(|| {
                            let _ = fs::remove_file(&temp_path);
                            CoreError::Storage("Too many filename collisions".to_string())
                        })?;
                    }
                    Err(link_err)
                        if link_err.kind() == std::io::ErrorKind::Unsupported
                            || link_err.kind() == std::io::ErrorKind::PermissionDenied =>
                    {
                        if candidate.exists() {
                            suffix_counter = suffix_counter.checked_add(1).ok_or_else(|| {
                                let _ = fs::remove_file(&temp_path);
                                CoreError::Storage("Too many filename collisions".to_string())
                            })?;
                            continue;
                        }
                        fs::rename(&temp_path, &candidate).map_err(|err| {
                            let _ = fs::remove_file(&temp_path);
                            CoreError::Io {
                                context: format!(
                                    "atomic rename {:?} -> {:?}",
                                    temp_path, candidate
                                ),
                                source: err,
                            }
                        })?;
                        break candidate;
                    }
                    Err(link_err) => {
                        let _ = fs::remove_file(&temp_path);
                        return Err(CoreError::Io {
                            context: format!(
                                "linking temporary file {:?} -> {:?}",
                                temp_path, candidate
                            ),
                            source: link_err,
                        });
                    }
                }
            }
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                return Err(CoreError::Io {
                    context: format!("atomic rename {:?} -> {:?}", temp_path, candidate),
                    source: err.into(),
                });
            }
        }
    };

    Ok(target_path)
}

#[cfg(test)]
#[path = "storage_test.rs"]
mod tests;
