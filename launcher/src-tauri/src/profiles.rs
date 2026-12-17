//! Named and shareable settings profiles, adapted from @kenmadev's PR #521.
//! The active settings remain usable by the existing launcher and game.

use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    config::{Config, LaunchOptions, SettingsProfile},
    settings::{self, Values},
};

#[derive(Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub(crate) enum Action {
    Create(String),
    Import(PathBuf),
    Rename(String),
    Select(String),
    Delete,
}

const MAX_PROFILE_BYTES: u64 = 256 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProfileFile {
    name: String,
    #[serde(deserialize_with = "portable_launch")]
    launch: LaunchOptions,
    #[serde(deserialize_with = "unique_fields")]
    settings: Values,
}

// Reject ambiguous objects instead of silently keeping only the last value.
fn unique_fields<'de, D, V>(input: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: serde::Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Fields<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> serde::de::Visitor<'de> for Fields<V> {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("unique profile fields")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if fields.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate profile field"));
                }
            }
            Ok(fields)
        }
    }
    input.deserialize_map(Fields(std::marker::PhantomData))
}

// Saved launcher configs intentionally tolerate unknown and legacy fields.
// Shared files accept only current keys, even with ds_input's flattened serde adapter.
fn portable_launch<'de, D: serde::Deserializer<'de>>(input: D) -> Result<LaunchOptions, D::Error> {
    use serde::de::Error;
    use serde_json::Value;
    let mut fields = unique_fields::<_, Value>(input)?;
    for local_key in [
        "mfgUnlocker",
        "ultimateEdition",
        "viceCityPack",
        "gameLanguage",
        "disableNativeMods",
        "autoMinimize",
        "gpuCrashDiagnostics",
    ] {
        fields.remove(local_key);
    }
    let schema = serde_json::to_value(LaunchOptions::default()).map_err(D::Error::custom)?;
    if fields.keys().any(|key| schema.get(key).is_none())
        || fields.get("dsInput").is_some_and(|mode| !mode.is_string())
    {
        return Err(D::Error::custom("invalid launch field"));
    }
    serde_json::from_value(Value::Object(fields.into_iter().collect())).map_err(D::Error::custom)
}

fn read_profile(path: &Path) -> Result<ProfileFile> {
    let file = fs::File::open(path)?;
    ensure!(file.metadata()?.is_file(), "invalid-profile");
    let mut bytes = Vec::new();
    file.take(MAX_PROFILE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_PROFILE_BYTES, "invalid-profile");
    let json = std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}');
    ensure!(json.trim_start().starts_with('{'), "invalid-profile");
    Ok(serde_json::from_str(json)?)
}

fn validate_selection(config: &Config) -> Result<()> {
    config.validate()?;
    // The local config also accepts historical values. New profiles use the
    // same choices and numeric limits as the current settings controls.
    let launch = &config.launch;
    ensure!(
        launch.rt == "hardware"
            && matches!(
                launch.ds_trigger_strength.as_str(),
                "strong" | "medium" | "weak" | "off"
            )
            && matches!(
                launch.ds_lightbar.as_str(),
                "dynamic" | "off" | "blue" | "red" | "amber" | "magenta" | "white"
            )
            && launch
                .kept_mips_mb
                .is_none_or(|amount| (1..=(u64::MAX >> 20)).contains(&amount)),
        "invalid-profile"
    );
    Ok(())
}

fn valid_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && name.chars().count() <= 40 && !name.contains(char::is_control),
        "profile-name"
    );
    Ok(())
}

fn available_name<'a>(config: &Config, name: &'a str) -> Result<&'a str> {
    let name = name.trim();
    valid_name(name)?;
    let folded = name.to_lowercase();
    ensure!(
        !name.eq_ignore_ascii_case("Default")
            && !std::iter::once(&config.active_profile)
                .chain(config.profiles.keys())
                .any(|existing| existing.to_lowercase() == folded),
        "profile-duplicate"
    );
    Ok(name)
}

