use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::cmp::Ordering;
use uuid::Uuid;

macro_rules! decimal_string {
    ($name:ident, $pattern:literal, $valid:expr) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(#[schemars(regex(pattern = $pattern))] pub String);

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                if ($valid)(&value) {
                    Ok(Self(value))
                } else {
                    Err(de::Error::custom(concat!("invalid ", stringify!($name))))
                }
            }
        }
    };
}

fn is_decimal(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|digit| digit.is_ascii_digit())
}

fn is_canonical_decimal(value: &str) -> bool {
    is_decimal(value) && (value == "0" || !value.starts_with('0'))
}

decimal_string!(ProfileId, "^[0-9]+$", is_decimal);
decimal_string!(ProfileRevision, "^(0|[1-9][0-9]*)$", is_canonical_decimal);
decimal_string!(Sequence, "^(0|[1-9][0-9]*)$", is_canonical_decimal);
decimal_string!(ByteCount, "^(0|[1-9][0-9]*)$", is_canonical_decimal);
decimal_string!(DurationSeconds, "^(0|[1-9][0-9]*)$", is_canonical_decimal);
decimal_string!(UnixSeconds, "^(0|[1-9][0-9]*)$", is_canonical_decimal);

macro_rules! order_by_magnitude {
    ($name:ident) => {
        impl Ord for $name {
            fn cmp(&self, other: &Self) -> Ordering {
                self.0
                    .len()
                    .cmp(&other.0.len())
                    .then_with(|| self.0.cmp(&other.0))
            }
        }

        impl PartialOrd for $name {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
    };
}

order_by_magnitude!(ProfileRevision);
order_by_magnitude!(Sequence);

impl Sequence {
    pub(crate) fn follows(&self, previous: &Self) -> bool {
        let mut next = self.0.bytes().rev();
        let mut carry = true;
        for digit in previous.0.bytes().rev() {
            let expected = match (digit, carry) {
                (b'9', true) => b'0',
                (b'0'..=b'8', true) => {
                    carry = false;
                    digit + 1
                }
                _ => digit,
            };
            if next.next() != Some(expected) {
                return false;
            }
        }

        if carry && next.next() != Some(b'1') {
            return false;
        }

        next.next().is_none()
    }
}

macro_rules! uuid_string {
    ($name:ident) => {
        #[derive(
            Clone,
            Debug,
            PartialEq,
            Eq,
            Hash,
            serde::Serialize,
            serde::Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(
            #[serde(deserialize_with = "crate::model::deserialize_uuid")]
            #[schemars(
                with = "String",
                regex(pattern = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
            )]
            pub uuid::Uuid,
        );
    };
}

pub(crate) use uuid_string;

pub(crate) fn deserialize_uuid<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Uuid, D::Error> {
    let value = String::deserialize(deserializer)?;
    let invalid_uuid = || de::Error::custom("invalid canonical UUID");
    let id = Uuid::parse_str(&value).map_err(|_| invalid_uuid())?;
    let mut canonical = Uuid::encode_buffer();
    if id.as_hyphenated().encode_lower(&mut canonical) == value.as_str() {
        Ok(id)
    } else {
        Err(invalid_uuid())
    }
}

uuid_string!(SessionId);
uuid_string!(RequestId);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupRef {
    pub source_id: ProfileId,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRef {
    pub source_id: ProfileId,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeRef {
    pub group: GroupRef,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum GroupOrNode {
    Group { group: GroupRef },
    Node { node: NodeRef },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Rule,
    Global,
    Direct,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnsupportedConfig,
    PermissionDenied,
    ValidationFailed,
    VersionConflict,
    StaleSession,
    NetworkUnavailable,
    SignatureInvalid,
    PortInUse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PortConflict {
    pub port: u16,
    pub suggested_port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppError {
    pub code: ErrorCode,
    pub field: Option<String>,
    pub profile_id: Option<ProfileId>,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port_conflict: Option<PortConflict>,
}

impl AppError {
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            field: None,
            profile_id: None,
            retryable: false,
            port_conflict: None,
        }
    }
}

uuid_string!(FileGrant);
uuid_string!(CredentialRef);
uuid_string!(UpdateOfferId);
