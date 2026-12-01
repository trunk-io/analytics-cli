use std::{fmt, str::FromStr, time::SystemTime};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// `google.protobuf.Timestamp`, whose serde form is byte-identical to `prost-wkt-types`' (the
/// upload metrics JSON the API reads), without that crate's other well-known types.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Timestamp {
    #[prost(int64, tag = "1")]
    pub seconds: i64,
    #[prost(int32, tag = "2")]
    pub nanos: i32,
}

impl Timestamp {
    fn normalized(self) -> Self {
        let mut timestamp = prost_types::Timestamp {
            seconds: self.seconds,
            nanos: self.nanos,
        };
        timestamp.normalize();
        Self {
            seconds: timestamp.seconds,
            nanos: timestamp.nanos,
        }
    }

    fn to_datetime(self) -> Option<DateTime<Utc>> {
        let Self { seconds, nanos } = self.normalized();
        DateTime::from_timestamp(seconds, nanos as u32)
    }
}

impl From<DateTime<Utc>> for Timestamp {
    fn from(datetime: DateTime<Utc>) -> Self {
        Self {
            seconds: datetime.timestamp(),
            nanos: datetime.timestamp_subsec_nanos() as i32,
        }
    }
}

impl From<SystemTime> for Timestamp {
    fn from(time: SystemTime) -> Self {
        DateTime::<Utc>::from(time).into()
    }
}

impl From<Timestamp> for DateTime<Utc> {
    fn from(timestamp: Timestamp) -> Self {
        timestamp
            .to_datetime()
            .expect("invalid or out-of-range datetime")
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let datetime = self
            .to_datetime()
            .ok_or_else(|| serde::ser::Error::custom("timestamp out of range"))?;
        // chrono's `Debug`, not `to_rfc3339`: it writes `Z` and 0, 3, 6 or 9 fraction digits.
        serializer.serialize_str(&format!("{datetime:?}"))
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Rfc3339;

        impl de::Visitor<'_> for Rfc3339 {
            type Value = Timestamp;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("Timestamp in RFC3339 format")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                DateTime::<Utc>::from_str(value)
                    .map(Timestamp::from)
                    .map_err(|err| {
                        E::custom(format!("Failed to parse {value} as datetime: {err:?}"))
                    })
            }
        }

        deserializer.deserialize_str(Rfc3339)
    }
}
