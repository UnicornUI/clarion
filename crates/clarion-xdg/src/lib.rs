// SPDX-License-Identifier: GPL-3.0-or-later
//! XDG conventions, safe configuration IO and validated cache envelopes.

use std::collections::HashMap;

pub mod cache;
pub mod dirs;
pub mod files;
pub mod ini;

pub type Environment = HashMap<String, String>;

pub use dirs::{clarion_cache_dir, clarion_config_dir, clarion_state_dir, PlatformDirs, UserDirs};
pub use files::{read_bounded, read_text_bounded, write_atomic};
