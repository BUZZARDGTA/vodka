use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[allow(dead_code)]
#[path = "../../../crates/larp-game/src/settings.rs"]
mod title;
pub use title::{Page, SETTINGS};

pub type Values = BTreeMap<String, String>;
pub const DEFAULT: &str = "default";

// PS5 Pro preset adapted from recompdev/tequila v0.3.0 49973e7
// (GPL-3.0). Tequila wrote DLSS, Ray Reconstruction and Reflex Boost on
// every card. VODKA keeps those on NVIDIA and uses FSR without the
// NVIDIA-only features elsewhere ([`PS5_PRO_OTHER_GPU`]).
const PS5_PRO_PRESET: &[(&str, &str)] = &[
    ("upscaler", "dlss"),
    ("upscaler_mode", "quality"),
    ("ray_reconstruction", "on"),
    ("frame_generation", "off"),
    ("frame_generator", "dlss"),
    ("frame_rate", "60"),
    ("first_person", "off"),
    ("motion_blur", "off"),
    ("reflex", "boost"),
    ("draw_scale", "150%"),
    ("bvh_quality", "ultra"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("global_illumination_quality", "high"),
    ("reflection_quality", "high"),
    ("mirror_quality", "high"),
    ("directional_shadow_quality", "medium"),
    ("local_shadow_quality", "low"),
    ("shadow_soft_shadows", "low"),
    ("directional_screen_space_shadow_quality", "2"),
    ("desired_fps", "60"),
    ("graphics_quality_preset", "3"),
    ("lighting_quality", "high"),
    ("particle_quality", "high"),
    ("subsurface_scatter_quality", "high"),
    ("tessellation", "high"),
    ("texture_quality", "high"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "high"),
    ("async_compute_enabled", "on"),
    ("damage_models_enabled", "on"),
    ("decal_quality", "high"),
    ("decoration_resolution_shift", "0"),
    ("deepsurface_quality", "high"),
    ("fur_display_quality", "high"),
    ("hair_gpu_memory_budget", "high"),
    ("hair_simulation_quality", "high"),
    ("texture_streaming_quality", "medium"),
    ("ped_max_texture_quality", "high"),
    ("ped_prop_max_texture_quality", "high"),
    ("pom_quality", "high"),
    ("shadow_alpha_shadow_quality", "high"),
    ("shadow_alpha_tinted_shadows", "on"),
    ("shadow_grass_shadows", "high"),
    ("shadow_long_shadows", "on"),
    ("shadow_particle_shadows", "on"),
    ("tree_tessellation_enabled", "on"),
    ("vehicle_max_texture_quality", "ultra"),
    ("vehicle_hd_count", "2"),
    ("volumetrics_lighting_quality", "medium"),
    ("volumetrics_raymarch_resolution_unclamped", "on"),
    ("water_lighting_quality", "high"),
    ("water_simulation_quality", "high"),
    ("water_surface_wave_sim_quality", "high"),
    ("weapon_max_texture_quality", "medium"),
    ("map_msaa", "on"),
    ("vrs_enabled", "on"),
    ("timecycle_quality", "medium"),
];

/// The preset's upscaling on a card without DLSS (AMD RX 6000 and newer):
/// FSR Quality with FSR frame generation chosen but off, and no Ray
/// Reconstruction or Reflex.
const PS5_PRO_OTHER_GPU: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "quality"),
    ("ray_reconstruction", "off"),
    ("frame_generation", "off"),
    ("frame_generator", "fsr"),
    ("reflex", "off"),
];

/// The player's own choices the preset keeps: the window, HDR and gamma
/// calibration, sync, the first-person field of view, the rain fix, the
/// overlays and the pad's sticks. Every other option returns to its default
/// unless the preset sets it.
const PS5_PRO_KEEPS: &[&str] = &[
    "display_mode",
    "hdr",
    "hdr_peak_brightness",
    "hdr_black_level",
    "hdr_brightness",
    "hdr_paper_white",
    "gamma",
    "sync_interval",
    "first_person_fov",
    "rain_fix",
    "panel_scale",
    "perf_alerts",
    "left_stick_sensitivity",
    "left_stick_curve",
    "right_stick_sensitivity",
    "right_stick_curve",
];

/// The PS5 Pro preset's backup beside `settings.ini`: launcher-owned JSON
/// ([`Backup`]) that records the profile it belongs to and whether the file
/// existed, so Restore can never confuse an absent file with an empty one or
/// write one profile's settings into another.
const BACKUP_FILE: &str = "settings-ps5pro-backup.json";
const BACKUP_VERSION: u32 = 1;
/// The largest `settings.ini` the preset backs up (the launcher's own is a
/// few KiB) and the largest backup Restore reads.
const SETTINGS_MOST: u64 = 1 << 20;
const BACKUP_MOST: u64 = 8 << 20;

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    version: u32,
    /// The launcher profile that was active when the preset was applied.
    profile: String,
    /// Whether `settings.ini` existed. Restore removes it if not.
    existed: bool,
    /// Its exact text; empty when it did not exist.
    content: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    choices: Vec<&'static str>,
    default_detail: Option<&'static str>,
    advanced: bool,
    launch_only: bool,
}

fn launcher_settings() -> impl Iterator<Item = &'static title::Setting> {
    SETTINGS.iter().filter(|def| !def.ini_only())
}

pub fn definitions() -> Vec<Definition> {
    launcher_settings()
        .map(|def| Definition {
            key: def.key,
            label: def.label,
            description: def.about,
            choices: def.choices.iter().map(|choice| choice.text).collect(),
            default_detail: def.target.layer_default(),
            advanced: def.page == Page::Untested,
            launch_only: def.at_launch(),
        })
        .collect()
}

