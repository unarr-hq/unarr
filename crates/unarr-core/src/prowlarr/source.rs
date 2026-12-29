//! Where the definitions come from (decision 7 of the phase): the copy
//! built into the image under everything, the `Definitions` folder over
//! it, and the Servarr server, as the original uses it, filling that
//! folder on start and every day (`UpdateLocalDefinitions`).

use std::io::Read;
use std::path::Path;

use anyhow::Context as _;

/// `https://indexers.prowlarr.com/{DEFINITION_BRANCH}/{DEFINITION_VERSION}/package.zip`.
pub const PACKAGE_URL: &str = "https://indexers.prowlarr.com/master/12/package.zip";

/// The definitions the original's server no longer gives, moved to C#
/// (`_definitionBlocklist`).
pub const BLOCKLIST: &[&str] = &[
    "aither",
    "animeworld",
    "audiobookbay",
    "beyond-hd-oneurl",
    "beyond-hd",
    "blutopia",
    "brsociety",
    "danishbytes",
    "datascene",
    "desitorrents",
    "hdbits",
    "lat-team",
    "mteamtp",
    "mteamtp2fa",
    "reelflix",
    "shareisland",
    "skipthecommercials",
    "tellytorrent",
];

/// In the folder, the names of the definitions the last package held, one
/// a line: what the server lists. The package is laid over the folder, so a
/// definition the server removed stays there, and its indexer still works.
pub const LISTED: &str = "listed.txt";

/// The largest package read.
const MAX_PACKAGE_BYTES: usize = 64 * 1024 * 1024;

/// The largest definition unpacked (the largest of the pin is under
/// 100 KiB), and the most the package may unpack to.
const MAX_DEFINITION_BYTES: u64 = 4 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;

/// Fetch the package and lay its files over the folder; how many files
/// were written. One update at a time (the one at start and the
/// scheduled one can meet); the package is read whole before anything is
/// written, and each file is written beside its place and renamed into
/// it, so a failed update leaves the folder as it was and a reader never
/// meets half a file.
pub async fn update(http: &reqwest::Client, url: &str, dir: &Path) -> anyhow::Result<usize> {
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = ONE_AT_A_TIME.lock().await;
    let response = http.get(url).send().await.context("fetching the definitions")?;
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!("HTTP request failed: [{}] [GET] at [{url}]", status.as_u16());
    }
    let data = crate::http::read_body(response, MAX_PACKAGE_BYTES)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || extract(&data, &dir))
        .await
        .context("extracting the definitions")?
}

/// `ExtractToDirectory(folder, overwrite: true)`, for the `.yml` files at
/// the archive's top level (the package holds nothing else).
pub fn extract(data: &[u8], dir: &Path) -> anyhow::Result<usize> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).context("reading package.zip")?;
    let mut files = Vec::new();
    let mut unpacked = 0u64;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name()?.to_string();
        if entry.is_dir()
            || name.contains('/')
            || name.contains('\\')
            || name.contains("..")
            || !name.ends_with(".yml")
        {
            continue;
        }
        let mut text = Vec::new();
        entry.take(MAX_DEFINITION_BYTES + 1).read_to_end(&mut text)?;
        if text.len() as u64 > MAX_DEFINITION_BYTES {
            anyhow::bail!("{name} is larger than {MAX_DEFINITION_BYTES} bytes");
        }
        unpacked += text.len() as u64;
        if unpacked > MAX_UNPACKED_BYTES {
            anyhow::bail!("package.zip unpacks to more than {MAX_UNPACKED_BYTES} bytes");
        }
        files.push((name, text));
    }
    let listed: Vec<&str> = files
        .iter()
        .filter_map(|(name, _)| name.strip_suffix(".yml"))
        .filter(|name| !BLOCKLIST.contains(name))
        .collect();
    let listed = (LISTED.to_string(), listed.join("\n").into_bytes());
    std::fs::create_dir_all(dir)?;
    for (name, text) in files.iter().chain([&listed]) {
        let target = dir.join(name);
        let partial = dir.join(format!(".{name}.{}.part", std::process::id()));
        std::fs::write(&partial, text)?;
        std::fs::rename(&partial, &target)?;
    }
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_package_is_laid_over_the_folder() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("a.yml", options).unwrap();
            zip.write_all(b"id: a\n").unwrap();
            zip.start_file("../evil.yml", options).unwrap();
            zip.write_all(b"x").unwrap();
            zip.start_file("readme.md", options).unwrap();
            zip.write_all(b"x").unwrap();
            zip.finish().unwrap();
        }
        let dir = std::env::temp_dir().join(format!("unarr-defs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.yml"), "old").unwrap();
        assert_eq!(extract(buf.get_ref(), &dir).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(dir.join("a.yml")).unwrap(), "id: a\n");
        assert!(!dir.join("readme.md").exists());
        assert_eq!(std::fs::read_to_string(dir.join(LISTED)).unwrap(), "a");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_broken_or_oversized_package_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("unarr-defs-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.yml"), "old").unwrap();
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("a.yml", options).unwrap();
            zip.write_all(b"id: a\n").unwrap();
            zip.start_file("big.yml", options).unwrap();
            zip.write_all(&vec![b' '; MAX_DEFINITION_BYTES as usize + 1])
                .unwrap();
            zip.finish().unwrap();
        }
        let whole = buf.into_inner();
        // An entry past the limit: nothing written, the first one included.
        assert!(extract(&whole, &dir)
            .unwrap_err()
            .to_string()
            .contains("big.yml is larger"));
        // A package cut short.
        assert!(extract(&whole[..whole.len() / 2], &dir).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("a.yml")).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
