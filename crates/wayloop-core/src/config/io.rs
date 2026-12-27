//! Configuration file templates and atomic persistence helpers.

use super::{Config, ResolvedLanguage};
use crate::error::{CoreError, CoreResult};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static CONFIG_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Result of attempting to write the default configuration file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigInitOutcome {
    /// A new configuration file was created at the returned path.
    Created(PathBuf),
    /// An existing configuration file was preserved because `overwrite` was `false`.
    AlreadyExists(PathBuf),
    /// An existing configuration file was overwritten because `overwrite` was `true`.
    Overwritten(PathBuf),
}

/// Default English `config.toml` template containing all supported and reserved sections.
const DEFAULT_CONFIG_TEMPLATE_EN: &str = include_str!("templates/en.toml");

/// Default Russian `config.toml` template containing all supported and reserved sections.
const DEFAULT_CONFIG_TEMPLATE_RU: &str = include_str!("templates/ru.toml");

/// Returns the commented default `config.toml` template for the resolved language.
pub fn default_config_template(lang: ResolvedLanguage) -> &'static str {
    match lang {
        ResolvedLanguage::En => DEFAULT_CONFIG_TEMPLATE_EN,
        ResolvedLanguage::Ru => DEFAULT_CONFIG_TEMPLATE_RU,
    }
}

const MAX_CONFIG_TEMP_ATTEMPTS: usize = 64;

fn create_unique_temp_config(parent: &Path, prefix: &str) -> CoreResult<(PathBuf, fs::File)> {
    for attempt in 0..MAX_CONFIG_TEMP_ATTEMPTS {
        let counter = CONFIG_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!("{}_{}_{}.tmp", prefix, std::process::id(), counter));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp_path)
        {
            Ok(file) => return Ok((temp_path, file)),
            Err(err)
                if err.kind() == std::io::ErrorKind::AlreadyExists
                    && attempt + 1 < MAX_CONFIG_TEMP_ATTEMPTS => {}
            Err(err) => {
                return Err(CoreError::Io {
                    context: format!("creating temporary config file {:?}", temp_path),
                    source: err,
                });
            }
        }
    }
    Err(CoreError::Storage(
        "Exhausted retries creating temporary configuration file".to_string(),
    ))
}

/// Atomically writes the default configuration template to `path` with mode `0600`.
pub fn write_default_config(
    path: &Path,
    lang: ResolvedLanguage,
    overwrite: bool,
) -> CoreResult<ConfigInitOutcome> {
    if !overwrite && path.exists() {
        return Ok(ConfigInitOutcome::AlreadyExists(path.to_path_buf()));
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|err| CoreError::Io {
            context: format!("creating configuration directory {:?}", parent),
            source: err,
        })?;
    }

    let (temp_path, mut file) = create_unique_temp_config(parent, ".wayloop_cfg_tmp")?;

    file.write_all(default_config_template(lang).as_bytes())
        .map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("writing temporary config file {:?}", temp_path),
                source: err,
            }
        })?;

    file.sync_all().map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        CoreError::Io {
            context: format!("flushing temporary config file {:?}", temp_path),
            source: err,
        }
    })?;

    if overwrite {
        let existed = path.exists();
        fs::rename(&temp_path, path).map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("replacing config file {:?} from {:?}", path, temp_path),
                source: err,
            }
        })?;
        return if existed {
            Ok(ConfigInitOutcome::Overwritten(path.to_path_buf()))
        } else {
            Ok(ConfigInitOutcome::Created(path.to_path_buf()))
        };
    }

    match rustix::fs::renameat_with(
        rustix::fs::CWD,
        &temp_path,
        rustix::fs::CWD,
        path,
        rustix::fs::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => Ok(ConfigInitOutcome::Created(path.to_path_buf())),
        Err(rustix::io::Errno::EXIST) => {
            let _ = fs::remove_file(&temp_path);
            Ok(ConfigInitOutcome::AlreadyExists(path.to_path_buf()))
        }
        Err(rustix::io::Errno::NOSYS | rustix::io::Errno::INVAL | rustix::io::Errno::OPNOTSUPP) => {
            match fs::hard_link(&temp_path, path) {
                Ok(()) => {
                    let _ = fs::remove_file(&temp_path);
                    Ok(ConfigInitOutcome::Created(path.to_path_buf()))
                }
                Err(link_err) if link_err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = fs::remove_file(&temp_path);
                    Ok(ConfigInitOutcome::AlreadyExists(path.to_path_buf()))
                }
                Err(link_err) => {
                    let _ = fs::remove_file(&temp_path);
                    Err(CoreError::Io {
                        context: format!("linking default config {:?} -> {:?}", temp_path, path),
                        source: link_err,
                    })
                }
            }
        }
        Err(err) => {
            let _ = fs::remove_file(&temp_path);
            Err(CoreError::Io {
                context: format!("publishing default config {:?} -> {:?}", temp_path, path),
                source: err.into(),
            })
        }
    }
}