fn entry(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with([';', '#', '[']) {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.split([';', '#']).next()?.trim()))
}

fn parse_value(def: &title::Setting, value: &str) -> Option<&'static str> {
    if def.is_default_value(value) {
        return Some(DEFAULT);
    }
    def.choices
        .iter()
        .find(|choice| choice.text.eq_ignore_ascii_case(value))
        .or_else(|| {
            let number = value.parse::<f64>().ok()?;
            def.choices
                .iter()
                .find(|choice| (choice.value - number).abs() < 1e-4)
        })
        .map(|choice| choice.text)
}

pub(crate) fn parse(text: &str) -> Values {
    let mut values = Values::new();
    for (key, value) in text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(entry)
    {
        if let Some(def) = launcher_settings().find(|def| !def.at_launch() && def.key == key)
            && let Some(value) = parse_value(def, value)
        {
            if value == DEFAULT {
                values.remove(key);
            } else {
                values.insert(key.into(), value.into());
            }
        }
    }
    values
}

pub fn read_optional(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| format!("Reading {}", path.display())),
    }
}

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    persist_staged(stage_write(path, data)?, path, || Ok(()))
}

// Adapted from readmet3xt-lab/Beer-by-Foxhound 7cfbd14 (GPL-3.0-or-later).
// A scanner can briefly hold the destination open after a read. Keep the
// synced file and recheck any concurrent edits before each replacement.
pub(crate) fn persist_staged(
    file: tempfile::NamedTempFile,
    path: &Path,
    check: impl FnMut() -> Result<()>,
) -> Result<()> {
    retry_persist(file, path, check, |file| file.persist(path), std::thread::sleep)
}

fn retry_persist(
    mut file: tempfile::NamedTempFile,
    path: &Path,
    mut check: impl FnMut() -> Result<()>,
    mut persist: impl FnMut(tempfile::NamedTempFile) -> Result<fs::File, tempfile::PersistError>,
    mut sleep: impl FnMut(std::time::Duration),
) -> Result<()> {
    let mut retries = 20;
    loop {
        check()?;
        match persist(file) {
            Ok(_) => return Ok(()),
            Err(e) if e.error.kind() == std::io::ErrorKind::PermissionDenied && retries > 0 => {
                file = e.file;
                retries -= 1;
                sleep(std::time::Duration::from_millis(25));
            }
            Err(e) => return Err(e.error).with_context(|| format!("Replacing {}", path.display())),
        }
    }
}

pub fn stage_write(path: &Path, data: &[u8]) -> Result<tempfile::NamedTempFile> {
    use std::io::Write;
    let parent = path
        .parent()
        .context("Destination has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("Creating {}", parent.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub fn path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("7952987A").join("settings.ini")
}

pub fn load(data_dir: &Path) -> Result<Values> {
    Ok(parse(&read_optional(&path(data_dir))?))
}

fn backup_path(data_dir: &Path) -> std::path::PathBuf {
    path(data_dir).with_file_name(BACKUP_FILE)
}

/// Whether `path` is a regular file (`false`: none). A symbolic link or
/// junction is refused, so the preset never reads or replaces through one.
/// Cloud placeholders (OneDrive) are regular files here.
fn regular_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.file_type().is_file(), "{} is not a regular file", path.display());
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("Checking {}", path.display())),
    }
}

fn read_limited(path: &Path, most: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(most + 1).read_to_end(&mut bytes))
        .with_context(|| format!("Reading {}", path.display()))?;
    ensure!(bytes.len() as u64 <= most, "{} is too large", path.display());
    Ok(bytes)
}

/// The backup, checked whole before anything relies on it.
fn read_backup(data_dir: &Path) -> Result<Option<Backup>> {
    let file = backup_path(data_dir);
    if !regular_file(&file)? {
        return Ok(None);
    }
    let bytes = read_limited(&file, BACKUP_MOST)?;
    let json = std::str::from_utf8(&bytes).with_context(|| format!("{} is damaged", file.display()))?;
    let backup: Backup = serde_json::from_str(json.trim_start_matches('\u{feff}'))
        .with_context(|| format!("{} is damaged", file.display()))?;
    ensure!(
        backup.version == BACKUP_VERSION
            && !backup.profile.is_empty()
            && (backup.existed || backup.content.is_empty())
            && backup.content.len() as u64 <= SETTINGS_MOST
            && !backup.content.contains('\0'),
        "{} is damaged",
        file.display()
    );
    Ok(Some(backup))
}

/// Whether Restore can put back the settings the preset replaced for
/// `profile`. A damaged backup, or one of another profile, is not offered.
pub fn has_settings_backup(data_dir: &Path, profile: &str) -> Result<bool> {
    Ok(matches!(read_backup(data_dir), Ok(Some(backup)) if backup.profile == profile))
}

/// The preset's values for the card: DLSS, Ray Reconstruction and Reflex
/// Boost on NVIDIA, FSR without them on any other card.
fn ps5_pro_values(nvidia: bool) -> Values {
    let other = if nvidia { &[][..] } else { PS5_PRO_OTHER_GPU };
    PS5_PRO_PRESET
        .iter()
        .chain(other)
        .map(|&(key, value)| (key.into(), value.into()))
        .collect()
}

