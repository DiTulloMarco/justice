//! The `.jstc` document envelope and schema versioning.

use crate::error::ProjectError;
use justice_core::Project;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Identifies a Justice project document.
pub const FORMAT: &str = "justice-project";

/// Current schema version.
pub const SCHEMA_VERSION: u32 = 1;

/// The document envelope written to `<name>.jstc`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    /// Format marker.
    pub format: String,
    /// Schema version.
    pub schema_version: u32,
    /// Application version that wrote the file.
    #[serde(default)]
    pub app_version: String,
    /// The project itself.
    pub project: Project,
}

impl ProjectFile {
    /// Wraps a project in a new document envelope.
    #[must_use]
    pub fn new(project: Project) -> Self {
        Self {
            format: FORMAT.to_owned(),
            schema_version: SCHEMA_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            project,
        }
    }

    /// Validates the envelope and the project.
    pub fn validate(&self) -> Result<(), ProjectError> {
        if self.format != FORMAT {
            return Err(ProjectError::InvalidFormat {
                found: self.format.clone(),
                expected: FORMAT,
            });
        }
        if self.schema_version != SCHEMA_VERSION {
            return Err(ProjectError::UnsupportedSchema {
                found: self.schema_version,
                supported: SCHEMA_VERSION,
            });
        }
        self.project.validate()?;
        Ok(())
    }

    /// Serializes the document as pretty JSON.
    pub fn to_json_pretty(&self) -> Result<String, ProjectError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Parses and validates a document, applying migrations when needed.
    pub fn from_json(json: &str) -> Result<Self, ProjectError> {
        let value: Value = serde_json::from_str(json)?;

        let format = value
            .get("format")
            .and_then(Value::as_str)
            .ok_or(ProjectError::MissingFormat)?;
        if format != FORMAT {
            return Err(ProjectError::InvalidFormat {
                found: format.to_owned(),
                expected: FORMAT,
            });
        }

        let schema = value
            .get("schema_version")
            .and_then(Value::as_u64)
            .ok_or(ProjectError::MissingSchemaVersion)?;
        let schema = u32::try_from(schema).unwrap_or(u32::MAX);

        let value = migrate(value, schema)?;
        let mut file: Self = serde_json::from_value(value)?;
        // Backups made after duplicating a track, before that gave its notes new ids.
        file.project.renumber_repeated_notes();
        file.validate()?;
        Ok(file)
    }
}

