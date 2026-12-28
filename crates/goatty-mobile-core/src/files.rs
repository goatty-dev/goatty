//! Small JSON files in the app's private directory.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Read `path`, or the default if there's nothing (readable) there. A file
/// that doesn't parse is kept as `<name>.broken`, not overwritten.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(text) = fs::read_to_string(path) else { return T::default() };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        log::error!("{}: {e}", path.display());
        let _ = fs::rename(path, path.with_extension("broken"));
        T::default()
    })
}

/// Replace `path` in one step, so a crash leaves the old or the new file.
pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list.json");
        assert!(load::<Vec<u32>>(&path).is_empty());
        save(&path, &vec![1, 2]).unwrap();
        assert_eq!(load::<Vec<u32>>(&path), [1, 2]);
        fs::write(&path, "[1, 2").unwrap();
        assert!(load::<Vec<u32>>(&path).is_empty());
        assert_eq!(fs::read_to_string(dir.path().join("list.broken")).unwrap(), "[1, 2");
    }
}