/// Saves the exact `settings.ini` (or that there was none) for `profile`,
/// then writes the preset over every option but the player's own
/// ([`PS5_PRO_KEEPS`]). Comments and lines the launcher does not know stay.
/// Applying it again unchanged keeps the first backup.
pub fn apply_ps5_pro_preset(data_dir: &Path, profile: &str, nvidia: bool) -> Result<Values> {
    // The launcher copies Default into a new profile first: Default keeps
    // its defaults and never holds a backup.
    ensure!(!profile.is_empty() && profile != "Default", "Choose a profile other than Default");
    let current = path(data_dir);
    let existed = regular_file(&current)?;
    let file = backup_path(data_dir);
    let previous = if regular_file(&file)? { Some(read_limited(&file, BACKUP_MOST)?) } else { None };
    let before = if existed {
        String::from_utf8(read_limited(&current, SETTINGS_MOST)?)
            .with_context(|| format!("Reading {}", current.display()))?
    } else {
        String::new()
    };
    // Never write a backup that Restore would refuse.
    ensure!(!before.contains('\0'), "{} is not a settings file", current.display());
    let mut changes: Values = launcher_settings()
        .filter(|def| !def.at_launch() && !PS5_PRO_KEEPS.contains(&def.key))
        .map(|def| (def.key.to_owned(), DEFAULT.to_owned()))
        .collect();
    changes.extend(ps5_pro_values(nvidia));
    let after = rewrite(&before, &changes)?;
    if existed && before == after && has_settings_backup(data_dir, profile)? {
        return Ok(parse(&after));
    }
    let backup = Backup {
        version: BACKUP_VERSION,
        profile: profile.to_owned(),
        existed,
        content: before,
    };
    atomic_write(&file, &serde_json::to_vec_pretty(&backup)?)?;
    if let Err(error) = atomic_write(&current, after.as_bytes()) {
        // settings.ini is unchanged: so is the backup, or a profile name used
        // again later could find one for a preset never applied.
        let undo = match &previous {
            Some(bytes) => atomic_write(&file, bytes),
            None => fs::remove_file(&file).map_err(Into::into),
        };
        if let Err(undo) = undo {
            eprintln!("PS5 Pro preset backup after a failed apply: {undo:#}");
        }
        return Err(error);
    }
    Ok(parse(&after))
}

/// Puts back the exact `settings.ini` the preset replaced for `profile`
/// (none, if there was none) and removes the backup. Nothing is changed
/// unless the backup is whole and belongs to `profile`.
pub fn restore_settings_backup(data_dir: &Path, profile: &str) -> Result<Values> {
    let backup = read_backup(data_dir)?.context("There is no PS5 Pro preset backup to restore")?;
    ensure!(backup.profile == profile, "The PS5 Pro preset backup belongs to another profile");
    let current = path(data_dir);
    regular_file(&current)?;
    if backup.existed {
        atomic_write(&current, backup.content.as_bytes())?;
    } else {
        match fs::remove_file(&current) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Removing {}", current.display()));
            }
        }
    }
    let file = backup_path(data_dir);
    fs::remove_file(&file).with_context(|| format!("Removing {}", file.display()))?;
    load(data_dir)
}

/// Forgets the backup before another profile's settings replace the file it
/// was taken from. An error (a locked file) is returned, so the profile change
/// stops instead of leaving a backup a profile of the same name could find
/// later. Removing a link removes the link alone; a folder is never a backup.
pub(crate) fn discard_settings_backup(data_dir: &Path) -> Result<()> {
    let file = backup_path(data_dir);
    match fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("Checking {}", file.display())),
    }
    match fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Removing {}", file.display())),
    }
}

/// Removes the backup like [`discard_settings_backup`] and returns its bytes,
/// so a profile change that then fails can put it back. Propagates read errors
/// before removing the file so a transient failure cannot lose Restore.
pub(crate) fn take_settings_backup(data_dir: &Path) -> Result<Option<Vec<u8>>> {
    let file = backup_path(data_dir);
    let saved = match fs::symlink_metadata(&file) {
        Ok(meta) if meta.file_type().is_file() => Some(read_limited(&file, BACKUP_MOST)?),
        Ok(_) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("Reading {}", file.display())),
    };
    discard_settings_backup(data_dir)?;
    Ok(saved)
}

/// Puts back what [`take_settings_backup`] returned.
pub(crate) fn reinstate_settings_backup(data_dir: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write(&backup_path(data_dir), bytes)
}

/// Moves the backup to the profile `to` when `from`, still holding the same
/// `settings.ini`, is copied or renamed. Another profile's backup stays as it is.
pub(crate) fn move_settings_backup(data_dir: &Path, from: &str, to: &str) -> Result<()> {
    let Some(mut backup) = read_backup(data_dir)? else {
        return Ok(());
    };
    if backup.profile != from || from == to {
        return Ok(());
    }
    backup.profile = to.to_owned();
    atomic_write(&backup_path(data_dir), &serde_json::to_vec_pretty(&backup)?)
}

fn comment_only(line: &str) -> Option<String> {
    let (_, value) = line.split_once('=')?;
    let i = value.find([';', '#'])?;
    let leading = &line[..line.len() - line.trim_start().len()];
    Some(format!("{leading}{}", &value[i..]))
}