fn migrate(value: Value, from: u32) -> Result<Value, ProjectError> {
    if from == SCHEMA_VERSION {
        return Ok(value);
    }
    if from > SCHEMA_VERSION {
        return Err(ProjectError::UnsupportedSchema {
            found: from,
            supported: SCHEMA_VERSION,
        });
    }

    // Future migrations are applied in order here, updating `schema_version` as they go.
    // No schema older than 1 has ever shipped.
    Err(ProjectError::UnsupportedSchema {
        found: from,
        supported: SCHEMA_VERSION,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{SampleRate, Tempo, demo_project};

    fn demo() -> Project {
        demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        )
    }

    #[test]
    fn round_trip() {
        let file = ProjectFile::new(demo());
        let json = file.to_json_pretty().expect("serialize");
        let decoded = ProjectFile::from_json(&json).expect("deserialize");
        assert_eq!(decoded, file);
    }

    #[test]
    fn markers_round_trip_and_an_old_file_saves_without_them() {
        // Without markers the field is not written, so older files read and save the same.
        let json = ProjectFile::new(demo())
            .to_json_pretty()
            .expect("serialize");
        assert!(!json.contains("\"markers\""), "{json}");
        let mut project = demo();
        let id = justice_core::MarkerId::new(project.alloc_id());
        project.markers.push(justice_core::Marker {
            id,
            tick: 3_840,
            name: "Drop".to_owned(),
            color: Some(1),
        });
        let file = ProjectFile::new(project);
        let json = file.to_json_pretty().expect("serialize");
        assert!(json.contains("\"markers\""), "{json}");
        assert_eq!(ProjectFile::from_json(&json).expect("deserialize"), file);
    }

    #[test]
    fn a_backup_with_repeated_note_ids_opens_whole() {
        let mut project = demo();
        let mut copy = project.tracks[1].as_ref().clone();
        copy.id = justice_core::TrackId::new(project.alloc_id());
        for clip in &mut copy.clips {
            if let justice_core::Clip::Midi(midi) = clip {
                midi.id = justice_core::ClipId::new(project.alloc_id());
            }
        }
        project.tracks.push(std::sync::Arc::new(copy));
        assert!(project.validate().is_err());
        let notes = |project: &Project| -> Vec<(u8, u64)> {
            let clips = project.tracks.iter().flat_map(|track| &track.clips);
            clips
                .filter_map(|clip| match clip {
                    justice_core::Clip::Midi(midi) => Some(midi.notes.iter()),
                    justice_core::Clip::Audio(_) => None,
                })
                .flatten()
                .map(|note| (note.pitch, note.start_tick))
                .collect()
        };
        let json = ProjectFile::new(project.clone())
            .to_json_pretty()
            .expect("serialize");
        let opened = ProjectFile::from_json(&json).expect("opens").project;
        assert_eq!(notes(&opened), notes(&project));
    }

    #[test]
    fn midi_mappings_round_trip() {
        use justice_core::{MidiMapping, Param, SynthParam};
        let mut project = demo();
        let track = project.tracks[0].id;
        project.midi_map.push(MidiMapping {
            channel: 0,
            controller: 74,
            param: Param::Synth(track, SynthParam::Cutoff),
        });
        let file = ProjectFile::new(project);
        let json = file.to_json_pretty().expect("serialize");
        assert!(json.contains("\"cutoff\""), "{json}");
        assert_eq!(ProjectFile::from_json(&json).expect("deserialize"), file);
    }

    #[test]
    fn envelope_shape() {
        let file = ProjectFile::new(demo());
        let value = serde_json::to_value(&file).expect("serialize");
        assert_eq!(value["format"], FORMAT);
        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["project"]["name"], "Demo");
    }

    #[test]
    fn wrong_format_is_rejected() {
        let mut file = ProjectFile::new(demo());
        file.format = "other".into();
        let json = serde_json::to_string(&file).expect("serialize");
        assert!(matches!(
            ProjectFile::from_json(&json),
            Err(ProjectError::InvalidFormat { .. })
        ));
    }

    #[test]
    fn newer_schema_is_rejected() {
        let mut value = serde_json::to_value(ProjectFile::new(demo())).expect("serialize");
        value["schema_version"] = Value::from(SCHEMA_VERSION + 1);
        let json = serde_json::to_string(&value).expect("serialize");
        assert!(matches!(
            ProjectFile::from_json(&json),
            Err(ProjectError::UnsupportedSchema { .. })
        ));
    }

    #[test]
    fn unknown_field_is_rejected() {
        let mut value = serde_json::to_value(ProjectFile::new(demo())).expect("serialize");
        value["surprise"] = Value::from(true);
        let json = serde_json::to_string(&value).expect("serialize");
        assert!(matches!(
            ProjectFile::from_json(&json),
            Err(ProjectError::Json(_))
        ));
    }

    #[test]
    fn invalid_project_is_rejected_on_load() {
        let mut value = serde_json::to_value(ProjectFile::new(demo())).expect("serialize");
        value["project"]["name"] = Value::from("");
        let json = serde_json::to_string(&value).expect("serialize");
        assert!(matches!(
            ProjectFile::from_json(&json),
            Err(ProjectError::Validation(_))
        ));
    }

    #[test]
    fn missing_app_version_is_allowed() {
        let mut value = serde_json::to_value(ProjectFile::new(demo())).expect("serialize");
        value.as_object_mut().expect("object").remove("app_version");
        let json = serde_json::to_string(&value).expect("serialize");
        let decoded = ProjectFile::from_json(&json).expect("deserialize");
        assert_eq!(decoded.app_version, "");
    }

    #[test]
    fn missing_schema_is_rejected() {
        let mut value = serde_json::to_value(ProjectFile::new(demo())).expect("serialize");
        value
            .as_object_mut()
            .expect("object")
            .remove("schema_version");
        let json = serde_json::to_string(&value).expect("serialize");
        assert!(matches!(
            ProjectFile::from_json(&json),
            Err(ProjectError::MissingSchemaVersion)
        ));
    }
}
