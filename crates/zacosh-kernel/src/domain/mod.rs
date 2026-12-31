//! 공유 커널의 도메인 계층.

pub mod exit_status;

pub use exit_status::ExitStatus;
pub mod account;
pub mod calendar;
pub mod coarse_clock;
pub mod descriptor;
pub mod devices;
pub mod io_text;
pub mod links;
pub mod mounts;
pub mod pack;
pub mod pattern;
pub mod permission;
pub mod procfs;
pub mod protected;
pub mod raw_bytes;
pub mod regex;
pub mod terminal;
pub mod vpath;
pub mod width;
pub mod zonefile;
