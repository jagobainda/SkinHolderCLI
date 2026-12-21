use std::{fs, thread};

use skinholder_cli::config::{self, Error, Session, Settings};

#[path = "fixtures/profile.rs"]
mod profile;

use profile::Profile;

#[test]
fn defaults_are_safe_and_hours_are_sorted_without_duplicates() {
    let profile = Profile::new();
    assert_eq!(config::load(&profile.paths), Ok(Settings::default()));
    assert_eq!(config::session(&profile.paths), Ok(Session::Missing));

    let saved = config::save_hours(&profile.paths, &[22, 1, 13]).unwrap();
    assert_eq!(saved.hours, [1, 13, 22]);
    assert_eq!(saved.api_url, Settings::default().api_url);
    for hours in [&[1, 1][..], &[0], &[12], &[1, 4, 7, 10, 13, 16, 19, 22, 25]] {
        assert_eq!(
            config::save_hours(&profile.paths, hours),
            Err(Error::InvalidSettings)
        );
        assert_eq!(config::load(&profile.paths), Ok(saved.clone()));
    }

    assert_eq!(
        config::save_hours(&profile.paths, &[]),
        Ok(Settings::default())
    );
}

#[test]
fn corrupt_settings_are_preserved() {
    let profile = Profile::new();
    config::save_hours(&profile.paths, &[1]).unwrap();
    let file = profile.paths.config.join("settings.json");
    for invalid in [
        br#"{"api_url":"https://example.invalid","hours":[22,1]}"#.as_slice(),
        br#"{"api_url":"https://example.invalid","hours":[1,1]}"#,
        br#"{"api_url":"https://example.invalid","hours":[],"extra":null}"#,
        br#"{"api_url":"https://example.invalid"}"#,
        b"\xff",
    ] {
        fs::write(&file, invalid).unwrap();
        assert_eq!(
            config::save_hours(&profile.paths, &[4]),
            Err(Error::InvalidSettings)
        );
        assert_eq!(fs::read(&file).unwrap(), invalid);
    }
    let oversized = vec![b' '; 64 * 1024 + 1];
    fs::write(&file, &oversized).unwrap();
    assert_eq!(config::load(&profile.paths), Err(Error::InvalidSettings));
    assert_eq!(fs::read(&file).unwrap(), oversized);
}

#[test]
fn readers_see_complete_versions_and_a_stale_temporary_file_is_preserved() {
    let profile = Profile::new();
    let temporary = profile
        .paths
        .config
        .join(format!(".settings.json.{}.0.tmp", std::process::id()));
    fs::write(&temporary, b"stale").unwrap();
    config::save_hours(&profile.paths, &[1, 4]).unwrap();

    thread::scope(|scope| {
        let paths = &profile.paths;
        scope.spawn(move || {
            for _ in 0..24 {
                config::save_hours(paths, &[19, 22]).unwrap();
                config::save_hours(paths, &[1, 4]).unwrap();
            }
        });
        for _ in 0..150 {
            let settings = config::load(paths).unwrap();
            assert!(matches!(settings.hours.as_slice(), [1, 4] | [19, 22]));
        }
    });

    assert_eq!(fs::read(temporary).unwrap(), b"stale");
}

#[cfg(unix)]
#[test]
fn unix_profiles_use_private_modes_and_reject_links_or_broad_permissions() {
    use std::{
        os::unix::fs::{MetadataExt, PermissionsExt, symlink},
        process::Command,
    };

    const CHILD_ROOT: &str = "SKINHOLDER_TEST_UNIX_OPEN";
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = std::path::PathBuf::from(root);
        let paths = config::open().unwrap();
        assert_eq!(paths.config, root.join("xdg-config/skinholder-cli"));
        assert_eq!(paths.state, root.join("xdg-state/skinholder-cli"));
        for directory in [&paths.config, &paths.state] {
            assert_eq!(fs::metadata(directory).unwrap().mode() & 0o777, 0o700);
        }
        config::save_hours(&paths, &[1]).unwrap();
        let settings = paths.config.join("settings.json");
        let lock = paths.state.join("token.lock");
        for file in [&settings, &lock] {
            assert_eq!(fs::metadata(file).unwrap().mode() & 0o777, 0o600);
        }
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(config::load(&paths), Err(Error::Storage));
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o600)).unwrap();
        let redirected = paths.config.join("other.json");
        fs::rename(&settings, &redirected).unwrap();
        symlink(&redirected, &settings).unwrap();
        assert_eq!(config::load(&paths), Err(Error::Storage));
        fs::remove_file(&settings).unwrap();
        fs::hard_link(&redirected, &settings).unwrap();
        assert_eq!(config::load(&paths), Err(Error::Storage));
        fs::set_permissions(&paths.state, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(config::open(), Err(Error::Storage));
        return;
    }

    let profile = Profile::new();
    let root = profile
        .paths
        .config
        .parent()
        .unwrap()
        .canonicalize()
        .unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "unix_profiles_use_private_modes_and_reject_links_or_broad_permissions",
        ])
        .env(CHILD_ROOT, &root)
        .env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .env("XDG_STATE_HOME", root.join("xdg-state"))
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}
