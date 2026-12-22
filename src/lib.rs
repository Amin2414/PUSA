//! PickUsSomeApp (PUSA) Rust port.
//!
//! The modules mirror the original Python files:
//! - `core`      <- pma_core.py
//! - `tap`       <- the reverse_tap half of skill_unpack.py
//! - `unpack`    <- skill_unpack.py
//! - `capture`   <- skill_capture.py
//! - `nsi`       <- build_nsi.py (replaced by `setup`)
//! - `setup`     <- Rust setup builder (replaces NSIS)
//! - `icon`      <- the Win32 icon extraction in app.py
//! - `app`       <- the tkinter UI in app.py

pub mod app;
pub mod autoruns;
pub mod backup;
pub mod capture;
pub mod core;
pub mod extract;
pub mod file_assoc;
pub mod gpu;
pub mod i18n;
pub mod icon;
pub mod icon_embed;
pub mod leftovers;
pub mod maintenance;
pub mod progress;
pub mod protection;
pub mod settings;
pub mod setup;
pub mod shell_open;
pub mod store;
pub mod tap;
pub mod theme;
pub mod unpack;
pub mod update;

pub use pusa_shared;
