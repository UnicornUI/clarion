// SPDX-License-Identifier: GPL-3.0-or-later
//! Icon theme selection, GTK settings and artwork resolution.

pub mod cursor;
pub mod families;
pub mod icon;
pub mod settings;

pub use icon::{IconPolicy, IconResolver};
pub use settings::{configured_icon_theme, gtk_value, icon_theme_exists, set_gtk_value, variant};
