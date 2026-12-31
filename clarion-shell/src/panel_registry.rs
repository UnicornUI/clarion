//! In-process panel registry.
//!
//! Every built-in panel (`Panel` in `app.rs`) is described by one
//! [`PanelManifest`]: a stable id, a semantic zone, a lazy view family, the
//! normal-window role (if any) and the side effects an open must run. The
//! registry owns runtime enabled state; `Host::open` checks it before doing
//! any work or creating a `ShellView`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelZone {
    Launcher,
    Bar,
    Dock,
    Desktop,
    Window,
}

/// Top-level presentation family. Content-specific payload rendering stays in
/// `view.rs`; this selects the lazy presenter and menu chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelView {
    Launchpad,
    Window,
    NotificationCenter,
    Menu,
    Popup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PanelWindowRole {
    pub(crate) title: &'static str,
    pub(crate) app_id: &'static str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PanelOpenEffects {
    pub(crate) refresh_catalog: bool,
    pub(crate) ensure_clipboard: bool,
    pub(crate) refresh_facts: bool,
    pub(crate) notifications_opened: bool,
    pub(crate) request_tray_menu: bool,
    pub(crate) load_dock_recents: bool,
}

impl PanelOpenEffects {
    pub(crate) const NONE: Self = Self {
        refresh_catalog: false,
        ensure_clipboard: false,
        refresh_facts: false,
        notifications_opened: false,
        request_tray_menu: false,
        load_dock_recents: false,
    };

