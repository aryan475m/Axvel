//! Prefixed ULID newtype identifiers used across Axvel.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ulid::Ulid;

use crate::error::ProtocolError;

macro_rules! define_prefixed_id {
    ($name:ident, $prefix:expr, $doc:expr) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Prefix prepended to the ULID payload.
            pub const PREFIX: &'static str = $prefix;

            /// Generate a new time-ordered identifier with a fresh ULID.
            #[must_use]
            pub fn new() -> Self {
                Self(format!("{}{}", Self::PREFIX, Ulid::generate()))
            }

            /// Return the full prefixed identifier string.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Parse and validate an identifier string with this type's prefix and ULID body.
            pub fn parse(raw: &str) -> Result<Self, ProtocolError> {
                let Some(rest) = raw.strip_prefix(Self::PREFIX) else {
                    return Err(ProtocolError::InvalidId {
                        kind: stringify!($name),
                        value: raw.to_owned(),
                        reason: format!("must start with '{}'", Self::PREFIX),
                    });
                };
                Ulid::from_string(rest).map_err(|err| ProtocolError::InvalidId {
                    kind: stringify!($name),
                    value: raw.to_owned(),
                    reason: err.to_string(),
                })?;
                Ok(Self(raw.to_owned()))
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = ProtocolError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::parse(s)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                Self::parse(&raw).map_err(serde::de::Error::custom)
            }
        }

        impl JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                std::borrow::Cow::Borrowed(stringify!($name))
            }

            fn json_schema(_gen: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({
                    "type": "string",
                    "description": $doc
                })
            }
        }
    };
}

define_prefixed_id!(SessionId, "s_", "Session identifier (`s_<ULID>`).");
define_prefixed_id!(WorkspaceId, "ws_", "Workspace identifier (`ws_<ULID>`).");
define_prefixed_id!(TurnId, "t_", "Turn identifier (`t_<ULID>`).");
define_prefixed_id!(MessageId, "m_", "Message identifier (`m_<ULID>`).");
define_prefixed_id!(ToolCallId, "tc_", "Tool call identifier (`tc_<ULID>`).");
define_prefixed_id!(CheckpointId, "cp_", "Checkpoint identifier (`cp_<ULID>`).");
define_prefixed_id!(
    ApprovalId,
    "ap_",
    "Approval request identifier (`ap_<ULID>`)."
);
define_prefixed_id!(TaskId, "tk_", "Orchestrator task identifier (`tk_<ULID>`).");
define_prefixed_id!(ArtifactId, "art_", "Artifact identifier (`art_<ULID>`).");
define_prefixed_id!(
    EndpointId,
    "ep_",
    "Remote endpoint identifier (`ep_<ULID>`)."
);
define_prefixed_id!(
    ModelId,
    "mod_",
    "Installed model identifier (`mod_<ULID>`)."
);
define_prefixed_id!(DownloadId, "dl_", "Download job identifier (`dl_<ULID>`).");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_prefixed_ids() {
        let sid = SessionId::new();
        assert!(sid.as_str().starts_with("s_"));
        let parsed: SessionId = sid.to_string().parse().expect("parse session id");
        assert_eq!(sid, parsed);

        let json = serde_json::to_string(&sid).expect("serialize");
        let de: SessionId = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(sid, de);
    }

    #[test]
    fn rejects_wrong_prefix_or_bad_ulid() {
        let wid = WorkspaceId::new();
        assert!(SessionId::parse(wid.as_str()).is_err());
        assert!(SessionId::parse("s_not-a-ulid").is_err());
    }
}
