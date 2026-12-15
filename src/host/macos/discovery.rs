//! Read static bundle files directly: plughost 0.4.2's discovery checks binaries
//! before moduleinfo, walks backup directories and also queries the AU registry.

use crate::host::{Candidate, CandidateStatus, Diagnostic, Format};
use objc2::DowncastTarget;
use objc2::encode::Encoding;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSJSONReadingOptions, NSJSONSerialization, NSNumber,
    NSPropertyListReadOptions, NSPropertyListSerialization, NSString,
};
use std::path::{Path, PathBuf};
use std::{fs, io};

pub(super) fn scan(directory: Option<&Path>) -> Result<Vec<Candidate>, Diagnostic> {
    let mut pending = Vec::new();
    for root in roots(directory, std::env::home_dir().as_deref()) {
        match root.canonicalize() {
            Ok(path) if path.is_dir() => pending.push(path),
            Ok(_) => return Err(invalid_directory(&root, "not a directory")),
            Err(e) if directory.is_none() && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(invalid_directory(&root, e)),
        }
    }

    let mut found = Vec::new();
    while let Some(path) = pending.pop() {
        if let Some(format) = Format::from_path(&path) {
            found.push(candidate(path, format));
        } else if !is_package_or_backup(&path) {
            let invalid = |e| invalid_directory(&path, e);
            for entry in fs::read_dir(&path).map_err(invalid)? {
                let entry = entry.map_err(invalid)?;
                if entry.file_type().map_err(invalid)?.is_dir() {
                    pending.push(entry.path());
                }
            }
        }
    }
    found.sort_by(|a, b| a.bundle.as_os_str().cmp(b.bundle.as_os_str()));
    Ok(found)
}

fn roots(directory: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    if let Some(directory) = directory {
        return vec![directory.to_owned()];
    }
    let mut roots = Vec::new();
    for base in [Path::new("/")].into_iter().chain(home) {
        let plugins = base.join("Library/Audio/Plug-Ins");
        roots.push(plugins.join("VST3"));
        roots.push(plugins.join("Components"));
    }
    roots
}

fn invalid_directory(path: &Path, error: impl std::fmt::Display) -> Diagnostic {
    Diagnostic::invalid("invalid_directory", format!("{}: {error}", path.display()))
}

// A renamed bundle such as Gain.vst3.old is not a vendor folder.
fn is_package_or_backup(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_ascii_lowercase();
    let name = name.to_string_lossy();
    let original = [".old", ".bak", ".backup", "~"]
        .into_iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(&name);
    let package = Path::new(original);
    Format::from_path(package).is_some()
        || matches!(
            package.extension().and_then(|ext| ext.to_str()),
            Some("clap" | "vst" | "app" | "bundle" | "aaxplugin" | "framework")
        )
}

#[derive(Default)]
struct Metadata {
    name: Option<String>,
    vendor: Option<String>,
    version: Option<String>,
}

fn candidate(bundle: PathBuf, format: Format) -> Candidate {
    let info = autoreleasepool(|_| {
        let mut metadata = match format {
            Format::Vst3 => vst3(&bundle).unwrap_or_default(),
            Format::AudioUnit => Metadata::default(),
        };
        if (metadata.name.is_none() || metadata.version.is_none())
            && let Some(plist) = bundle_metadata(&bundle, format)
        {
            metadata.name = metadata.name.or(plist.name);
            metadata.vendor = metadata.vendor.or(plist.vendor);
            metadata.version = metadata.version.or(plist.version);
        }
        metadata
    });
    Candidate {
        bundle,
        format,
        status: if info.name.is_some() {
            CandidateStatus::Discovered
        } else {
            CandidateStatus::MissingMetadata
        },
        name: info.name,
        vendor: info.vendor,
        version: info.version,
    }
}

fn data(path: PathBuf) -> Option<Retained<NSData>> {
    // A malformed bundle must not make discovery read a device or an entire
    // binary as metadata. Keep the candidate even when we skip the record.
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
        return None;
    }
    Some(NSData::with_bytes(&fs::read(path).ok()?))
}

fn field<T: DowncastTarget>(dict: &NSDictionary, key: &str) -> Option<Retained<T>> {
    dict.objectForKey(&NSString::from_str(key))?.downcast().ok()
}

