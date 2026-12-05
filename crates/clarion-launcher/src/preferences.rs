// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared configuration namespace, now provided by `clarion-xdg`.

pub use clarion_xdg::{clarion_config_dir as config_directory, Environment};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn environment(root: &std::path::Path) -> Environment {
        [(
            "XDG_CONFIG_HOME".into(),
            root.to_string_lossy().into_owned(),
        )]
        .into()
    }

    #[test]
    fn canonical_namespace_is_authoritative_even_for_a_dangling_symlink() {
        let root = tempfile::tempdir().unwrap();
        let env = environment(root.path());
        let legacy = root.path().join("realand-shell");
        fs::create_dir(&legacy).unwrap();
        assert_eq!(config_directory(&env).unwrap(), legacy);
        let canonical = root.path().join("clarion-shell");
        std::os::unix::fs::symlink(root.path().join("missing"), &canonical).unwrap();
        assert_eq!(config_directory(&env).unwrap(), canonical);
    }

    #[test]
    fn relative_xdg_falls_back_only_to_explicit_absolute_home() {
        let env = [("XDG_CONFIG_HOME".into(), "relative".into())].into();
        assert!(config_directory(&env).is_err());
        let env = [
            ("HOME".into(), "/tmp/fixture-home".into()),
            ("XDG_CONFIG_HOME".into(), "relative".into()),
        ]
        .into();
        assert_eq!(
            config_directory(&env).unwrap(),
            std::path::PathBuf::from("/tmp/fixture-home/.config/clarion-shell")
        );
    }
}
