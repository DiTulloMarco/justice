//! Stable identifiers used across the project model, the engine and the UI.
//!
//! IDs are newtypes over `u64`. They are unique within a project and are allocated by
//! [`crate::Project::alloc_id`]. Keeping them typed prevents mixing a track ID with a clip ID
//! at API boundaries.

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_type {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(u64);

        impl $name {
            /// Creates an identifier from a raw value.
            #[must_use]
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            /// Returns the raw value.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl From<u64> for $name {
            fn from(value: u64) -> Self {
                Self(value)
            }
        }

        impl From<$name> for u64 {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

id_type!(TrackId, "Identifies a track within a project.");
impl TrackId {
    /// The master, where a track is asked for: its effects are addressed as a track's are
    /// ([`crate::Project::effects`]). No track can have this id: a project's `next_id` is
    /// above every id in it.
    pub const MASTER: Self = Self(u64::MAX);
}

id_type!(ClipId, "Identifies a clip within a project.");
id_type!(NoteId, "Identifies a note within a clip.");
id_type!(DeviceId, "Identifies an instrument or effect instance.");
id_type!(SceneId, "Identifies a scene in the clip launcher.");
id_type!(EffectId, "Identifies an effect in a device chain.");
id_type!(MarkerId, "Identifies a song marker.");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_typed_and_round_trip() {
        let track = TrackId::new(7);
        assert_eq!(track.get(), 7);
        assert_eq!(u64::from(track), 7);
        assert_eq!(TrackId::from(7), track);
        assert_eq!(track.to_string(), "7");

        let json = serde_json::to_string(&track).expect("serialize id");
        assert_eq!(json, "7");
        let decoded: TrackId = serde_json::from_str(&json).expect("deserialize id");
        assert_eq!(decoded, track);
    }
}
