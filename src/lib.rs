/// Where people can support the project.
pub const COFFEE: &str = "https://buymeacoffee.com/hiveledger";

/// Where the project lives.
pub const SOURCE: &str = "https://github.com/rady96/RustyDisk";

pub mod copy;
pub mod charts;
pub mod design;
mod ext4;
pub mod fat32;
pub mod files;
pub mod glass;
pub mod gpt;
pub mod layout;
pub mod maker;
pub mod model;
pub mod ops;
pub mod recover;
pub mod table;
pub mod wim;

#[cfg(windows)]
pub mod apply;
#[cfg(windows)]
pub mod disk;
#[cfg(windows)]
pub mod raw;
#[cfg(windows)]
pub mod rescue;
#[cfg(windows)]
pub mod tools;
#[cfg(windows)]
pub mod vdisk;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(unix)]
pub mod unix;
#[cfg(unix)]
pub use unix as disk;
#[cfg(unix)]
use unix::{self as apply, self as raw};
