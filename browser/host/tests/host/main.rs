//! The program with the real Chromium, without any window.
//!
//! `node browser/build.mjs --test` runs these. They load pages only from this machine.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod calls;
mod capture;
mod clearing;
#[cfg(target_os = "linux")]
mod clipboard;
mod document;
mod dragging;
mod input;
mod life;
mod pages;
mod partitions;
mod permissions;
mod picking;
mod program;
mod proxies;
mod safety;
mod window;