    const fn of(
        refresh_catalog: bool,
        ensure_clipboard: bool,
        refresh_facts: bool,
        notifications_opened: bool,
        request_tray_menu: bool,
        load_dock_recents: bool,
    ) -> Self {
        Self {
            refresh_catalog,
            ensure_clipboard,
            refresh_facts,
            notifications_opened,
            request_tray_menu,
            load_dock_recents,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PanelManifest {
    pub(crate) id: &'static str,
    pub(crate) zone: PanelZone,
    pub(crate) view: PanelView,
    pub(crate) window: Option<PanelWindowRole>,
    pub(crate) open_effects: PanelOpenEffects,
}

impl PanelManifest {
    pub(crate) const fn new(
        id: &'static str,
        zone: PanelZone,
        view: PanelView,
        window: Option<PanelWindowRole>,
        open_effects: PanelOpenEffects,
    ) -> Self {
        Self {
            id,
            zone,
            view,
            window,
            open_effects,
        }
    }
}

const PREFERENCES_WINDOW: PanelWindowRole = PanelWindowRole {
    title: "桌面与程序坞",
    app_id: "io.github.clarion.DesktopPreferences",
};

pub(crate) const BUILTIN_MANIFESTS: &[PanelManifest] = &[
    PanelManifest::new(
        "apps",
        PanelZone::Launcher,
        PanelView::Launchpad,
        None,
        PanelOpenEffects::of(true, false, false, false, false, false),
    ),
    PanelManifest::new(
        "spotlight",
        PanelZone::Launcher,
        PanelView::Popup,
        None,
        PanelOpenEffects::of(true, true, false, false, false, false),
    ),
    PanelManifest::new(
        "notifications",
        PanelZone::Bar,
        PanelView::NotificationCenter,
        None,
        PanelOpenEffects::of(false, false, false, true, false, false),
    ),
    PanelManifest::new(
        "controls",
        PanelZone::Bar,
        PanelView::Popup,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "battery",
        PanelZone::Bar,
        PanelView::Popup,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "media",
        PanelZone::Bar,
        PanelView::Popup,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "resources",
        PanelZone::Bar,
        PanelView::Popup,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "preferences",
        PanelZone::Window,
        PanelView::Window,
        Some(PREFERENCES_WINDOW),
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "screenshot",
        PanelZone::Bar,
        PanelView::Popup,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "tray",
        PanelZone::Bar,
        PanelView::Menu,
        None,
        PanelOpenEffects::of(false, false, false, false, true, false),
    ),
    PanelManifest::new(
        "dock",
        PanelZone::Dock,
        PanelView::Menu,
        None,
        PanelOpenEffects::of(false, false, false, false, false, true),
    ),
    PanelManifest::new(
        "dock-trash",
        PanelZone::Dock,
        PanelView::Menu,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "dock-folder",
        PanelZone::Dock,
        PanelView::Menu,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "dock-folder-menu",
        PanelZone::Dock,
        PanelView::Menu,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "dock-overflow",
        PanelZone::Dock,
        PanelView::Menu,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "system",
        PanelZone::Bar,
        PanelView::Menu,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "about",
        PanelZone::Bar,
        PanelView::Popup,
        None,
        PanelOpenEffects::of(false, false, true, false, false, false),
    ),
    PanelManifest::new(
        "info",
        PanelZone::Desktop,
        PanelView::Popup,
        None,
        PanelOpenEffects::NONE,
    ),
    PanelManifest::new(
        "open-with",
        PanelZone::Desktop,
        PanelView::Popup,
        None,
        PanelOpenEffects::NONE,
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelRegistryError {
    EmptyId,
    DuplicateId(&'static str),
}

struct PanelEntry {
    manifest: PanelManifest,
    enabled: bool,
}

#[derive(Default)]
pub(crate) struct PanelRegistry {
    entries: Vec<PanelEntry>,
}

impl PanelRegistry {
    /// Registers every built-in manifest through the public `register` path.
    pub(crate) fn with_builtins() -> Self {
        let mut registry = Self {
            entries: Vec::with_capacity(BUILTIN_MANIFESTS.len()),
        };
        for manifest in BUILTIN_MANIFESTS.iter().copied() {
            registry
                .register(manifest)
                .expect("built-in panel manifests must have unique non-empty ids");
        }
        registry
    }

    pub(crate) fn register(
        &mut self,
        manifest: PanelManifest,
    ) -> Result<(), PanelRegistryError> {
        if manifest.id.is_empty() {
            return Err(PanelRegistryError::EmptyId);
        }
        if self
            .entries
            .iter()
            .any(|entry| entry.manifest.id == manifest.id)
        {
            return Err(PanelRegistryError::DuplicateId(manifest.id));
        }
        self.entries.push(PanelEntry {
            manifest,
            enabled: true,
        });
        Ok(())
    }

    pub(crate) fn manifest(&self, id: &str) -> Option<&PanelManifest> {
        self.entries
            .iter()
            .find(|entry| entry.manifest.id == id)
            .map(|entry| &entry.manifest)
    }

    #[allow(dead_code)] // Registry introspection for tests and future components.
    pub(crate) fn manifests(&self) -> impl Iterator<Item = &PanelManifest> {
        self.entries.iter().map(|entry| &entry.manifest)
    }

    /// Updates the runtime enabled flag. Returns whether `id` exists in the
    /// registry (a repeated set of the same value still returns `true`).
    #[allow(dead_code)] // Used through Host::set_panel_enabled and the registry tests.
    pub(crate) fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.manifest.id == id)
        {
            entry.enabled = enabled;
            true
        } else {
            false
        }
    }

    pub(crate) fn is_enabled(&self, id: &str) -> bool {
        self.entries
            .iter()
            .find(|entry| entry.manifest.id == id)
            .is_some_and(|entry| entry.enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn builtins_are_unique_and_enabled() {
        let registry = PanelRegistry::with_builtins();
        let ids: Vec<_> = registry.manifests().map(|manifest| manifest.id).collect();
        let unique: HashSet<_> = ids.iter().copied().collect();
        assert_eq!(ids.len(), 19);
        assert_eq!(ids.len(), unique.len());
        assert!(ids.contains(&"preferences"));
        assert!(registry.is_enabled("preferences"));
        assert_eq!(registry.manifest("preferences").unwrap().zone, PanelZone::Window);
        assert_eq!(registry.manifest("preferences").unwrap().view, PanelView::Window);
        assert!(registry.manifest("preferences").unwrap().window.is_some());
        assert!(registry.manifest("tray").unwrap().open_effects.request_tray_menu);
        assert!(registry.manifest("about").unwrap().open_effects.refresh_facts);
        assert!(
            registry
                .manifest("spotlight")
                .unwrap()
                .open_effects
                .ensure_clipboard
        );
    }

    #[test]
    fn register_rejects_empty_and_duplicate_ids_without_mutating() {
        let mut registry = PanelRegistry::with_builtins();
        let extra = PanelManifest::new(
            "new-panel",
            PanelZone::Bar,
            PanelView::Popup,
            None,
            PanelOpenEffects::NONE,
        );
        assert_eq!(registry.register(extra), Ok(()));
        assert_eq!(
            registry.register(extra),
            Err(PanelRegistryError::DuplicateId("new-panel"))
        );
        let empty = PanelManifest::new(
            "",
            PanelZone::Bar,
            PanelView::Popup,
            None,
            PanelOpenEffects::NONE,
        );
        assert_eq!(registry.register(empty), Err(PanelRegistryError::EmptyId));
        assert_eq!(registry.manifests().count(), 20);
        assert!(registry.is_enabled("new-panel"));
    }

    #[test]
    fn enable_state_and_unknown_ids_are_explicit() {
        let mut registry = PanelRegistry::with_builtins();
        assert!(registry.set_enabled("battery", false));
        assert!(!registry.is_enabled("battery"));
        assert!(registry.manifest("battery").is_some());
        assert!(registry.set_enabled("battery", false));
        assert!(registry.set_enabled("battery", true));
        assert!(registry.is_enabled("battery"));
        assert!(!registry.set_enabled("missing", true));
        assert!(!registry.is_enabled("missing"));
        assert!(registry.manifest("missing").is_none());
    }
}