/// Ensures a default `config.toml` exists at the user's config path without overwriting existing files.
/// Returns `Ok(Some(path))` if a new file was created, or `Ok(None)` if it already existed or no config path is available.
pub fn ensure_default_config_exists(lang: ResolvedLanguage) -> CoreResult<Option<PathBuf>> {
    let Some(path) = Config::default_config_path() else {
        return Ok(None);
    };
    if path.exists() {
        return Ok(None);
    }
    match write_default_config(&path, lang, false)? {
        ConfigInitOutcome::Created(created) => Ok(Some(created)),
        ConfigInitOutcome::AlreadyExists(_) | ConfigInitOutcome::Overwritten(_) => Ok(None),
    }
}

impl Config {
    /// Loads configuration from a TOML format string.
    pub fn from_toml(content: &str) -> CoreResult<Self> {
        toml::from_str(content).map_err(|err| CoreError::Config(err.to_string()))
    }

    /// Loads configuration from the specified file path.
    pub fn load_from_path(path: &Path) -> CoreResult<Self> {
        let content = std::fs::read_to_string(path).map_err(|err| CoreError::Io {
            context: format!("reading configuration file {:?}", path),
            source: err,
        })?;
        Self::from_toml(&content)
    }

    /// Loads configuration from `path`, returning `Ok(Config::default())` only when the file
    /// genuinely does not exist. Permission, I/O, and parse errors are propagated so callers
    /// never silently revert security settings (such as `offline_only`) on `EACCES`.
    pub fn load_from_path_or_default(path: &Path) -> CoreResult<Self> {
        let exists = path.try_exists().map_err(|err| CoreError::Io {
            context: format!("checking configuration file {:?}", path),
            source: err,
        })?;
        if exists {
            Self::load_from_path(path)
        } else {
            Ok(Self::default())
        }
    }

    /// Loads configuration from the default path (`~/.config/wayloop/config.toml`),
    /// returning `Ok(Config::default())` if the file does not exist, and propagating
    /// parse or I/O errors if the file exists or cannot be inspected.
    pub fn load() -> CoreResult<Self> {
        if let Some(path) = Self::default_config_path() {
            return Self::load_from_path_or_default(&path);
        }
        Ok(Self::default())
    }

    /// Loads configuration from the default path (`~/.config/wayloop/config.toml`),
    /// falling back to defaults if the file does not exist or fails to load.
    pub fn load_or_default() -> Self {
        match Self::load() {
            Ok(config) => config,
            Err(err) => {
                let path = Self::default_config_path();
                tracing::error!(
                    path = ?path,
                    error = %err,
                    "Failed to load configuration file; falling back to defaults"
                );
                Self::default()
            }
        }
    }

    /// Atomically saves the current configuration to `path` with mode `0600`.
    pub fn save_to_path(&self, path: &Path) -> CoreResult<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|err| CoreError::Io {
                context: format!("creating configuration directory {:?}", parent),
                source: err,
            })?;
        }

        let body = toml::to_string_pretty(self)
            .map_err(|err| CoreError::Serialization(format!("serializing config TOML: {}", err)))?;
        let content = format!(
            "# Wayloop configuration (saved from overlay settings)\n\n{}",
            body
        );

        let (temp_path, mut file) = create_unique_temp_config(parent, ".wayloop_cfg_save")?;

        file.write_all(content.as_bytes()).map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("writing temporary config file {:?}", temp_path),
                source: err,
            }
        })?;

        file.sync_all().map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("flushing temporary config file {:?}", temp_path),
                source: err,
            }
        })?;

        fs::rename(&temp_path, path).map_err(|err| {
            let _ = fs::remove_file(&temp_path);
            CoreError::Io {
                context: format!("replacing config file {:?} from {:?}", path, temp_path),
                source: err,
            }
        })?;

        Ok(())
    }

    /// Atomically saves the current configuration to the default user config path.
    pub fn save_to_default_path(&self) -> CoreResult<PathBuf> {
        let path = Self::default_config_path().ok_or_else(|| {
            CoreError::Config(
                "Could not determine configuration directory (HOME and XDG_CONFIG_HOME are unset)"
                    .to_string(),
            )
        })?;
        self.save_to_path(&path)?;
        Ok(path)
    }

    /// Returns the default path to the configuration file.
    pub fn default_config_path() -> Option<PathBuf> {
        if let Ok(xdg_config) = std::env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg_config.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed).join("wayloop").join("config.toml"));
            }
        }
        std::env::var("HOME").ok().map(|home| {
            PathBuf::from(home)
                .join(".config")
                .join("wayloop")
                .join("config.toml")
        })
    }
}