// The PS5 Pro preset's backup is bound to the profile it was taken in, so it
// is never restored into another. Profile names can be used again, so no edit
// may leave a backup under a name that no longer holds its settings.ini.
pub(crate) fn edit(base: &Path, config: Config, action: Action) -> Result<(Config, Values)> {
    let previous = config.active_profile.clone();
    let dir = if config.paths.data_dir.as_os_str().is_empty() {
        None
    } else {
        crate::config::data_dir(&config.paths.data_dir).ok()
    };
    let Some(dir) = dir else {
        return change(base, config, action);
    };
    match &action {
        // Another profile's settings replace settings.ini: the backup goes
        // first, and a backup that cannot be removed stops the change. A
        // change that fails (an invalid import) leaves the profile, so its
        // backup is put back.
        Action::Select(_) | Action::Import(_) | Action::Delete => {
            let saved = settings::take_settings_backup(&dir)?;
            let result = change(base, config, action);
            if result.is_err()
                && let Some(bytes) = saved
                && let Err(error) = settings::reinstate_settings_backup(&dir, &bytes)
            {
                eprintln!("PS5 Pro preset backup after a failed profile change: {error:#}");
            }
            result
        }
        // A rename frees the old name: the backup moves first and moves back
        // if the rename fails.
        Action::Rename(name) => {
            let to = name.trim().to_owned();
            settings::move_settings_backup(&dir, &previous, &to)?;
            let result = change(base, config, action);
            if result.is_err() {
                let back = settings::move_settings_backup(&dir, &to, &previous)
                    .or_else(|_| settings::discard_settings_backup(&dir));
                if let Err(error) = back {
                    eprintln!("PS5 Pro preset backup after a failed rename: {error:#}");
                }
            }
            result
        }
        // A copy keeps the old profile with the same settings.ini, so a backup
        // left under its name if the move fails still belongs to it.
        Action::Create(_) => {
            let (config, values) = change(base, config, action)?;
            if let Err(error) = settings::move_settings_backup(&dir, &previous, &config.active_profile) {
                eprintln!("PS5 Pro preset backup after copying a profile: {error:#}");
            }
            Ok((config, values))
        }
    }
}

fn change(base: &Path, mut config: Config, action: Action) -> Result<(Config, Values)> {
    let path = if config.paths.data_dir.as_os_str().is_empty() {
        None
    } else {
        Some(settings::path(&crate::config::data_dir(
            &config.paths.data_dir,
        )?))
    };
    let original = match &path {
        Some(path) => match fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).with_context(|| format!("Reading {}", path.display())),
        },
        None => None,
    };
    let mut values = settings::parse(original.as_deref().unwrap_or_default());
    let switch = |config: &mut Config, name| {
        let outgoing = std::mem::replace(&mut config.active_profile, name);
        if outgoing != "Default" {
            config.profiles.insert(
                outgoing,
                SettingsProfile {
                    launch: config.launch.portable(),
                    settings: values.clone(),
                },
            );
        }
    };
    config.profiles.remove("Default");
    let selected = match action {
        Action::Import(path) => {
            let imported = read_profile(&path).context("invalid-profile")?;
            let name: String = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(&imported.name)
                .trim()
                .chars()
                .take(40)
                .collect();
            valid_name(&name)?;
            let name = if available_name(&config, &name).is_ok() {
                name
            } else {
                (2..)
                    .map(|index| {
                        let suffix = format!(" ({index})");
                        let prefix: String = name.chars().take(40 - suffix.len()).collect();
                        format!("{prefix}{suffix}")
                    })
                    .find(|candidate| available_name(&config, candidate).is_ok())
                    .expect("a free profile name")
            };
            switch(&mut config, name);
            Some(SettingsProfile {
                launch: imported.launch,
                settings: imported.settings,
            })
        }
        Action::Create(name) => {
            let name = available_name(&config, &name)?.to_owned();
            switch(&mut config, name);
            None
        }
        Action::Rename(name) => {
            ensure!(
                config.active_profile != "Default",
                "The Default profile cannot be renamed."
            );
            let name = name.trim();
            valid_name(name)?;
            if config.active_profile.to_lowercase() != name.to_lowercase() {
                available_name(&config, name)?;
            }
            config.active_profile = name.to_owned();
            None
        }
        Action::Select(name) => {
            let selected = if name == "Default" {
                SettingsProfile::default()
            } else {
                config
                    .profiles
                    .remove(&name)
                    .context("Profile not found.")?
            };
            switch(&mut config, name);
            Some(selected)
        }
        Action::Delete => {
            ensure!(
                config.active_profile != "Default",
                "The Default profile cannot be deleted."
            );
            config.active_profile = "Default".into();
            Some(SettingsProfile::default())
        }
    };
    if let Some(selected) = selected {
        // Even a stale local snapshot cannot change or clear machine-local
        // paths, DLC ownership, language, mod, window or crash-diag choices.
        config.launch = selected.launch.with_local_from(&config.launch);
        validate_selection(&config).context("invalid-profile")?;
        let before = original.as_deref().unwrap_or_default();
        let after =
            settings::apply_profile(before, &selected.settings).context("invalid-profile")?;
        if before != after {
            let Some(path) = &path else {
                bail!("profile-data")
            };
            settings::atomic_write(path, after.as_bytes())?;
            if let Err(error) = config.save(base) {
                let restore = match &original {
                    Some(text) => settings::atomic_write(path, text.as_bytes()),
                    None => fs::remove_file(path).map_err(Into::into),
                };
                restore.context("profile-rollback")?;
                return Err(error);
            }
            return Ok((config, settings::parse(&after)));
        }
        values = settings::parse(&after);
    }
    config.save(base)?;
    Ok((config, values))
}

