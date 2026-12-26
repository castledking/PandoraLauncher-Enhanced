//! Prepare derived archives for old clients. The downloaded libraries and the
//! vanilla client stay in the normal integrity-checked cache, unchanged.
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

/// Quilt expects the source namespace to be named "official". In split Calamus
/// mappings this is the clientOfficial column, with a separate server column.
/// Quilt attempts to build jars for every namespace, so omit server-only names.
pub(super) fn quilt_mappings(source: &Path, dir: &Path) -> io::Result<PathBuf> {
    let mut jar = ZipArchive::new(File::open(source)?)?;
    let name = "mappings/mappings.tiny";
    let mut mappings = String::new();
    jar.by_name(name)?.read_to_string(&mut mappings)?;
    let Some((header, rows)) = mappings.split_once('\n') else {
        return Err(io::Error::other("Missing Calamus mapping header"));
    };
    if !header.split('\t').any(|field| field == "clientOfficial") {
        return Ok(source.to_owned());
    }
    if header != "v1\tintermediary\tclientOfficial\tserverOfficial" {
        return Err(io::Error::other("Unexpected split Calamus mapping header"));
    }
    let output = dir.join(format!("client-{}", source.file_name().unwrap().to_string_lossy()));
    let partial = dir.join(format!("{}.tmp", uuid::Uuid::new_v4()));
    let _cleanup = scopeguard::guard(&partial, |path| {
        let _ = std::fs::remove_file(path);
    });
    let mut writer = ZipWriter::new(File::create_new(&partial)?);
    writer.start_file(name, SimpleFileOptions::default())?;
    writeln!(writer, "v1\tintermediary\tofficial")?;
    for row in rows.lines() {
        let Some((client, _)) = row.rsplit_once('\t') else {
            continue;
        };
        if !client.ends_with('\t') {
            writeln!(writer, "{client}")?;
        }
    }
    writer.finish()?;
    std::fs::rename(&partial, &output)?;
    Ok(output)
}

/// Only explicitly enabled on vanilla clients. Later file names win, so installers
/// like ModLoader can be ordered before their patches with a numeric prefix.
pub(super) fn jar_mods(client: &Path, game: &Path) -> io::Result<PathBuf> {
    let folder = game.join("jarmods");
    std::fs::create_dir_all(&folder)?;
    let mut inputs = vec![client.to_owned()];
    for entry in std::fs::read_dir(&folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jar") || ext.eq_ignore_ascii_case("zip"))
        {
            inputs.push(path);
        }
    }
    if inputs.len() == 1 {
        return Ok(client.to_owned());
    }
    inputs[1..].sort();
    let output = game.join(".pandora-jarmods.jar");
    let partial = game.join(format!(".pandora-{}.tmp", uuid::Uuid::new_v4()));
    let _cleanup = scopeguard::guard(&partial, |path| {
        let _ = std::fs::remove_file(path);
    });
    let mut writer = ZipWriter::new(File::create_new(&partial)?);
    let mut names = HashSet::new();
    for input in inputs.iter().rev() {
        let mut archive = ZipArchive::new(File::open(input)?)?;
        for index in 0..archive.len() {
            let file = archive.by_index_raw(index)?;
            if file.is_dir() || file.name().starts_with("META-INF/") || !names.insert(file.name().to_owned()) {
                continue;
            }
            if file.enclosed_name().is_none() || file.is_symlink() {
                return Err(io::Error::other(format!("Invalid entry in {}", input.display())));
            }
            writer.raw_copy_file(file)?;
        }
    }
    writer.finish()?;
    std::fs::rename(&partial, &output)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(path: &Path, name: &str, text: &str) {
        let mut writer = ZipWriter::new(File::create(path).unwrap());
        writer.start_file(name, SimpleFileOptions::default()).unwrap();
        writer.write_all(text.as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn ordered_jar_mods_and_quilt_use_derived_files() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(dir.join("jarmods")).unwrap();
        let input = dir.join("original.jar");
        let name = "mappings/mappings.tiny";
        archive(&input, name, "v1\tintermediary\tclientOfficial\tserverOfficial\nCLASS\tC\tx\ty\n");
        let original = std::fs::read(&input).unwrap();
        let read = |p: PathBuf| {
            let mut jar = ZipArchive::new(File::open(p).unwrap()).unwrap();
            let mut text = String::new();
            jar.by_name(name).unwrap().read_to_string(&mut text).unwrap();
            text
        };
        assert_eq!(read(quilt_mappings(&input, &dir).unwrap()), "v1\tintermediary\tofficial\nCLASS\tC\tx\n");
        assert_eq!(jar_mods(&input, &dir).unwrap(), input);
        archive(&dir.join("jarmods/01.jar"), name, "first");
        archive(&dir.join("jarmods/02.zip"), name, "second");
        archive(&dir.join("jarmods/03.jar.disabled"), name, "disabled");
        assert_eq!(read(jar_mods(&input, &dir).unwrap()), "second");
        assert_eq!(std::fs::read(input).unwrap(), original);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
