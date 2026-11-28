//! Bundle snapshot assembly from metadata + factory classes.

use crate::vst3_host_adapter::Vst3HostPlatform;
use signal_plugin::{
    PluginDescriptor, PluginFormat, PluginIoLayout, PluginLifecycleContract,
    PluginProcessingContract, PluginStateContract,
};
use std::{fs, io, path::Path};

#[cfg(not(target_os = "macos"))]
use libloading::Library;

use super::derive::*;
use super::paths::{
    candidate_moduleinfo_paths, preflight_vendor_scan_access, read_vst3_bundle_info,
};
use super::scan_helper::load_vst3_factory_classes_with_helper;
use super::types::*;

pub(crate) fn read_vst3_bundle_snapshot(
    bundle_root: &Path,
    platform: Vst3HostPlatform,
) -> io::Result<Vst3BundleSnapshot> {
    let bundle = read_vst3_bundle_info(bundle_root)?;
    preflight_vendor_scan_access(&bundle)?;
    let (factory_vendor, factory_classes) = read_vst3_factory_snapshot(bundle_root, platform)?;
    let component_classes = factory_classes
        .iter()
        .filter(|class| class.role == Vst3FactoryClassRole::Component)
        .cloned()
        .collect::<Vec<_>>();
    if component_classes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing VST3 component classes",
        ));
    }

    let component_count = component_classes.len();
    let plugins = component_classes
        .iter()
        .map(|component| {
            let controller = match_vst3_controller(component, &factory_classes, component_count);
            let is_instrument = class_is_instrument(component);
            let plugin_type_id = if component_count == 1 {
                bundle
                    .signal_plugin_type_id
                    .clone()
                    .unwrap_or_else(|| derive_plugin_type_id(&bundle, component))
            } else {
                derive_plugin_type_id(&bundle, component)
            };
            let io_layout = derive_io_layout(&bundle, is_instrument);
            let features = bundle
                .signal_features
                .clone()
                .unwrap_or_else(|| default_features(is_instrument));
            Ok(Vst3ModuleMetadata {
                plugin_type_id,
                class_id: component.class_id.clone(),
                controller_class_id: controller.as_ref().map(|class| class.class_id.clone()),
                category: component.category.clone(),
                vendor: component
                    .vendor()
                    .unwrap_or_else(|| fallback_vendor(&bundle, factory_vendor.as_deref())),
                name: component.name.clone(),
                version: component.version().unwrap_or_else(|| {
                    bundle
                        .version
                        .clone()
                        .unwrap_or_else(|| "0.1.0".to_string())
                }),
                audio_inputs: io_layout.audio_inputs,
                audio_outputs: io_layout.audio_outputs,
                midi_inputs: io_layout.midi_inputs,
                midi_outputs: io_layout.midi_outputs,
                features,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;

    Ok(Vst3BundleSnapshot {
        plugins,
        factory_classes,
    })
}

pub(crate) fn metadata_io_layout(metadata: &Vst3ModuleMetadata) -> PluginIoLayout {
    PluginIoLayout {
        audio_inputs: metadata.audio_inputs,
        audio_outputs: metadata.audio_outputs,
        midi_inputs: metadata.midi_inputs,
        midi_outputs: metadata.midi_outputs,
    }
}

pub(crate) fn metadata_descriptor(metadata: &Vst3ModuleMetadata) -> PluginDescriptor {
    let io_layout = metadata_io_layout(metadata);
    let mut descriptor = PluginDescriptor::new(
        metadata.plugin_type_id.clone(),
        metadata.vendor.clone(),
        metadata.name.clone(),
        PluginFormat::Vst3,
    )
    .with_version(metadata.version.as_str())
    .with_audio_buses(io_layout.main_audio_buses())
    // Scan-time parameter inventory is intentionally EMPTY: real inventories
    // arrive at load time via IEditController (g11.031, mirrors CLAP).
    .with_parameters(Vec::new())
    .with_state_contract(PluginStateContract {
        supports_snapshot: true,
        supports_reset: true,
        supports_bypass: true,
        exposes_latency: true,
        exposes_tail: true,
    })
    .with_lifecycle_contract(PluginLifecycleContract {
        requires_main_thread_for_state: false,
        supports_prepare: true,
        supports_activate: true,
        supports_reset_while_active: true,
    })
    .with_processing_contract(PluginProcessingContract {
        max_block_frames: 2048,
        sample_accurate_automation: true,
        accepts_midi: metadata.midi_inputs > 0,
        accepts_note_events: metadata.midi_inputs > 0,
        supports_note_expression: metadata.midi_inputs > 0,
        produces_midi: metadata.midi_outputs > 0,
        silence_aware: true,
    });
    descriptor.features = metadata.features.clone();
    descriptor
}

const MAX_MODULEINFO_JSON5_DEPTH: usize = 128;

fn check_json5_nesting_depth(input: &str, max_depth: usize) -> Result<(), String> {
    let bytes = input.as_bytes();
    let mut index = 0;
    let mut depth = 0usize;

    while index < bytes.len() {
        match bytes[index] {
            b'"' | b'\'' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index = (index + 2).min(bytes.len());
                    } else if bytes[index] == quote {
                        index += 1;
                        break;
                    } else {
                        index += 1;
                    }
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index += 2;
                while index < bytes.len() {
                    if bytes[index] == b'\n' || bytes[index] == b'\r' {
                        break;
                    }
                    if matches!(bytes.get(index..index + 3), Some([0xe2, 0x80, 0xa8 | 0xa9])) {
                        index += 3;
                        break;
                    }
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            b'{' | b'[' => {
                depth += 1;
                if depth > max_depth {
                    return Err(format!("nesting depth exceeds limit of {max_depth}"));
                }
                index += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                index += 1;
            }
            _ => {
                index += 1;
            }
        }
    }

    Ok(())
}

fn parse_moduleinfo_json5(contents: &str) -> Result<ModuleInfoDocument, String> {
    check_json5_nesting_depth(contents, MAX_MODULEINFO_JSON5_DEPTH)?;
    json5::from_str::<ModuleInfoDocument>(contents).map_err(|error| error.to_string())
}

pub(crate) fn read_vst3_factory_snapshot(
    bundle_root: &Path,
    platform: Vst3HostPlatform,
) -> io::Result<(Option<String>, Vec<Vst3FactoryClass>)> {
    let mut moduleinfo_error = None;
    if let Some(moduleinfo_path) = candidate_moduleinfo_paths(bundle_root)
        .into_iter()
        .find(|path| path.is_file())
    {
        match parse_moduleinfo_json5(&fs::read_to_string(moduleinfo_path)?) {
            Ok(document) => {
                let vendor = document
                    .factory_info
                    .and_then(|factory| factory.vendor)
                    .or_else(|| {
                        document
                            .classes
                            .iter()
                            .find_map(|class| class.vendor.clone())
                    });
                let classes = document
                    .classes
                    .into_iter()
                    .map(|class| Vst3FactoryClass {
                        role: role_from_category(&class.category),
                        class_id: class.cid,
                        category: class.category,
                        name: class.name,
                        vendor: class.vendor,
                        version: class.version,
                        subcategories: class.subcategories,
                    })
                    .collect::<Vec<_>>();
                if !classes.is_empty() {
                    return Ok((vendor, classes));
                }
                moduleinfo_error = Some("missing VST3 classes in moduleinfo.json".to_string());
            }
            Err(error) => {
                moduleinfo_error = Some(format!("invalid VST3 moduleinfo.json: {error}"));
            }
        }
    }
    match load_vst3_factory_classes_with_helper(bundle_root, platform) {
        Ok(snapshot) => Ok(snapshot),
        Err(error) if moduleinfo_error.is_some() => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}; factory fallback failed: {error}",
                moduleinfo_error.expect("checked moduleinfo error")
            ),
        )),
        Err(error) => Err(error),
    }
}

