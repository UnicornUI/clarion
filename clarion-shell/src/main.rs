// SPDX-License-Identifier: GPL-3.0-or-later
//! One native desktop, one visual language, one GPUI event loop.
mod app;
mod backend;
mod battery;
mod desktop;
mod desktop_editor;
mod desktop_layout;
mod desktop_icons;
mod desktop_menu;
mod desktop_new_file;
mod dock_folder;
mod dock_motion;
mod file_icons;
mod hotkeys;
mod icons;
mod image_cache;
mod input;
mod mime;
mod polkit;
mod power;
mod preferences;
mod services;
mod startup;
mod system_info;
mod view;
mod wallpaper_surface;
mod wallpapers;

use clap::Parser;

#[derive(Parser, Debug, Clone)]
#[command(version=concat!(env!("CARGO_PKG_VERSION")," (",env!("CLARION_SHELL_REVISION"),")"), about = "Clarion native desktop shell")]
pub struct Options {
    /// Use an ordinary window without observing the real clipboard or D-Bus.
    #[arg(long)]
    pub preview: bool,
    /// Alias for a safe preview with sample data.
    #[arg(long)]
    pub demo: bool,
    /// Compatibility with the desktop service. All outputs share one process.
    #[arg(long, default_value_t = 0)]
    pub monitor: usize,
    #[arg(long, alias = "output")]
    pub output_name: Option<String>,
    /// Diagnostics: close only this process after a bounded interval.
    #[arg(long, value_parser=clap::value_parser!(u64).range(1..=3600))]
    pub quit_after: Option<u64>,
    /// Read configuration and print a capability report without opening windows.
    #[arg(long)]
    pub check: bool,
    #[arg(long)]
    pub no_wallpaper: bool,
}

fn limit_glibc_arenas() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

fn main() -> anyhow::Result<()> {
    limit_glibc_arenas();
    let options = Options::parse();
    if options.check {
        let env = std::env::vars().collect();
        let prefs = preferences::Preferences::load(&env, options.preview || options.demo)?;
        println!(
            "{}",
            serde_json::json!({"toolkit":"gpui", "language":"rust", "design":"macos", "styles":["macos"], "bar_height":prefs.bar_height, "dock_size":prefs.dock_size, "preview":options.preview||options.demo})
        );
        return Ok(());
    }
    app::run(options)
}
