// SPDX-License-Identifier: MIT OR Apache-2.0
//! Release identity from the package manifest bytes (CONTRACT-020 section 2.8).

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Value;

const MAX_MANIFEST_BYTES: usize = 1 << 20;

/// The installed release every routine call is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub id: String,
    pub sha256: String,
}

impl Release {
    /// `release` is exactly `{"manifest_base64": <standard base64>}`: the bytes of
    /// the package's `manifest.json`, at most 1 MiB, duplicate-member-free JSON
    /// with a string `releaseId` of 1 to 4,096 bytes.
    pub fn from_input(value: &Value) -> Result<Release, &'static str> {
        let object = value.as_object().ok_or("Release object required")?;
        if object.len() != 1 {
            return Err("Release requires exactly manifest_base64");
        }
        let encoded = object
            .get("manifest_base64")
            .and_then(Value::as_str)
            .ok_or("Release manifest required")?;
        if encoded.len() > MAX_MANIFEST_BYTES / 3 * 4 + 4 {
            return Err("Release manifest too large");
        }
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| "Release manifest must be standard base64")?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err("Release manifest too large");
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| "Release manifest must be UTF-8")?;
        let manifest = weft_core::json::checked_json_bounded(
            text,
            MAX_MANIFEST_BYTES,
            128,
            MAX_MANIFEST_BYTES,
        )
        .map_err(|_| "Release manifest must be bounded JSON")?;
        let id = manifest
            .get("releaseId")
            .and_then(Value::as_str)
            .ok_or("Release manifest releaseId required")?;
        if id.is_empty() || id.len() > 4096 {
            return Err("Release manifest releaseId length");
        }
        Ok(Release {
            id: id.to_string(),
            sha256: weft_core::json::sha256(&bytes),
        })
    }
}

#[cfg(test)]
pub(crate) fn test_release_input() -> Value {
    let manifest = br#"{"releaseId":"truss-catalog-runtime/0.76-candidate","files":[]}"#;
    serde_json::json!({"manifest_base64": STANDARD.encode(manifest)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn identity_is_the_manifest_bytes_digest() {
        let release = Release::from_input(&test_release_input()).unwrap();
        assert_eq!(release.id, "truss-catalog-runtime/0.76-candidate");
        assert_eq!(
            release.sha256,
            weft_core::json::sha256(
                br#"{"releaseId":"truss-catalog-runtime/0.76-candidate","files":[]}"#
            )
        );
        assert_eq!(release.sha256.len(), 64);
    }

    #[test]
    fn refuses_bad_manifests() {
        for bad in [
            json!({}),
            json!({"manifest_base64": 5}),
            json!({"manifest_base64": "e30=", "extra": 1}),
            json!({"manifest_base64": "e30"}), // padding required
            json!({"manifest_base64": STANDARD.encode(b"{}")}), // no releaseId
            json!({"manifest_base64": STANDARD.encode(br#"{"releaseId":""}"#)}),
            json!({"manifest_base64": STANDARD.encode(br#"{"releaseId":"a","releaseId":"b"}"#)}),
            json!({"manifest_base64": STANDARD.encode(br#"{"releaseId":7}"#)}),
            json!({"manifest_base64": STANDARD.encode([0xffu8, 0xfe])}),
            json!("text"),
        ] {
            assert!(Release::from_input(&bad).is_err(), "{bad}");
        }
    }
}