/// Whether `moduleinfo.json` explicitly advertises `class_id` as a component.
/// Hosting uses this to safely recover from vendors that ship stale generated
/// class IDs while their binary exposes one unambiguous component class.
pub(crate) fn moduleinfo_declares_component_class(bundle_root: &Path, class_id: &str) -> bool {
    candidate_moduleinfo_paths(bundle_root)
        .into_iter()
        .find(|path| path.is_file())
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|contents| parse_moduleinfo_json5(&contents).ok())
        .is_some_and(|document| {
            document.classes.into_iter().any(|class| {
                role_from_category(&class.category) == Vst3FactoryClassRole::Component
                    && class.cid.eq_ignore_ascii_case(class_id)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_bundle_dir(label: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time should advance")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "signal-vst3-snapshot-{label}-{}-{stamp}.vst3",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("Contents").join("Resources"))
            .expect("temp bundle directory should be created");
        dir
    }

    #[test]
    fn json5_depth_guard_rejects_excessive_nesting() {
        let nested = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        let error = parse_moduleinfo_json5(&nested)
            .err()
            .expect("deeply nested input must fail");
        assert!(
            error.contains("nesting depth exceeds limit"),
            "unexpected error: {error}"
        );

        let at_limit = format!(
            "{}{}",
            "[".repeat(MAX_MODULEINFO_JSON5_DEPTH),
            "]".repeat(MAX_MODULEINFO_JSON5_DEPTH)
        );
        assert!(check_json5_nesting_depth(&at_limit, MAX_MODULEINFO_JSON5_DEPTH).is_ok());

        let over_limit = format!(
            "{}{}",
            "[".repeat(MAX_MODULEINFO_JSON5_DEPTH + 1),
            "]".repeat(MAX_MODULEINFO_JSON5_DEPTH + 1)
        );
        assert!(check_json5_nesting_depth(&over_limit, MAX_MODULEINFO_JSON5_DEPTH).is_err());
    }

    #[test]
    fn json5_depth_guard_ignores_brackets_in_strings_and_comments() {
        let brackets = "[".repeat(MAX_MODULEINFO_JSON5_DEPTH * 2);
        let input = format!(
            r#"{{
                // {brackets}
                /* {brackets} */
                "Name": "{brackets}\"escaped\\{brackets}",
                'Single': '{brackets}\'escaped\\{brackets}',
                "Classes": [
                    {{
                        "CID": "0123456789ABCDEF0123456789ABCDEF",
                        "Category": "Audio Module Class",
                        "Name": "Depth Safe",
                    }},
                ],
            }}"#
        );
        let parsed = parse_moduleinfo_json5(&input).expect("valid json5 with bracket strings");
        assert_eq!(parsed.classes.len(), 1);
    }

    #[test]
    fn deeply_nested_moduleinfo_takes_malformed_fallback_path() {
        let bundle = temp_bundle_dir("deep-nesting");
        let moduleinfo = bundle
            .join("Contents")
            .join("Resources")
            .join("moduleinfo.json");
        let payload = format!(
            "{}{}",
            "{".repeat(MAX_MODULEINFO_JSON5_DEPTH + 64),
            "}".repeat(MAX_MODULEINFO_JSON5_DEPTH + 64)
        );
        fs::write(&moduleinfo, payload).expect("moduleinfo should be written");

        assert!(!moduleinfo_declares_component_class(
            &bundle,
            "0123456789ABCDEF0123456789ABCDEF"
        ));

        let error = read_vst3_factory_snapshot(&bundle, Vst3HostPlatform::MacOs)
            .expect_err("bundle without binary should fail after fallback");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(
            error.to_string().contains("invalid VST3 moduleinfo.json")
                && error.to_string().contains("factory fallback failed"),
            "unexpected fallback error: {error}"
        );

        let _ = fs::remove_dir_all(&bundle);
    }
}
