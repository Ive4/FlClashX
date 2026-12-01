use base64::{Engine, prelude::BASE64_STANDARD};
use flclash_config_data::{LegacyArchive, LegacyArchiveFormat};
use std::io::{self, Cursor, Read, Write};
use tar::{Builder, EntryType, Header};
use xz2::write::XzEncoder;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const BASE: &[(&str, &[u8])] = &[
    ("config.json", br#"{"version":1,"currentProfileId":12}"#),
    ("database.sqlite", b"source database"),
    ("profiles/12.yaml", b"mode: rule"),
    ("scripts/7.js", b"omit script"),
    ("providers/rules/example.txt", b"omit resource"),
    ("mitm/resources/private.key", b"omit sensitive resource"),
];

// TarEncoder from archive 4.5.2 (v0.9.4) and ZipFileEncoder from archive 4.3.0 (v0.9.5).
const DART_TAR_XZ: &str = concat!(
    "/Td6WFoAAATm1rRGAgAhARYAAAB0L+Wj4Bf/AQBdADGbyhiH//abAJxwu1wC7P3XVRBuQtNBXWTHqmgop4Ob5yrPdQeR7KC",
    "WiWg1WIjWHMA/V0NFETdWayVlNeKa9TknNVoPHsry8Bf5O4tnEhqTa1jy5sSYtR4qBPXb+ydYPBwB7L+iOQrNq3tTmdKI52A",
    "pgKs5jiQIrZtWiMAZJ+EkZPquZ55rmfD4LmTuA5+TCynGPg/R9CAn1kLXpuL1NzoVUXyQTiW4mVVppfjhu5czY/6B198mVd",
    "Zee65mvV4WPXS183HQSFtLtkLQwj8/zvvU21mq5JalwVsiQCK6wRucdPTBJCCFgq5DJeehq9Yi3M440c1Kld9EzmPwxStJNg",
    "AAVXMx2p7Sdo4AAZwCgDAAAC4CAxqxxGf7AgAAAAAEWVo=",
);
const DART_ZIP: &str = concat!(
    "UEsDBBQAAAgIAOGEgV3YYP3aJQAAACMAAAALAAAAY29uZmlnLmpzb26rVipLLSrOzM9TsjLUUUouLSpKzSsJKMpPy8xJ9UxRsjI0",
    "qgUAUEsDBBQAAAgIAOGEgV34PGmlEQAAAA8AAAAPAAAAZGF0YWJhc2Uuc3FsaXRlK84vLUpOVUhJLElMSixOBQBQSwMEFAAACAgA",
    "4YSBXd8c2soMAAAACgAAABAAAABwcm9maWxlcy8xMi55YW1sy81PSbVSKCrNSQUAUEsBAhQAFAAACAgA4YSBXdhg/dolAAAAIwAA",
    "AAsAAAAAAAAAAAAAAKQBAAAAAGNvbmZpZy5qc29uUEsBAhQAFAAACAgA4YSBXfg8aaURAAAADwAAAA8AAAAAAAAAAAAAALaBTgAA",
    "AGRhdGFiYXNlLnNxbGl0ZVBLAQIUABQAAAgIAOGEgV3fHNrKDAAAAAoAAAAQAAAAAAAAAAAAAAC2gYwAAABwcm9maWxlcy8xMi55",
    "YW1sUEsFBgAAAAADAAMAtAAAAMYAAAAAAA==",
);

fn tar_xz(entries: &[(&str, &[u8], EntryType)]) -> Vec<u8> {
    let mut tar = Builder::new(XzEncoder::new(Vec::new(), 1));
    for (name, bytes, entry_type) in entries {
        let mut header = Header::new_ustar();
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(*entry_type);
        header.set_mode(0o600);
        header.set_size(bytes.len() as u64);
        header.set_cksum();
        tar.append(&header, *bytes).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn regular<'a>(entries: &[(&'a str, &'a [u8])]) -> Vec<(&'a str, &'a [u8], EntryType)> {
    entries
        .iter()
        .map(|&(name, bytes)| (name, bytes, EntryType::Regular))
        .collect()
}

fn error(bytes: &[u8], field: &str) {
    match LegacyArchive::read(bytes) {
        Ok(_) => panic!("archive unexpectedly staged"),
        Err(error) => assert_eq!(error.field.as_deref(), Some(field)),
    }
}

#[test]
fn stages_the_same_allowlisted_files_for_both_legacy_formats() {
    for (format, data) in [
        (LegacyArchiveFormat::TarXz, tar_xz(&regular(BASE))),
        (LegacyArchiveFormat::Zip, zip(BASE)),
    ] {
        let archive = LegacyArchive::read(data.as_slice()).unwrap();
        assert_eq!(archive.format(), format);
        let root = archive.directory().to_owned();
        for (name, bytes) in &BASE[..3] {
            assert_eq!(std::fs::read(root.join(name)).unwrap(), *bytes);
        }
        for (name, _) in &BASE[3..] {
            assert!(!root.join(name).exists());
        }
        let omitted = archive.omitted();
        assert!(!omitted.scripts && omitted.providers && omitted.secure);
        drop(archive);
        assert!(!root.exists());
    }
}

#[test]
fn skips_unusable_scripts_and_preserves_the_profile_scope() {
    let oversized = vec![b'x'; flclash_config_data::profile_script::MAX_SCRIPT_BYTES + 1];
    for (name, content) in [
        ("scripts/7.js", oversized.as_slice()),
        ("scripts/7.js", b" \n"),
        ("scripts/7.js", b"\xff"),
        ("scripts/07.js", b"unmatched name"),
    ] {
        let entries = [BASE[0], BASE[1], BASE[2], (name, content)];
        let bytes = zip(&entries);
        let archive = LegacyArchive::read(bytes.as_slice()).unwrap();
        assert!(archive.omitted().scripts);
        assert_eq!(
            std::fs::read(archive.directory().join(BASE[2].0)).unwrap(),
            BASE[2].1
        );
    }
    let bytes = zip(BASE);
    let settings = LegacyArchive::read_selected(bytes.as_slice(), false).unwrap();
    assert!(settings.omitted().scripts);
    assert!(!settings.directory().join("profiles").exists());
}

#[test]
fn reads_files_written_by_both_shipped_dart_encoders() {
    for (format, encoded) in [
        (LegacyArchiveFormat::TarXz, DART_TAR_XZ),
        (LegacyArchiveFormat::Zip, DART_ZIP),
    ] {
        let bytes = BASE64_STANDARD.decode(encoded).unwrap();
        let archive = LegacyArchive::read(bytes.as_slice()).unwrap();
        assert_eq!(archive.format(), format);
        for (name, bytes) in &BASE[..3] {
            assert_eq!(
                std::fs::read(archive.directory().join(name)).unwrap(),
                *bytes
            );
        }
        assert_eq!(
            archive.omitted().providers,
            format == LegacyArchiveFormat::TarXz
        );
    }
}

#[test]
fn rejects_missing_files_and_corrupt_payloads_in_both_formats() {
    for entries in [&BASE[..1], &BASE[1..2]] {
        error(&tar_xz(&regular(entries)), "legacyArchive");
        error(&zip(entries), "legacyArchive");
    }
    for mut bytes in [tar_xz(&regular(BASE)), zip(BASE)] {
        bytes.truncate(bytes.len() - 3);
        error(&bytes, "legacyArchive");
    }
    error(b"{\"app\":\"FlClashX\",\"schema\":2}", "legacyArchive");
}

#[test]
fn rejects_traversal_duplicates_and_links() {
    for name in [
        "../outside",
        "C:/outside",
        "profiles/../config.json",
        "profiles\\12.yaml",
    ] {
        let mut entries = BASE.to_vec();
        entries.push((name, b"outside"));
        error(&tar_xz(&regular(&entries)), "legacyArchive");
        error(&zip(&entries), "legacyArchive");
    }
    let mut entries = regular(BASE);
    entries.push(("database.sqlite", b"duplicate", EntryType::Regular));
    error(&tar_xz(&entries), "legacyArchive");
    let mut entries = regular(BASE);
    entries.push(("profiles/13.yaml", b"", EntryType::Symlink));
    error(&tar_xz(&entries), "legacyArchive");

    let mut entries = BASE.to_vec();
    entries.push(("profiles/13.yaml", b"duplicate"));
    let mut bytes = zip(&entries);
    for offset in 0..bytes.len() - b"profiles/13.yaml".len() {
        if bytes[offset..].starts_with(b"profiles/13.yaml") {
            bytes[offset..offset + b"profiles/12.yaml".len()].copy_from_slice(b"profiles/12.yaml");
        }
    }
    error(&bytes, "legacyArchive");

    let mut symlink = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in BASE {
        symlink
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        symlink.write_all(bytes).unwrap();
    }
    symlink
        .add_symlink(
            "profiles/13.yaml",
            "../config.json",
            SimpleFileOptions::default(),
        )
        .unwrap();
    error(&symlink.finish().unwrap().into_inner(), "legacyArchive");
}

#[test]
fn bounds_config_separately_from_the_archive() {
    let config = vec![b'x'; 1024 * 1024 + 1];
    let entries = [("config.json", config.as_slice()), BASE[1]];
    error(&tar_xz(&regular(&entries)), "legacyArchiveSize");
    error(&zip(&entries), "legacyArchiveSize");
}

#[test]
fn bounds_wire_and_total_expanded_size() {
    const MAX_EXPANDED: u64 = 128 * 1024 * 1024;
    const MAX_ARCHIVE: u64 = MAX_EXPANDED + 1024 * 1024;
    let wire = (&b"\xfd7zXZ\0"[..]).chain(io::repeat(0).take(MAX_ARCHIVE));
    assert!(matches!(
        LegacyArchive::read(wire),
        Err(error) if error.field.as_deref() == Some("legacyArchiveSize")
    ));

    let mut compressed = XzEncoder::new(Vec::new(), 0);
    io::copy(&mut io::repeat(0).take(MAX_EXPANDED + 1), &mut compressed).unwrap();
    error(&compressed.finish().unwrap(), "legacyArchiveSize");

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in &BASE[..2] {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.start_file("providers/rules/large.bin", options)
        .unwrap();
    io::copy(&mut io::repeat(0).take(MAX_EXPANDED), &mut zip).unwrap();
    error(&zip.finish().unwrap().into_inner(), "legacyArchiveSize");
}