fn rewrite(text: &str, changes: &Values) -> Result<String> {
    let defs: HashMap<_, _> = launcher_settings().map(|def| (def.key, def)).collect();
    for (key, value) in changes {
        let def = defs
            .get(key.as_str())
            .with_context(|| format!("Unknown setting {key}"))?;
        ensure!(!def.at_launch(), "{key} is a launch setting");
        ensure!(
            value == DEFAULT || def.choices.iter().any(|choice| choice.text == value),
            "Invalid value for {}",
            def.label
        );
    }

    let source = text.trim_start_matches('\u{feff}');
    let bom = &text[..text.len() - source.len()];
    let newline = if source.contains("\r\n") || source.is_empty() {
        "\r\n"
    } else {
        "\n"
    };
    let lines: Vec<_> = source.lines().collect();
    let last: HashMap<_, _> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| entry(line).map(|(key, _)| (key, i)))
        .collect();
    let mut explicit_defaults = HashSet::new();
    for (key, value) in lines.iter().filter_map(|line| entry(line)) {
        if let Some(def) = defs.get(key)
            && let Some(value) = parse_value(def, value)
        {
            if value == DEFAULT {
                explicit_defaults.insert(key);
            } else {
                explicit_defaults.remove(key);
            }
        }
    }
    let mut written = HashSet::new();
    let mut out = Vec::with_capacity(lines.len() + changes.len());
    for (i, line) in lines.into_iter().enumerate() {
        let Some((key, value)) = entry(line) else {
            out.push(line.to_owned());
            continue;
        };
        let Some(def) = defs.get(key) else {
            out.push(line.to_owned());
            continue;
        };

        if let Some(new) = changes.get(key) {
            if new != DEFAULT && last.get(key) == Some(&i) {
                let (prefix, value) = line.split_once('=').unwrap();
                let after_indent = value.trim_start();
                let whitespace = &value[..value.len() - after_indent.len()];
                let suffix = after_indent.find([';', '#']).map_or("", |pos| {
                    let start = after_indent[..pos].trim_end().len();
                    &after_indent[start..]
                });
                let suffix = if suffix.starts_with([';', '#']) {
                    format!(" {suffix}")
                } else {
                    suffix.to_owned()
                };
                out.push(format!("{prefix}={whitespace}{new}{suffix}"));
                written.insert(key);
            } else if let Some(comment) = comment_only(line) {
                out.push(comment);
            }
        } else if def.at_launch()
            || explicit_defaults.contains(key)
            || def.is_default_value(value)
        {
            if let Some(comment) = comment_only(line) {
                out.push(comment);
            }
        } else {
            out.push(line.to_owned());
        }
    }

    for (page, section) in [(Page::Picture, "picture"), (Page::Untested, "untested")] {
        let additions: Vec<_> = launcher_settings()
            .filter_map(|def| {
                let value = changes.get(def.key)?;
                (def.page == page && value != DEFAULT && !written.contains(def.key))
                    .then(|| format!("{} = {value}", def.key))
            })
            .collect();
        if additions.is_empty() {
            continue;
        }
        let header = format!("[{section}]");
        if let Some(start) = out
            .iter()
            .rposition(|line| line.trim().eq_ignore_ascii_case(&header))
        {
            let end = out[start + 1..]
                .iter()
                .position(|line| line.trim_start().starts_with('['))
                .map_or(out.len(), |next| start + 1 + next);
            let after = (start + 1..end)
                .rev()
                .find(|i| entry(&out[*i]).is_some())
                .unwrap_or(start);
            out.splice(after + 1..after + 1, additions);
        } else {
            if out.last().is_some_and(|line| !line.is_empty()) {
                out.push(String::new());
            }
            out.push(header);
            out.extend(additions);
        }
    }

    if out.is_empty() {
        return Ok(bom.to_owned());
    }
    Ok(format!("{bom}{}{newline}", out.join(newline)))
}

pub(crate) fn apply_profile(text: &str, values: &Values) -> Result<String> {
    let mut changes: Values = launcher_settings()
        .filter(|def| !def.at_launch())
        .map(|def| (def.key.to_owned(), DEFAULT.to_owned()))
        .collect();
    changes.extend(values.clone());
    rewrite(text, &changes)
}