fn text(dict: &NSDictionary, key: &str) -> Option<String> {
    let value = field::<NSString>(dict, key)?.to_string();
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn entries(dict: &NSDictionary, key: &str) -> impl Iterator<Item = Retained<NSDictionary>> {
    let array = field::<NSArray>(dict, key).unwrap_or_else(NSArray::new);
    (0..array.len()).filter_map(move |i| array.objectAtIndex(i).downcast().ok())
}

fn vst3(bundle: &Path) -> Option<Metadata> {
    let data = data(bundle.join("Contents/Resources/moduleinfo.json"))?;
    let module = NSJSONSerialization::JSONObjectWithData_options_error(
        &data,
        NSJSONReadingOptions::JSON5Allowed,
    )
    .ok()?
    .downcast::<NSDictionary>()
    .ok()?;
    let class = entries(&module, "Classes")
        .find(|c| text(c, "Category").as_deref() == Some("Audio Module Class"));
    let attribute = |key| {
        class
            .as_deref()
            .and_then(|c| text(c, key))
            .or_else(|| text(&module, key))
    };
    Some(Metadata {
        name: attribute("Name"),
        vendor: attribute("Vendor").or_else(|| {
            let factory = field::<NSDictionary>(&module, "Factory Info")?;
            text(&factory, "Vendor")
        }),
        version: attribute("Version"),
    })
}

fn component_version(unit: &NSDictionary) -> Option<String> {
    let number = field::<NSNumber>(unit, "version")?;
    // Foundation also represents plist booleans (char) and reals as NSNumber.
    if matches!(
        number.encoding(),
        Encoding::Char | Encoding::Float | Encoding::Double
    ) {
        return None;
    }
    let packed = u32::try_from(number.as_i64()).ok()?;
    let major = packed >> 16;
    let minor = (packed >> 8) & 0xff;
    let patch = packed & 0xff;
    Some(format!("{major}.{minor}.{patch}"))
}

fn bundle_metadata(bundle: &Path, format: Format) -> Option<Metadata> {
    let data = data(bundle.join("Contents/Info.plist"))?;
    // SAFETY: null opts out of the optional property-list format output.
    let info = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &data,
            NSPropertyListReadOptions::Immutable,
            std::ptr::null_mut(),
        )
    }
    .ok()?
    .downcast::<NSDictionary>()
    .ok()?;
    let mut name = None;
    let mut component = None;
    if format == Format::AudioUnit {
        for unit in entries(&info, "AudioComponents") {
            if let Some(title) = text(&unit, "name") {
                name = Some(title);
                component = Some(unit);
                break;
            }
            // Even an unnamed component can supply a version.
            component.get_or_insert(unit);
        }
    }
    let mut vendor = None;
    if let Some((maker, title)) = name.as_deref().and_then(|s| s.split_once(':'))
        && !maker.trim().is_empty()
        && !title.trim().is_empty()
    {
        vendor = Some(maker.trim().to_owned());
        name = Some(title.trim().to_owned());
    }
    Some(Metadata {
        name: name
            .or_else(|| text(&info, "CFBundleDisplayName"))
            .or_else(|| text(&info, "CFBundleName")),
        vendor,
        version: text(&info, "CFBundleShortVersionString")
            .or_else(|| text(&info, "CFBundleVersion"))
            .or_else(|| component.as_deref().and_then(component_version)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_directory_replaces_both_libraries() {
        let home = Some(Path::new("/Users/test"));
        assert_eq!(
            roots(None, home),
            [
                "/Library/Audio/Plug-Ins/VST3",
                "/Library/Audio/Plug-Ins/Components",
                "/Users/test/Library/Audio/Plug-Ins/VST3",
                "/Users/test/Library/Audio/Plug-Ins/Components",
            ]
            .map(PathBuf::from)
        );
        let custom = Path::new("local");
        assert_eq!(roots(Some(custom), home), [custom]);
    }

    #[test]
    fn an_empty_directory_is_valid_but_a_missing_directory_or_file_is_not() {
        let temp = tempfile::tempdir().unwrap();
        assert!(scan(Some(temp.path())).unwrap().is_empty());
        let path = temp.path().join("missing");
        assert_eq!(scan(Some(&path)).unwrap_err().kind, "invalid_directory");
        fs::write(&path, []).unwrap();
        assert_eq!(scan(Some(&path)).unwrap_err().kind, "invalid_directory");
    }

    #[test]
    fn vst3_reads_json5_audio_class_metadata_without_an_executable() {
        let temp = tempfile::tempdir().unwrap();
        let resources = temp.path().join("Effect.vst3/Contents/Resources");
        fs::create_dir_all(&resources).unwrap();
        let file = resources.join("moduleinfo.json");
        fs::write(
            &file,
            r#"{
                "Factory Info": { "Vendor": "Maker" },
                "Classes": [
                    { "Category": "Component Controller Class", "Name": "UI" },
                    { "Category": "Audio Module Class", "Name": "Gain",
                      "Vendor": "", "Version": "1.2", },
                ],
            }"#,
        )
        .unwrap();
        let found = scan(Some(temp.path())).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].status, CandidateStatus::Discovered);
        assert_eq!(found[0].name.as_deref(), Some("Gain"));
        assert_eq!(found[0].vendor.as_deref(), Some("Maker"));
        assert_eq!(found[0].version.as_deref(), Some("1.2"));

        fs::write(file, "{").unwrap();
        assert_eq!(
            scan(Some(temp.path())).unwrap()[0].status,
            CandidateStatus::MissingMetadata
        );
    }

    #[test]
    fn audio_unit_reads_the_local_component_not_a_registry_entry() {
        let temp = tempfile::tempdir().unwrap();
        let contents = temp.path().join("Effect.component/Contents");
        fs::create_dir_all(&contents).unwrap();
        fs::write(
            contents.join("Info.plist"),
            r#"<plist version="1.0"><dict>
                <key>AudioComponents</key><array><dict>
                    <key>name</key><string>Maker: Gain &amp; Trim</string>
                    <key>version</key><integer>65536</integer>
                </dict></array>
                <key>CFBundleShortVersionString</key><string>1.2</string>
                <key>CFBundleVersion</key><string>321</string>
            </dict></plist>"#,
        )
        .unwrap();
        let found = scan(Some(temp.path())).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].status, CandidateStatus::Discovered);
        assert_eq!(found[0].name.as_deref(), Some("Gain & Trim"));
        assert_eq!(found[0].vendor.as_deref(), Some("Maker"));
        assert_eq!(found[0].version.as_deref(), Some("1.2"));
    }

    #[test]
    fn audio_unit_version_falls_back_to_the_same_component_as_the_name() {
        let temp = tempfile::tempdir().unwrap();
        let contents = temp.path().join("Effect.component/Contents");
        fs::create_dir_all(&contents).unwrap();
        for (version, expected) in [
            ("<integer>65536</integer>", Some("1.0.0")),
            ("<integer>66051</integer>", Some("1.2.3")),
            ("<integer>4294967295</integer>", Some("65535.255.255")),
            ("<integer>4294967296</integer>", None),
            ("<integer>-1</integer>", None),
            ("<string>invalid</string>", None),
            ("<real>1.5</real>", None),
            ("<true/>", None),
        ] {
            let plist = format!(
                r#"<plist version="1.0"><dict>
                    <key>AudioComponents</key><array>
                        <dict><key>version</key><integer>131072</integer></dict>
                        <dict>
                            <key>name</key><string>Maker: Gain</string>
                            <key>version</key>{version}
                        </dict>
                    </array>
                </dict></plist>"#
            );
            fs::write(contents.join("Info.plist"), plist).unwrap();
            let found = scan(Some(temp.path())).unwrap();
            assert_eq!(found[0].name.as_deref(), Some("Gain"));
            assert_eq!(found[0].version.as_deref(), expected, "{version}");
        }
    }

    #[test]
    fn unnamed_audio_unit_still_has_a_version() {
        let temp = tempfile::tempdir().unwrap();
        let contents = temp.path().join("Effect.component/Contents");
        fs::create_dir_all(&contents).unwrap();
        fs::write(
            contents.join("Info.plist"),
            r#"<plist version="1.0"><dict>
                <key>AudioComponents</key><array><dict>
                    <key>version</key><integer>65536</integer>
                </dict></array>
            </dict></plist>"#,
        )
        .unwrap();
        let found = scan(Some(temp.path())).unwrap();
        assert_eq!(found[0].status, CandidateStatus::MissingMetadata);
        assert_eq!(found[0].version.as_deref(), Some("1.0.0"));
    }

    #[test]
    fn scan_keeps_duplicates_in_path_order_and_stops_at_bundles_and_backups() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for path in [
            "Z/Copy.vst3",
            "A.Co/FX/Copy.vst3/Contents/Hidden.component",
            "Middle.COMPONENT/Nested.vst3",
            "Acme.Audio.VST3.Tools/Gain.vst3",
            "Host.framework/Hidden.vst3",
            "Old.VST3.old/Hidden.component",
            "Old.component.bak/Hidden.vst3",
            "Old.vst3~/Hidden.component",
            "Other.clap/Hidden.vst3",
        ] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        fs::write(root.join("NotABundle.vst3"), []).unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();

        let found = scan(Some(&root)).unwrap();
        assert_eq!(
            found.iter().map(|c| &c.bundle).collect::<Vec<_>>(),
            [
                &root.join("A.Co/FX/Copy.vst3"),
                &root.join("Acme.Audio.VST3.Tools/Gain.vst3"),
                &root.join("Middle.COMPONENT"),
                &root.join("Z/Copy.vst3"),
            ]
        );
        assert_eq!(found[0].format, Format::Vst3);
        assert_eq!(found[2].format, Format::AudioUnit);
        for candidate in found {
            assert_eq!(candidate.status, CandidateStatus::MissingMetadata);
            assert_eq!(
                (candidate.name, candidate.vendor, candidate.version),
                (None, None, None)
            );
        }
    }
}
