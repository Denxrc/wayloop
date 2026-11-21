//! Подсистема атомарного сохранения файлов скриншотов с защитой от перезаписи и path traversal.

use crate::error::{CoreError, CoreResult};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Проверяет и очищает имя файла от опасных последовательностей (path traversal).
pub fn sanitize_filename(name: &str) -> CoreResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::PathSecurity(
            "Имя файла не может быть пустым".to_string(),
        ));
    }

    if trimmed.contains('\0') {
        return Err(CoreError::PathSecurity(
            "Имя файла содержит недопустимый нулевой байт".to_string(),
        ));
    }

    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err(CoreError::PathSecurity(format!(
            "Обнаружена попытка path traversal в имени файла: '{}'",
            trimmed
        )));
    }

    // Имя файла не должно быть только точками
    if trimmed.chars().all(|c| c == '.') {
        return Err(CoreError::PathSecurity(
            "Имя файла не может состоять только из точек".to_string(),
        ));
    }

    Ok(trimmed.to_string())
}

/// Разбивает имя файла на базовую часть и расширение.
pub fn split_filename(filename: &str) -> (&str, Option<&str>) {
    match filename.rfind('.') {
        Some(idx) if idx > 0 && idx < filename.len() - 1 => {
            (&filename[..idx], Some(&filename[idx + 1..]))
        }
        _ => (filename, None),
    }
}

/// Находит свободное имя файла в целевом каталоге, добавляя суффикс `_1`, `_2` при коллизиях.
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
        counter += 1;
    }
}

/// Простая структура даты и времени UTC для форматирования имен файлов.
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
    /// Получает текущее время UTC.
    pub fn now_utc() -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self::from_unix_secs(secs)
    }

    /// Преобразует unix timestamp (секунды) в компоненты календаря.
    pub fn from_unix_secs(secs: u64) -> Self {
        let second = (secs % 60) as u32;
        let total_minutes = secs / 60;
        let minute = (total_minutes % 60) as u32;
        let total_hours = total_minutes / 60;
        let hour = (total_hours % 24) as u32;
        let mut total_days = (total_hours / 24) as i64;

        // Алгоритм григорианского календаря (начиная с 1970-01-01)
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

    /// Форматирует имя файла по шаблону со спецификаторами `%Y`, `%m`, `%d`, `%H`, `%M`, `%S`.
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

/// Атомарно сохраняет байты изображения на диск с правами `0600` во временный файл и последующим `rename`.
pub fn save_image_atomically(
    dir: &Path,
    filename_template: &str,
    data: &[u8],
) -> CoreResult<PathBuf> {
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|err| CoreError::Io {
            context: format!("создание каталога сохранения {:?}", dir),
            source: err,
        })?;
    }

    let dt = SimpleDateTime::now_utc();
    let raw_filename = dt.format(filename_template);
    let safe_filename = sanitize_filename(&raw_filename)?;
    let target_path = resolve_unique_target_path(dir, &safe_filename);

    let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!(".wayloop_tmp_{}_{}.tmp", std::process::id(), counter);
    let temp_path = dir.join(&temp_name);

    // Создаем временный файл с правами 0600 (доступен строго владельцу)
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp_path)
        .map_err(|err| CoreError::Io {
            context: format!("создание временного файла {:?}", temp_path),
            source: err,
        })?;

    use std::io::Write;
    file.write_all(data).map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        CoreError::Io {
            context: format!("запись данных во временный файл {:?}", temp_path),
            source: err,
        }
    })?;

    file.sync_all().map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        CoreError::Io {
            context: format!("сброс кэша (fsync) для {:?}", temp_path),
            source: err,
        }
    })?;

    // Атомарное перемещение внутри одной файловой системы
    fs::rename(&temp_path, &target_path).map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        CoreError::Io {
            context: format!(
                "атомарное переименование {:?} -> {:?}",
                temp_path, target_path
            ),
            source: err,
        }
    })?;

    Ok(target_path)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_filename_valid() {
        assert_eq!(
            sanitize_filename("wayloop_2026-11-21.png").expect("Валидное имя файла"),
            "wayloop_2026-11-21.png"
        );
    }

    #[test]
    fn test_sanitize_filename_path_traversal() {
        assert!(sanitize_filename("../../etc/shadow").is_err());
        assert!(sanitize_filename("/etc/passwd").is_err());
        assert!(sanitize_filename("sub/dir/image.png").is_err());
        assert!(sanitize_filename("..").is_err());
        assert!(sanitize_filename("...").is_err());
        assert!(sanitize_filename("").is_err());
        assert!(sanitize_filename("image\0.png").is_err());
    }

    #[test]
    fn test_datetime_formatting() {
        let dt = SimpleDateTime {
            year: 2026,
            month: 11,
            day: 21,
            hour: 18,
            minute: 45,
            second: 30,
        };
        let formatted = dt.format("wayloop_%Y-%m-%d_%H-%M-%S.png");
        assert_eq!(formatted, "wayloop_2026-11-21_18-45-30.png");
    }

    #[test]
    fn test_resolve_unique_target_path() {
        let temp_dir = std::env::temp_dir().join(format!("wayloop_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&temp_dir);

        let file1 = temp_dir.join("test.png");
        fs::write(&file1, b"first").expect("Создание первого файла");

        let resolved = resolve_unique_target_path(&temp_dir, "test.png");
        assert_eq!(resolved, temp_dir.join("test_1.png"));

        fs::write(&resolved, b"second").expect("Создание второго файла");
        let resolved_2 = resolve_unique_target_path(&temp_dir, "test.png");
        assert_eq!(resolved_2, temp_dir.join("test_2.png"));

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_save_image_atomically() {
        let temp_dir = std::env::temp_dir().join(format!("wayloop_atomic_{}", std::process::id()));
        let data = b"PNG_TEST_IMAGE_DATA_BYTES";

        let path = save_image_atomically(&temp_dir, "shot_%Y.png", data)
            .expect("Сохранение должно пройти успешно");

        assert!(path.exists());
        let read_data = fs::read(&path).expect("Чтение файла");
        assert_eq!(read_data, data);

        // Проверка прав 0600
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(&path).expect("Метаданные файла");
        assert_eq!(meta.mode() & 0o777, 0o600);

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
