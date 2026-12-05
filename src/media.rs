use rand::seq::IndexedRandom;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::error;

/// Returns a random file path from `gif_dir`, or `None` if missing or empty.
pub fn get_random_monkey_path(gif_dir: &Path) -> Option<PathBuf> {
    let files = list_matching_files(gif_dir, |_| true);
    let mut rng = rand::rng();
    files.choose(&mut rng).cloned()
}

/// Returns a random `.mp3`, `.wav`, or `.ogg` file path from `sound_dir`.
pub fn get_random_sound_path(sound_dir: &Path) -> Option<PathBuf> {
    let files = list_matching_files(sound_dir, is_supported_audio_file);
    let mut rng = rand::rng();
    files.choose(&mut rng).cloned()
}

fn is_supported_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "mp3" | "wav" | "ogg"))
        .unwrap_or(false)
}

fn list_matching_files<F>(dir: &Path, predicate: F) -> Vec<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    if !dir.exists() {
        return Vec::new();
    }

    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            error!("Error reading media directory '{}': {}", dir.display(), err);
            return Vec::new();
        }
    };

    entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && predicate(path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::tempdir;

    #[test]
    fn picks_random_gif_and_ignores_subdirectories() {
        let dir = tempdir().unwrap();
        assert!(get_random_monkey_path(dir.path()).is_none());

        fs::create_dir(dir.path().join("subdir")).unwrap();
        File::create(dir.path().join("monkey.gif")).unwrap();

        let chosen = get_random_monkey_path(dir.path()).unwrap();
        assert_eq!(chosen.file_name().unwrap(), "monkey.gif");
    }

    #[test]
    fn picks_only_supported_audio_extensions_case_insensitively() {
        let dir = tempdir().unwrap();
        File::create(dir.path().join("notes.txt")).unwrap();
        File::create(dir.path().join("readme.md")).unwrap();
        assert!(get_random_sound_path(dir.path()).is_none());

        File::create(dir.path().join("CHIMP.MP3")).unwrap();
        let chosen = get_random_sound_path(dir.path()).unwrap();
        assert_eq!(chosen.file_name().unwrap(), "CHIMP.MP3");
    }

    #[test]
    fn returns_none_for_nonexistent_directory() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        assert!(get_random_monkey_path(&missing).is_none());
        assert!(get_random_sound_path(&missing).is_none());
    }
}
