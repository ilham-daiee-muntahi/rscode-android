//! Desktop binary entry point for RSCode.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    rscode_app::run_desktop()
}