pub fn save(data_dir: &Path, changes: &Values) -> Result<Values> {
    let path = path(data_dir);
    let before = read_optional(&path)?;
    let after = rewrite(&before, changes)?;
    if before != after || !path.exists() {
        atomic_write(&path, after.as_bytes())?;
    }
    Ok(parse(&after))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ps5_pro_vendor(values: &Values) -> [&str; 6] {
        ["upscaler", "upscaler_mode", "ray_reconstruction", "frame_generation", "frame_generator", "reflex"]
            .map(|key| values[key].as_str())
    }

    #[test]
    fn ps5_pro_preset_matches_title_choices_for_both_vendors_and_round_trips() {
        assert_eq!(PS5_PRO_PRESET.len(), 59);
        let keys: HashSet<_> = PS5_PRO_PRESET.iter().map(|&(key, _)| key).collect();
        assert_eq!(keys.len(), PS5_PRO_PRESET.len(), "duplicate preset key");
        for &(key, value) in PS5_PRO_PRESET.iter().chain(PS5_PRO_OTHER_GPU) {
            let def = launcher_settings().find(|def| def.key == key).expect(key);
            assert!(!def.at_launch(), "{key}");
            assert!(def.choices.iter().any(|choice| choice.text == value), "{key} = {value}");
            assert_eq!(parse_value(def, value), Some(value), "{key} = {value}");
        }
        for &(key, _) in PS5_PRO_OTHER_GPU {
            assert!(keys.contains(key), "{key}");
        }
        for key in PS5_PRO_KEEPS {
            let def = launcher_settings().find(|def| def.key == *key).expect(key);
            assert!(!def.at_launch() && !keys.contains(key), "{key}");
        }
        for nvidia in [true, false] {
            let values = ps5_pro_values(nvidia);
            assert_eq!(values.len(), 59);
            assert_eq!(parse(&rewrite("", &values).unwrap()), values);
            assert_eq!(values["draw_scale"], "150%");
            assert_eq!(values["frame_rate"], "60");
            assert_eq!(values["bvh_quality"], "ultra");
        }
        assert_eq!(
            ps5_pro_vendor(&ps5_pro_values(true)),
            ["dlss", "quality", "on", "off", "dlss", "boost"]
        );
        assert_eq!(
            ps5_pro_vendor(&ps5_pro_values(false)),
            ["fsr", "quality", "off", "off", "fsr", "off"]
        );
        let (nvidia, other) = (ps5_pro_values(true), ps5_pro_values(false));
        let differ: Vec<_> = nvidia.keys().filter(|key| nvidia[*key] != other[*key]).collect();
        assert_eq!(differ, ["frame_generator", "ray_reconstruction", "reflex", "upscaler"]);
    }

    fn backup_of(dir: &Path) -> Backup {
        serde_json::from_slice(&fs::read(backup_path(dir)).unwrap()).unwrap()
    }

    #[test]
    fn reads_bom_prefixed_backup_and_first_ini_key() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let original = "\u{feff}\u{feff}frame_rate = 30\n";
        atomic_write(&path(dir), original.as_bytes()).unwrap();
        assert_eq!(load(dir).unwrap()["frame_rate"], "30");
        apply_ps5_pro_preset(dir, "Mine", true).unwrap();
        let file = backup_path(dir);
        let json = fs::read_to_string(&file).unwrap();
        fs::write(file, format!("\u{feff}{json}")).unwrap();
        restore_settings_backup(dir, "Mine").unwrap();
        assert_eq!(fs::read_to_string(path(dir)).unwrap(), original);
    }

    #[test]
    fn ps5_pro_preset_resets_graphics_keeps_player_choices_and_restores_exact_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let original = concat!(
            "\u{feff}; custom settings\r\n[picture]\r\nhdr = on ; keep this\r\n",
            "frame_rate = 30\r\nleft_stick_curve = quadratic\r\ntexture_detail = 1 level down\r\n",
            "[untested]\r\nalpha_transmission = ultra\r\nunknown_key = untouched\r\n",
        );
        atomic_write(&path(dir), original.as_bytes()).unwrap();
        for nvidia in [true, false] {
            let mut expected = ps5_pro_values(nvidia);
            expected.insert("hdr".into(), "on".into());
            expected.insert("left_stick_curve".into(), "quadratic".into());
            assert_eq!(apply_ps5_pro_preset(dir, "Mine", nvidia).unwrap(), expected);
            assert_eq!(load(dir).unwrap(), expected);
            assert!(has_settings_backup(dir, "Mine").unwrap());
            let backup = backup_of(dir);
            assert_eq!((backup.version, backup.profile.as_str(), backup.existed), (1, "Mine", true));
            assert_eq!(backup.content, original);
            let text = fs::read_to_string(path(dir)).unwrap();
            assert!(text.starts_with("\u{feff}; custom settings\r\n[picture]\r\n"));
            for kept in ["hdr = on ; keep this", "unknown_key = untouched", "left_stick_curve = quadratic"] {
                assert!(text.contains(kept), "{kept}");
            }
            for gone in ["alpha_transmission", "texture_detail", "frame_rate = 30"] {
                assert!(!text.contains(gone), "{gone}");
            }
            assert_eq!(restore_settings_backup(dir, "Mine").unwrap(), parse(original));
            assert_eq!(fs::read(path(dir)).unwrap(), original.as_bytes());
            assert!(!backup_path(dir).exists());
            assert!(!has_settings_backup(dir, "Mine").unwrap());
        }
    }

    #[test]
    fn ps5_pro_preset_restores_an_absent_file_as_absent_and_an_empty_one_as_empty() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(!has_settings_backup(dir, "Mine").unwrap());
        apply_ps5_pro_preset(dir, "Mine", false).unwrap();
        assert!(!backup_of(dir).existed);
        assert!(restore_settings_backup(dir, "Mine").unwrap().is_empty());
        assert!(!path(dir).exists());
        assert!(!has_settings_backup(dir, "Mine").unwrap());

        // Text that looks like a marker is still the player's file.
        for original in ["", "; there was no settings.ini\r\n"] {
            atomic_write(&path(dir), original.as_bytes()).unwrap();
            apply_ps5_pro_preset(dir, "Mine", true).unwrap();
            assert!(backup_of(dir).existed);
            assert!(restore_settings_backup(dir, "Mine").unwrap().is_empty());
            assert_eq!(fs::read(path(dir)).unwrap(), original.as_bytes());
        }
    }

    #[test]
    fn ps5_pro_preset_applied_twice_keeps_the_first_backup() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        atomic_write(&path(dir), b"[picture]\nframe_rate = 40\n").unwrap();
        let first = apply_ps5_pro_preset(dir, "Mine", true).unwrap();
        assert_eq!(apply_ps5_pro_preset(dir, "Mine", true).unwrap(), first);
        assert_eq!(backup_of(dir).content, "[picture]\nframe_rate = 40\n");
        // A changed result (another card) backs up what it replaces.
        apply_ps5_pro_preset(dir, "Mine", false).unwrap();
        assert_eq!(parse(&backup_of(dir).content), first);
    }

    #[test]
    fn ps5_pro_restore_refuses_another_profile_and_damaged_backups_without_changes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let original = b"[picture]\nframe_rate = 40\n";
        atomic_write(&path(dir), original).unwrap();
        apply_ps5_pro_preset(dir, "Mine", true).unwrap();
        let applied = fs::read(path(dir)).unwrap();
        let good = fs::read(backup_path(dir)).unwrap();
        assert!(!has_settings_backup(dir, "Other").unwrap());
        assert!(restore_settings_backup(dir, "Other").is_err());
        assert_eq!(fs::read(path(dir)).unwrap(), applied);
        assert_eq!(fs::read(backup_path(dir)).unwrap(), good);

        let damaged: [&[u8]; 6] = [
            b"not json",
            br#"{"version":2,"profile":"Mine","existed":true,"content":"x"}"#,
            br#"{"version":1,"profile":"","existed":true,"content":"x"}"#,
            br#"{"version":1,"profile":"Mine","existed":false,"content":"x"}"#,
            br#"{"version":1,"profile":"Mine","existed":true,"content":"a\u0000b"}"#,
            br#"{"version":1,"profile":"Mine","existed":true,"content":"x","extra":1}"#,
        ];
        for bytes in damaged {
            atomic_write(&backup_path(dir), bytes).unwrap();
            assert!(!has_settings_backup(dir, "Mine").unwrap());
            assert!(restore_settings_backup(dir, "Mine").is_err());
            assert_eq!(fs::read(path(dir)).unwrap(), applied);
            assert_eq!(fs::read(backup_path(dir)).unwrap(), bytes);
        }
    }

    #[test]
    fn ps5_pro_backup_moves_with_a_copied_profile_and_is_discarded_cleanly() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        move_settings_backup(dir, "Mine", "Copy").unwrap();
        apply_ps5_pro_preset(dir, "Mine", true).unwrap();
        move_settings_backup(dir, "Other", "Copy").unwrap();
        assert!(has_settings_backup(dir, "Mine").unwrap());
        move_settings_backup(dir, "Mine", "Copy").unwrap();
        assert!(!has_settings_backup(dir, "Mine").unwrap());
        assert!(has_settings_backup(dir, "Copy").unwrap());
        discard_settings_backup(dir).unwrap();
        discard_settings_backup(dir).unwrap();
        assert!(!has_settings_backup(dir, "Copy").unwrap());
    }

    #[test]
    fn ps5_pro_preset_failures_leave_settings_and_backup_intact() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        atomic_write(&path(dir), b"original").unwrap();
        assert!(restore_settings_backup(dir, "Mine").is_err());
        assert!(apply_ps5_pro_preset(dir, "", true).is_err());
        fs::create_dir(backup_path(dir)).unwrap();
        assert!(!has_settings_backup(dir, "Mine").unwrap());
        assert!(apply_ps5_pro_preset(dir, "Mine", true).is_err());
        assert_eq!(fs::read(path(dir)).unwrap(), b"original");
        fs::remove_dir(backup_path(dir)).unwrap();

        apply_ps5_pro_preset(dir, "Mine", true).unwrap();
        let backup = fs::read(backup_path(dir)).unwrap();
        fs::remove_file(path(dir)).unwrap();
        fs::create_dir(path(dir)).unwrap();
        assert!(apply_ps5_pro_preset(dir, "Mine", true).is_err());
        assert!(restore_settings_backup(dir, "Mine").is_err());
        assert_eq!(fs::read(backup_path(dir)).unwrap(), backup);
    }

    #[test]
    fn ps5_pro_apply_writes_no_backup_restore_would_refuse() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(apply_ps5_pro_preset(dir, "Default", true).is_err());
        assert!(!path(dir).exists() && !backup_path(dir).exists());
        atomic_write(&path(dir), b"[picture]\nframe_rate = 40\0\n").unwrap();
        assert!(apply_ps5_pro_preset(dir, "Mine", true).is_err());
        assert!(!backup_path(dir).exists());
        let large = vec![b';'; SETTINGS_MOST as usize + 1];
        atomic_write(&path(dir), &large).unwrap();
        assert!(apply_ps5_pro_preset(dir, "Mine", true).is_err());
        assert!(!backup_path(dir).exists());
        assert_eq!(fs::read(path(dir)).unwrap(), large);
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_settings_write_puts_the_previous_backup_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let original = b"[picture]\nframe_rate = 40\n";
        atomic_write(&path(dir), original).unwrap();
        // Shared for reading only: the preset reads settings.ini but cannot
        // replace it.
        let hold = || fs::OpenOptions::new().read(true).share_mode(1).open(path(dir)).unwrap();
        let held = hold();
        assert!(apply_ps5_pro_preset(dir, "Mine", true).is_err());
        assert!(!backup_path(dir).exists());
        drop(held);
        apply_ps5_pro_preset(dir, "Mine", true).unwrap();
        let backup = fs::read(backup_path(dir)).unwrap();
        let held = hold();
        assert!(apply_ps5_pro_preset(dir, "Mine", false).is_err());
        assert_eq!(fs::read(backup_path(dir)).unwrap(), backup);
        drop(held);
        assert_eq!(restore_settings_backup(dir, "Mine").unwrap(), parse(std::str::from_utf8(original).unwrap()));
    }

    #[test]
    fn ps5_pro_preset_refuses_linked_settings_and_backups() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let outside = dir.join("outside.ini");
        fs::write(&outside, b"[picture]\nframe_rate = 40\n").unwrap();
        fs::create_dir_all(path(dir).parent().unwrap()).unwrap();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&outside, path(dir));
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, path(dir));
        // Creating links on Windows needs Developer Mode or elevation.
        if linked.is_err() {
            return;
        }
        assert!(apply_ps5_pro_preset(dir, "Mine", true).is_err());
        assert!(!backup_path(dir).exists());
        assert_eq!(fs::read(&outside).unwrap(), b"[picture]\nframe_rate = 40\n");
        fs::remove_file(path(dir)).unwrap();
        apply_ps5_pro_preset(dir, "Mine", true).unwrap();
        fs::remove_file(backup_path(dir)).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&outside, backup_path(dir)).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, backup_path(dir)).unwrap();
        assert!(!has_settings_backup(dir, "Mine").unwrap());
        assert!(restore_settings_backup(dir, "Mine").is_err());
        assert!(apply_ps5_pro_preset(dir, "Mine", false).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"[picture]\nframe_rate = 40\n");
    }

    #[test]
    fn persist_retries_only_permission_denied_and_keeps_the_staged_file() {
        use std::io::ErrorKind;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        for (kind, failures, retries) in [
            (ErrorKind::PermissionDenied, 20, 20),
            (ErrorKind::PermissionDenied, 21, 20),
            (ErrorKind::InvalidInput, 1, 0),
        ] {
            let (mut checks, mut attempts, mut waits) = (0, 0, 0);
            let result = retry_persist(
                stage_write(&path, b"saved").unwrap(),
                &path,
                || {
                    checks += 1;
                    Ok(())
                },
                |file| {
                    attempts += 1;
                    if attempts <= failures {
                        Err(tempfile::PersistError { file, error: kind.into() })
                    } else {
                        file.persist(&path)
                    }
                },
                |delay| {
                    assert_eq!(delay, std::time::Duration::from_millis(25));
                    waits += 1;
                },
            );
            assert_eq!((checks, attempts, waits), (retries + 1, retries + 1, retries));
            if failures == retries {
                result.unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"saved");
            } else {
                assert_eq!(result.unwrap_err().downcast::<std::io::Error>().unwrap().kind(), kind);
            }
        }
    }

    #[test]
    fn concurrent_edit_stops_a_pending_persist_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bindings.ini");
        fs::write(&path, b"original").unwrap();
        let result = retry_persist(
            stage_write(&path, b"staged").unwrap(),
            &path,
            || {
                ensure!(fs::read(&path)? == b"original", "bindings-changed");
                Ok(())
            },
            |file| Err(tempfile::PersistError { file, error: std::io::ErrorKind::PermissionDenied.into() }),
            |_| fs::write(&path, b"edited").unwrap(),
        );
        assert_eq!(result.unwrap_err().to_string(), "bindings-changed");
        assert_eq!(fs::read(&path).unwrap(), b"edited");
    }

    #[test]
    fn first_person_fov_has_a_distinct_default_and_preserves_camera_mode() {
        let key = "first_person_fov";
        let def = definitions().into_iter().find(|d| d.key == key).unwrap();
        assert_eq!(def.choices, (70..=120).map(|v| v.to_string()).collect::<Vec<_>>());
        let change = |value: &str| Values::from([(key.into(), value.into())]);
        let text = "[picture]\nfirst_person = off\n";
        for value in ["70", "91", "120"] {
            let saved = rewrite(text, &change(value)).unwrap();
            assert_eq!(parse(&saved)[key], value);
            assert_eq!(parse(&saved)["first_person"], "off");
            assert!(!parse(&rewrite(&saved, &change("default")).unwrap()).contains_key(key));
        }
        for invalid in ["69", "121", "90.5", "NaN"] {
            assert!(rewrite(text, &change(invalid)).is_err());
        }
    }

    #[test]
    fn frame_warp_and_neural_scale_round_trip_in_picture_settings() {
        let warp = "frame_warp";
        let scale = "neural_rendering_scale";
        let def = definitions().into_iter().find(|d| d.key == warp).unwrap();
        assert_eq!(def.default_detail, Some("off"));
        assert_eq!(def.choices, ["off", "on"]);
        assert_eq!(parse("neural_rendering_scale = 0.25")[scale], "25%");
        let changes = Values::from([(warp.into(), "on".into()), (scale.into(), "25%".into())]);
        let text = rewrite("", &changes).unwrap();
        assert!(text.starts_with("[picture]"));
        assert_eq!(parse(&text), changes);
        let text = text.replace("frame_warp = on", "frame_warp = on ; local experiment");
        let reset = Values::from([(warp.into(), "off".into()), (scale.into(), DEFAULT.into())]);
        let saved = rewrite(&text, &reset).unwrap();
        assert!(saved.contains("frame_warp = off ; local experiment"));
        assert_eq!(parse(&saved), Values::from([(warp.into(), "off".into())]));
        for (key, invalid) in [(warp, "boost"), (scale, "20%")] {
            assert!(rewrite("", &Values::from([(key.into(), invalid.into())])).is_err());
        }
    }

    #[test]
    fn stick_response_round_trips_in_picture_and_resets_without_losing_comments() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        assert!(load(dir.path()).unwrap().is_empty());
        let original = concat!(
            "; keep this profile\r\n[picture]\r\n",
            "frame_rate = 60 # cap\r\n",
            "[other]\r\ncustom = untouched ; note\r\n",
        );
        atomic_write(&file, original.as_bytes()).unwrap();
        let edits = Values::from([
            ("left_stick_sensitivity".into(), "25%".into()),
            ("left_stick_curve".into(), "quadratic".into()),
            ("right_stick_sensitivity".into(), "175%".into()),
            ("right_stick_curve".into(), "linear".into()),
        ]);
        let mut expected = edits.clone();
        expected.insert("frame_rate".into(), "60".into());
        assert_eq!(save(dir.path(), &edits).unwrap(), expected);
        assert_eq!(load(dir.path()).unwrap(), expected);
        let saved = fs::read_to_string(&file).unwrap();
        let (_, section) = saved.split_once("[picture]\r\n").unwrap();
        let (picture, _) = section.split_once("[other]").unwrap();
        for (key, value) in &edits {
            let entry = format!("{key} = {value}");
            assert!(picture.lines().any(|line| line == entry), "{entry}");
        }

        let reset = edits
            .keys()
            .map(|key| (key.clone(), DEFAULT.into()))
            .collect();
        assert_eq!(save(dir.path(), &reset).unwrap(), parse(original));
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn stick_defaults_and_invalid_values_do_not_create_overrides() {
        let defs = definitions();
        for (key, default, invalid) in [
            ("left_stick_sensitivity", "100%", "30%"),
            ("left_stick_curve", "linear", "cubic"),
            ("right_stick_sensitivity", "100%", "201%"),
            ("right_stick_curve", "linear", "2"),
        ] {
            let def = defs.iter().find(|d| d.key == key).unwrap();
            assert_eq!(def.default_detail, Some(default), "{key}");
            assert!(!def.advanced && !def.launch_only, "{key}");
            let change = |value: &str| Values::from([(key.into(), value.into())]);
            let saved = rewrite("", &change(default)).unwrap();
            assert_eq!(parse(&saved), change(default));
            for value in [DEFAULT, invalid] {
                let text = format!("[picture]\n{key} = {value}\n");
                assert!(parse(&text).is_empty(), "{key} = {value}");
            }
            assert!(rewrite(&saved, &change(invalid)).is_err(), "{key}");
        }
    }

    #[test]
    fn upscaler_auto_is_unpinned_and_performance_remains_explicit() {
        let key = "upscaler_mode";
        assert!(definitions().iter().find(|d| d.key == key).unwrap().default_detail.is_none());
        let text = "upscaler = off\nupscaler_mode = performance\nupscaler_mode = Auto\n";
        assert!(!parse(text).contains_key(key));
        let explicit = rewrite(text, &Values::from([(key.into(), "performance".into())])).unwrap();
        assert_eq!(parse(&explicit)[key], "performance");
        let reset = rewrite(&explicit, &Values::from([(key.into(), DEFAULT.into())])).unwrap();
        assert!(!reset.contains(key));
        assert_eq!(parse(&reset)["upscaler"], "off");
    }

    #[test]
    fn upscaler_mode_native_loads_by_text_and_number() {
        for line in ["upscaler_mode = native\r\n", "upscaler_mode = 1.0\r\n"] {
            let temp = tempfile::tempdir().unwrap();
            let text = format!("[picture]\r\n{line}");
            atomic_write(&path(temp.path()), text.as_bytes()).unwrap();
            assert_eq!(load(temp.path()).unwrap()["upscaler_mode"], "native", "{line}");
        }
    }

    #[test]
    fn round_trip_preserves_comments_sections_and_f10_edits() {
        let temp = tempfile::tempdir().unwrap();
        let original = concat!(
            "\u{feff}; header\r\n[picture]\r\n",
            "frame_rate = 40 ; cap\r\n",
            "frame_rate = 60 # active\r\n",
            "resolution = 1280x720 ; launch only\r\n",
            "taa = default ; existing note\r\n",
            "upscaler_mode = 0.5\r\n",
            "newer_key = setting\r\n",
            "[untested]\r\n",
            "water_quality = high\r\n",
        );
        atomic_write(&path(temp.path()), original.as_bytes()).unwrap();
        assert_eq!(load(temp.path()).unwrap()["upscaler_mode"], "performance");
        let edits = Values::from([
            ("frame_rate".into(), "30".into()),
            ("motion_blur".into(), "off".into()),
            ("vehicle_hd_count".into(), "4".into()),
        ]);
        let loaded = save(temp.path(), &edits).unwrap();
        let updated = fs::read_to_string(path(temp.path())).unwrap();
        assert!(updated.starts_with("\u{feff}; header\r\n[picture]"));
        for comment in ["; cap", "# active", "; launch only", "; existing note"] {
            assert!(updated.contains(comment));
        }
        assert!(updated.contains("newer_key = setting"));
        assert_eq!(loaded["water_quality"], "high");
        assert_eq!(loaded["frame_rate"], "30");
        assert_eq!(loaded, load(temp.path()).unwrap());
        assert!(!updated.contains("resolution ="));
        assert!(!updated.contains(" = default"));
        assert_eq!(rewrite(&updated, &edits).unwrap(), updated);
    }

    #[test]
    fn removing_a_default_override_does_not_reactivate_a_duplicate() {
        let text = "taa = 1\ntaa = default\n";
        let cleaned = rewrite(text, &Values::new()).unwrap();
        assert!(parse(&cleaned).is_empty());
    }

    #[test]
    fn screen_effect_toggles_round_trip_through_settings_ini() {
        let temp = tempfile::tempdir().unwrap();
        let edits = Values::from([
            ("depth_of_field".into(), "off".into()),
            ("vignette".into(), "off".into()),
            ("aim_vignette".into(), "off".into()),
            ("dark_edges".into(), "off".into()),
            ("heat_haze".into(), "off".into()),
        ]);
        let loaded = save(temp.path(), &edits).unwrap();
        for key in ["depth_of_field", "vignette", "aim_vignette", "dark_edges", "heat_haze"] {
            assert_eq!(loaded.get(key).map(String::as_str), Some("off"), "{key}");
        }
        assert!(rewrite("", &Values::from([("resolution".into(), "1920x1080".into())])).is_err());
    }
}
