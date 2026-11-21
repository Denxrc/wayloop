//! Ядро монолита Wayloop.
//!
//! Содержит базовые типы данных, конфигурацию, протокол IPC,
//! математику геометрии и утилиты атомарного сохранения файлов.

#![forbid(unsafe_code)]

pub mod error;

pub use error::{CoreError, CoreResult};
