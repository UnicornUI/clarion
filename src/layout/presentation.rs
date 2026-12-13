//! Window arrangement policy.
//!
//! A workspace always owns its tiles, focus and MRU state; its `TilingMode`
//! decides the column algorithm. The arrangement policy decides what the user
//! sees and which parts of the screen accept input. Stage Manager is a
//! workspace rail overlay and does not change this policy: every workspace
//! presents every tile using its own tiling mode.
//!
//! New arrangements extend [`Arrangement`] and the methods on
//! [`WindowPolicy`], then build their policy in
//! [`Layout::active_arrangement`](super::Layout::active_arrangement). Input
//! code asks the policy instead of checking configuration flags directly.

use clarion_ipc::TilingMode;

/// How a workspace presents its windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrangement {
    /// The workspace's tiling mode owns the screen.
    #[default]
    Tiling,
}

/// The active arrangement plus the tiling algorithm that backs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPolicy {
    pub arrangement: Arrangement,
    pub tiling: TilingMode,
}

impl WindowPolicy {
    pub fn collects_hidden_windows(self) -> bool {
        false
    }

    pub fn hidden_rects_consume_input(self) -> bool {
        false
    }

    pub fn desktop_accepts_input(self) -> bool {
        true
    }
}