pub(crate) fn export(config: Config, path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json")),
        "Choose a JSON file for the profile."
    );
    ensure!(
        !path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("launcher-config.json")),
        "Choose a different name from launcher-config.json."
    );
    let profile = if config.active_profile == "Default" {
        SettingsProfile::default()
    } else {
        let settings = if config.paths.data_dir.as_os_str().is_empty() {
            Values::new()
        } else {
            settings::load(&crate::config::data_dir(&config.paths.data_dir)?)?
        };
        SettingsProfile {
            launch: config.launch.portable(),
            settings,
        }
    };
    let mut json = serde_json::to_vec_pretty(&ProfileFile {
        name: config.active_profile,
        launch: profile.launch,
        settings: profile.settings,
    })?;
    json.push(b'\n');
    settings::atomic_write(path, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_and_saves_profiles_without_touching_unmanaged_settings() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        config.save(base).unwrap();
        let (mut config, _) = edit(base, config, Action::Create("Quality".into())).unwrap();
        config.launch.vsync = true;
        let path = settings::path(&config.paths.data_dir);
        settings::atomic_write(
            &path,
            b"[picture]\nupscaler = dlss\nframe_warp = on\ncustom = preserved\n",
        )
        .unwrap();

        let (config, values) = edit(base, config, Action::Select("Default".into())).unwrap();
        assert!(!config.launch.vsync);
        assert!(values.is_empty());
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("custom = preserved"));
        assert!(!contents.contains("frame_warp = on"));
        let (config, values) = edit(
            base,
            Config::load(base).unwrap(),
            Action::Select("Quality".into()),
        )
        .unwrap();
        assert!(config.launch.vsync);
        assert_eq!(values["frame_warp"], "on");
        assert_eq!(values["upscaler"], "dlss");
        let (config, _) = edit(base, config, Action::Rename("High quality".into())).unwrap();
        assert_eq!(config.active_profile, "High quality");
        let (config, values) = edit(base, config, Action::Delete).unwrap();
        assert_eq!(config.active_profile, "Default");
        assert!(values.is_empty());
        assert!(edit(base, config, Action::Delete).is_err());
    }

    #[test]
    fn ps5_pro_restore_stays_with_the_profile_it_replaced() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        config.save(base).unwrap();
        let dir = crate::config::data_dir(&config.paths.data_dir).unwrap();
        let path = settings::path(&dir);
        settings::atomic_write(&path, b"[picture]\nframe_rate = 30\n").unwrap();
        let (config, _) = edit(base, config, Action::Create("Mine".into())).unwrap();
        settings::apply_ps5_pro_preset(&dir, "Mine", true).unwrap();
        // Copying or renaming the profile takes the backup along.
        let (config, _) = edit(base, config, Action::Create("Console".into())).unwrap();
        assert!(!settings::has_settings_backup(&dir, "Mine").unwrap());
        assert!(settings::has_settings_backup(&dir, "Console").unwrap());
        let (config, _) = edit(base, config, Action::Rename("PS5 Pro".into())).unwrap();
        assert!(settings::has_settings_backup(&dir, "PS5 Pro").unwrap());
        let (config, values) = edit(base, config, Action::Select("Mine".into())).unwrap();
        assert!(!settings::has_settings_backup(&dir, "Mine").unwrap());
        assert!(!settings::has_settings_backup(&dir, "PS5 Pro").unwrap());
        assert!(settings::restore_settings_backup(&dir, "Mine").is_err());
        assert_eq!(values["upscaler"], "dlss");
        settings::apply_ps5_pro_preset(&dir, "Mine", false).unwrap();
        let (_, values) = edit(base, config, Action::Delete).unwrap();
        assert!(values.is_empty());
        assert!(!settings::has_settings_backup(&dir, "Mine").unwrap());
        assert!(!settings::has_settings_backup(&dir, "Default").unwrap());
    }

    #[test]
    fn a_profile_name_used_again_never_finds_an_old_preset_backup() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        config.save(base).unwrap();
        let dir = crate::config::data_dir(&config.paths.data_dir).unwrap();
        let (config, _) = edit(base, config, Action::Create("Mine".into())).unwrap();
        settings::apply_ps5_pro_preset(&dir, "Mine", true).unwrap();
        let (config, _) = edit(base, config, Action::Delete).unwrap();
        let (config, _) = edit(base, config, Action::Create("Mine".into())).unwrap();
        assert!(!settings::has_settings_backup(&dir, "Mine").unwrap());
        assert!(settings::restore_settings_backup(&dir, "Mine").is_err());

        // A rename that fails moves the backup back to the profile.
        let (config, _) = edit(base, config, Action::Create("Other".into())).unwrap();
        settings::apply_ps5_pro_preset(&dir, "Other", false).unwrap();
        let (config, _) = edit(base, config, Action::Rename("Default".into())).map_or_else(
            |_| (Config::load(base).unwrap(), Values::new()),
            |_| panic!("Default is reserved"),
        );
        assert!(settings::has_settings_backup(&dir, "Other").unwrap());
        assert!(!settings::has_settings_backup(&dir, "Default").unwrap());

        // A backup that cannot be removed stops the switch.
        let file = settings::path(&dir).with_file_name("settings-ps5pro-backup.json");
        let held = hold(&file);
        if held.is_some() {
            let active = config.active_profile.clone();
            assert!(edit(base, config, Action::Delete).is_err());
            assert_eq!(Config::load(base).unwrap().active_profile, active);
            assert!(settings::has_settings_backup(&dir, &active).unwrap());
        }
        drop(held);
    }

    #[test]
    fn a_failed_import_or_switch_keeps_the_profile_and_its_preset_backup() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        config.save(base).unwrap();
        let dir = crate::config::data_dir(&config.paths.data_dir).unwrap();
        settings::atomic_write(&settings::path(&dir), b"[picture]\nframe_rate = 40\n").unwrap();
        let (config, _) = edit(base, config, Action::Create("Mine".into())).unwrap();
        settings::apply_ps5_pro_preset(&dir, "Mine", true).unwrap();
        let backup = settings::path(&dir).with_file_name("settings-ps5pro-backup.json");
        let saved = fs::read(&backup).unwrap();
        let applied = fs::read(settings::path(&dir)).unwrap();

        let invalid = base.join("Invalid.json");
        fs::write(&invalid, r#"{"name":"Invalid","launch":{},"settings":{"frame_rate":"invalid"}}"#).unwrap();
        let missing = base.join("missing.json");
        for action in [Action::Import(invalid), Action::Import(missing), Action::Select("Nobody".into())] {
            assert!(edit(base, config.clone(), action).is_err());
            assert_eq!(Config::load(base).unwrap().active_profile, "Mine");
            assert_eq!(fs::read(&backup).unwrap(), saved);
            assert_eq!(fs::read(settings::path(&dir)).unwrap(), applied);
            assert!(settings::has_settings_backup(&dir, "Mine").unwrap());
        }
        let values = settings::restore_settings_backup(&dir, "Mine").unwrap();
        assert_eq!(values["frame_rate"], "40");
    }

    /// Opens `path` without delete sharing (Windows), so removing it fails.
    #[cfg(windows)]
    fn hold(path: &Path) -> Option<fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(1).open(path).ok()
    }

    #[cfg(not(windows))]
    fn hold(_: &Path) -> Option<fs::File> {
        None
    }

    #[test]
    fn copying_a_profile_preserves_edits_and_selecting_default_uses_vodka_defaults() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        config.launch.vsync = true;
        settings::atomic_write(
            &settings::path(&config.paths.data_dir),
            b"[picture]\nframe_rate = 60\n",
        )
        .unwrap();
        let (config, values) = edit(base, config, Action::Create("Copy".into())).unwrap();
        assert!(config.launch.vsync);
        assert_eq!(values["frame_rate"], "60");
        let (config, values) = edit(base, config, Action::Select("Default".into())).unwrap();
        assert_eq!(config.launch, crate::config::LaunchOptions::default());
        assert!(values.is_empty());
        assert!(config.profiles["Copy"].launch.vsync);
        assert!(!config.profiles.contains_key("Default"));
    }

    #[test]
    fn exports_default_without_a_configured_data_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Default.json");
        export(Config::default(), &path).unwrap();
        let file: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(file["name"], "Default");
        assert_eq!(
            file["launch"],
            serde_json::to_value(crate::config::LaunchOptions::default()).unwrap()
        );
        assert_eq!(file["settings"], serde_json::json!({}));
        let path = root.path().join("Default.json");
        let (config, values) = edit(root.path(), Config::default(), Action::Import(path)).unwrap();
        assert_eq!(config.active_profile, "Default (2)");
        assert_eq!(config.launch, Default::default());
        assert!(values.is_empty());
    }

    #[test]
    fn round_trips_custom_profiles_without_overwriting_existing_profiles() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        let (mut config, _) = edit(base, config, Action::Create("Quality".into())).unwrap();
        config.launch.vsync = true;
        settings::atomic_write(
            &settings::path(&config.paths.data_dir),
            b"[picture]\nframe_rate = 60\n",
        )
        .unwrap();
        let destination = base.join("Quality.json");
        export(config.clone(), &destination).unwrap();
        let exported: serde_json::Value =
            serde_json::from_slice(&fs::read(&destination).unwrap()).unwrap();
        assert_eq!(exported["name"], "Quality");
        assert_eq!(exported["launch"]["vsync"], true);
        assert_eq!(exported["settings"]["frame_rate"], "60");
        assert!(exported.get("paths").is_none());

        let (loaded, values) = edit(base, config, Action::Import(destination)).unwrap();
        assert_eq!(loaded.active_profile, "Quality (2)");
        assert!(loaded.launch.vsync);
        assert_eq!(values["frame_rate"], "60");
        assert!(loaded.profiles.contains_key("Quality"));
        assert_eq!(Config::load(base).unwrap(), loaded);

        let renamed = base.join("Performance.json");
        export(loaded.clone(), &renamed).unwrap();
        let (loaded, _) = edit(base, loaded, Action::Import(renamed)).unwrap();
        assert_eq!(loaded.active_profile, "Performance");

        let invalid = base.join("Invalid.json");
        fs::write(
            &invalid,
            r#"{"name":"Invalid","launch":{},"settings":{"frame_rate":"invalid"}}"#,
        )
        .unwrap();
        assert!(edit(base, loaded.clone(), Action::Import(invalid)).is_err());
        assert_eq!(Config::load(base).unwrap(), loaded);
        assert_eq!(
            settings::load(&loaded.paths.data_dir).unwrap()["frame_rate"],
            "60"
        );
    }

    #[test]
    fn restores_the_ini_when_saving_the_selection_fails() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.paths.data_dir = root.path().join("data");
        let path = settings::path(&config.paths.data_dir);
        let original = b"[picture]\nupscaler = dlss\n";
        settings::atomic_write(&path, original).unwrap();
        let (config, _) = edit(root.path(), config, Action::Create("New".into())).unwrap();
        let bad_base = root.path().join("launcher-config.json");
        assert!(edit(&bad_base, config, Action::Select("Default".into())).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn dll_is_local_across_sharing_switching_and_deleting() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        let local = base.join("private.dll");
        config.launch.mfg_unlocker = local.clone();
        config.launch.ultimate_edition = true;
        config.launch.vice_city_pack = true;
        config.launch.game_language = "fr-FR".into();
        config.launch.disable_native_mods = true;
        config.launch.auto_minimize = false;
        config.launch.gpu_crash_diagnostics = true;
        let (mut config, _) = edit(base, config, Action::Create("Mine".into())).unwrap();
        config.launch.mip_bias = Some(-0.5);
        let path = base.join("Shared.json");
        export(config.clone(), &path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("private.dll"));
        let mut shared: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(shared["launch"]["mfgUnlocker"], "");
        assert_eq!(shared["launch"]["ultimateEdition"], false);
        assert_eq!(shared["launch"]["viceCityPack"], false);
        assert_eq!(shared["launch"]["gameLanguage"], "auto");
        assert_eq!(shared["launch"]["disableNativeMods"], false);
        assert_eq!(shared["launch"]["autoMinimize"], true);
        assert_eq!(shared["launch"]["gpuCrashDiagnostics"], false);
        shared["launch"]["mfgUnlocker"] = serde_json::json!("Z:\\untrusted.dll");
        shared["launch"]["ultimateEdition"] = false.into();
        shared["launch"]["viceCityPack"] = false.into();
        shared["launch"]["gameLanguage"] = serde_json::json!("de-DE");
        shared["launch"]["disableNativeMods"] = false.into();
        shared["launch"]["autoMinimize"] = true.into();
        shared["launch"]["gpuCrashDiagnostics"] = false.into();
        shared["launch"]["vsync"] = true.into();
        fs::write(&path, shared.to_string()).unwrap();
        let (mut config, _) = edit(base, config, Action::Import(path)).unwrap();
        assert!(config.launch.vsync);
        assert_eq!(config.launch.mfg_unlocker, local);
        assert!(config.launch.ultimate_edition && config.launch.vice_city_pack);
        assert_eq!(config.launch.game_language, "fr-FR");
        assert!(config.launch.disable_native_mods && !config.launch.auto_minimize && config.launch.gpu_crash_diagnostics);
        assert!(
            config.profiles["Mine"]
                .launch
                .mfg_unlocker
                .as_os_str()
                .is_empty()
        );
        config.profiles.get_mut("Mine").unwrap().launch.mfg_unlocker = "stale.dll".into();
        let (config, _) = edit(base, config, Action::Select("Mine".into())).unwrap();
        assert!(!config.launch.vsync);
        assert_eq!(config.launch.mip_bias, Some(-0.5));
        assert_eq!(config.launch.mfg_unlocker, local);
        assert!(config.launch.ultimate_edition && config.launch.vice_city_pack);
        assert_eq!(config.launch.game_language, "fr-FR");
        let (config, _) = edit(base, config, Action::Delete).unwrap();
        assert_eq!(config.launch.mfg_unlocker, local);
        assert!(config.launch.ultimate_edition && config.launch.vice_city_pack);
        assert_eq!(config.launch.game_language, "fr-FR");
        assert!(config.launch.disable_native_mods && !config.launch.auto_minimize && config.launch.gpu_crash_diagnostics);
        assert_eq!(Config::load(base).unwrap().active_profile, "Default");
        let (config, _) = edit(base, config, Action::Select("Shared".into())).unwrap();
        let (config, _) = edit(base, config, Action::Select("Default".into())).unwrap();
        assert_eq!(config.launch.mfg_unlocker, local);
        assert!(config.launch.ultimate_edition && config.launch.vice_city_pack);
        assert_eq!(config.launch.game_language, "fr-FR");
    }

    #[test]
    fn names_are_trimmed_unique_and_default_is_protected() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let config = Config::default();
        assert!(edit(base, config.clone(), Action::Rename("Other".into())).is_err());
        let (config, _) = edit(base, config, Action::Create("  Éco ".into())).unwrap();
        assert_eq!(config.active_profile, "Éco");
        for name in ["  ", "default", "éCO", "a\nb", &"a".repeat(41)] {
            assert!(edit(base, config.clone(), Action::Create(name.into())).is_err());
        }
        let (config, _) = edit(base, config, Action::Create("Fast".into())).unwrap();
        assert!(edit(base, config.clone(), Action::Rename("éCO".into())).is_err());
        assert!(edit(base, config.clone(), Action::Select("Missing".into())).is_err());
        assert_eq!(Config::load(base).unwrap(), config);
        assert!(export(config, &base.join("launcher-config.json")).is_err());
    }

    #[test]
    fn reads_profile_with_utf8_bom() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.json");
        let json = r#"{"name":"Test","launch":{},"settings":{}}"#;
        fs::write(&path, format!("\u{feff}\u{feff}{json}")).unwrap();
        assert_eq!(read_profile(&path).unwrap().name, "Test");
    }

    #[test]
    fn rejects_oversized_and_malformed_files_before_writing() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let path = base.join("test.json");
        let mut json = br#"{"name":"Test","launch":{},"settings":{}}"#.to_vec();
        json.resize(MAX_PROFILE_BYTES as usize, b' ');
        fs::write(&path, &json).unwrap();
        assert!(read_profile(&path).is_ok());
        json.push(b' ');
        for bytes in [
            json,
            b"{".to_vec(),
            b"null".to_vec(),
            b"{}".to_vec(),
            br#"{"name":"x","launch":{"vsync":1,"vsync":true},"settings":{}}"#.to_vec(),
            br#"{"name":"x","launch":{},"settings":{"frame_rate":"bad","frame_rate":"60"}}"#
                .to_vec(),
            br#"{"name":"x","launch":{},"settings":{},"paths":{}}"#.to_vec(),
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(edit(base, Config::default(), Action::Import(path.clone())).is_err());
            assert!(!base.join("launcher-config.json").exists());
        }
    }

    #[test]
    fn rejects_invalid_launch_and_ini_values_without_changing_either_file() {
        use serde_json::json;
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let path = base.join("Invalid.json");
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        let ini = settings::path(&config.paths.data_dir);
        let original = b"[picture]\nframe_rate = 60\n";
        settings::atomic_write(&ini, original).unwrap();
        let (config, _) = edit(base, config, Action::Create("Current".into())).unwrap();
        let saved = fs::read(base.join("launcher-config.json")).unwrap();
        for launch in [
            json!({"unknown":true}),
            json!({"console":"unknown"}),
            json!({"vsync":"yes"}),
            json!({"dsInput":null}),
            json!({"dsInput":{"auto":null}}),
            json!({"dsInput":"invalid"}),
            json!({"dsLightbar":"custom"}),
            json!({"dsTriggerStrength":"extreme"}),
            json!({"dsPreferNative":true}),
            json!({"keptMipsMb":0}),
            json!({"streamBudget":0}),
            json!({"cardBudget":-1}),
            json!({"dstorageCacheGb":u64::MAX}),
            json!({"mipBias":1e80}),
            json!({"subrenderWorkers":4}),
            json!({"prepareMode":"unknown"}),
            json!({"resolution":"1x2"}),
            json!({"rt":"off"}),
            json!({"dlssPreset":"no"}),
            json!({"dlssInt8":"unknown"}),
        ] {
            fs::write(
                &path,
                json!({"name":"Invalid", "launch":launch,"settings":{}}).to_string(),
            )
            .unwrap();
            assert!(
                edit(base, config.clone(), Action::Import(path.clone())).is_err(),
                "{launch}"
            );
        }
        for values in [
            json!({"unknown":"default"}),
            json!({"frame_rate":"60\nbad=1"}),
            json!({"resolution":"default"}),
            json!({"decoration_resolution_shift":"4"}),
        ] {
            fs::write(
                &path,
                json!({"name":"Invalid","launch":{},"settings":values}).to_string(),
            )
            .unwrap();
            assert!(
                edit(base, config.clone(), Action::Import(path.clone())).is_err(),
                "{values}"
            );
        }
        assert_eq!(fs::read(&ini).unwrap(), original);
        assert_eq!(fs::read(base.join("launcher-config.json")).unwrap(), saved);
    }

    #[test]
    fn failed_import_removes_new_ini_when_config_cannot_be_saved() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mut config = Config::default();
        config.paths.data_dir = base.join("data");
        let ini = settings::path(&config.paths.data_dir);
        let file = base.join("New.json");
        fs::write(
            &file,
            r#"{"name":"New","launch":{},"settings":{"frame_rate":"60"}}"#,
        )
        .unwrap();
        let error = edit(&file, config, Action::Import(file.clone())).unwrap_err();
        assert!(error.to_string().contains("Creating"), "{error:#}");
        assert!(!ini.exists());
    }
}
