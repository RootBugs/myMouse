use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// Capability toggles stored per trusted device. Mirrors backend trust model.
///
/// The default is deny-all so a missing capability in a stored entry is never
/// treated as granted. New pairings ask for [`Capabilities::all`] explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub input: bool,
    pub clipboard: bool,
    pub files: bool,
    pub screen: bool,
}

impl Capabilities {
    /// Explicitly grants every capability. Never used as a parse/load fallback.
    pub const fn all() -> Self {
        Self {
            input: true,
            clipboard: true,
            files: true,
            screen: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDeviceRecord {
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub paired_at_unix_ms: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct TrustStoreModel {
    devices: HashMap<String, TrustedDeviceRecord>,
}

fn sanitize_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

impl TrustStoreModel {
    /// Load one device entry at a time so a single malformed entry cannot
    /// discard every other trusted device. Skipped entries are logged; valid
    /// entries keep their exact grants and pins.
    pub fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(_) => return Self::default(),
        };
        let document: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => {
                eprintln!(
                    "warning: corrupt android trust store at {} ({error}), using empty store",
                    path.display()
                );
                return Self::default();
            }
        };
        let Some(devices) = document.get("devices").and_then(|value| value.as_object()) else {
            eprintln!(
                "warning: android trust store at {} has no device map, using empty store",
                path.display()
            );
            return Self::default();
        };

        let mut store = Self::default();
        for (key, value) in devices {
            match serde_json::from_value::<TrustedDeviceRecord>(value.clone()) {
                Ok(record) => {
                    let id = if record.device_id.is_empty() {
                        sanitize_id(key)
                    } else {
                        sanitize_id(&record.device_id)
                    };
                    if id.is_empty() {
                        eprintln!("warning: android trust store at {} has an unusable id {key:?}; skipped", path.display());
                        continue;
                    }
                    store.devices.insert(id, record);
                }
                Err(error) => {
                    eprintln!("warning: android trust store at {} has an invalid entry for {key:?} ({error}); entry skipped", path.display());
                }
            }
        }
        store
    }

    pub fn save(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        let temp = path.with_extension("tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        std::fs::write(&temp, json)?;
        std::fs::rename(&temp, path)
    }

    pub fn upsert(&mut self, record: TrustedDeviceRecord) {
        let id = sanitize_id(&record.device_id);
        self.devices.insert(id, record);
    }

    pub fn revoke(&mut self, device_id: &str) -> bool {
        self.devices.remove(&sanitize_id(device_id)).is_some()
    }

    pub fn get(&self, device_id: &str) -> Option<&TrustedDeviceRecord> {
        self.devices.get(&sanitize_id(device_id))
    }

    pub fn list(&self) -> Vec<TrustedDeviceRecord> {
        let mut values: Vec<_> = self.devices.values().cloned().collect();
        values.sort_by(|a, b| a.name.cmp(&b.name));
        values
    }

    pub fn is_trusted(&self, device_id: &str) -> bool {
        self.devices.contains_key(&sanitize_id(device_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_list_revoke() {
        let mut store = TrustStoreModel::default();
        store.upsert(TrustedDeviceRecord {
            device_id: "pc-1".into(),
            name: "PC".into(),
            capabilities: Capabilities::all(),
            fingerprint: Some("abc".into()),
            paired_at_unix_ms: 1,
        });
        assert!(store.is_trusted("pc-1"));
        assert_eq!(store.list().len(), 1);
        assert!(store.revoke("pc-1"));
        assert!(!store.is_trusted("pc-1"));
    }

    #[test]
    fn capabilities_default_to_deny_all_but_all_is_explicit() {
        assert!(!Capabilities::default().input);
        assert!(!Capabilities::default().screen);
        assert!(Capabilities::all().input);
        assert!(Capabilities::all().screen);
    }

    #[test]
    fn missing_capabilities_load_fail_closed_and_keep_the_device() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust.json");
        std::fs::write(
            &path,
            r#"{"devices":{"pc-1":{"device_id":"pc-1","name":"PC","paired_at_unix_ms":1}}}"#,
        )
        .unwrap();
        let store = TrustStoreModel::load(&path);
        assert!(store.is_trusted("pc-1"));
        assert_eq!(
            store.get("pc-1").unwrap().capabilities,
            Capabilities::default()
        );
    }

    #[test]
    fn one_malformed_entry_does_not_wipe_the_rest_of_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust.json");
        std::fs::write(
            &path,
            r#"{"devices":{
                "pc-good":{"device_id":"pc-good","name":"Good","capabilities":{"input":true,"clipboard":false,"files":false,"screen":false},"fingerprint":"aa","paired_at_unix_ms":1},
                "pc-bad":{"device_id":"pc-bad","name":"Bad","capabilities":"nope"},
                "pc-other":{"device_id":"pc-other","name":"Other","capabilities":{"input":false,"clipboard":false,"files":true,"screen":false},"paired_at_unix_ms":2}
            }}"#,
        )
        .unwrap();
        let store = TrustStoreModel::load(&path);
        assert!(store.is_trusted("pc-good"));
        assert!(store.get("pc-good").unwrap().capabilities.input);
        assert!(!store.is_trusted("pc-bad"));
        assert!(store.is_trusted("pc-other"));
        assert!(store.get("pc-other").unwrap().capabilities.files);
    }
}
