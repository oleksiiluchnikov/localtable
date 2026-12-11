use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::SchemaModel;

/// Optional annotations for an Airtable schema.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SchemaAnnotations {
    #[serde(default)]
    pub bases: BTreeMap<String, BaseAnnotations>,
}

impl SchemaAnnotations {
    /// Load annotations from a TOML file.
    pub fn load_from_path(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read schema annotations {}", path.display()))?;
        toml::from_str(&content)
            .with_context(|| format!("Failed to parse schema annotations {}", path.display()))
    }

    /// Apply annotations to known tables and fields in a base.
    pub fn apply_to_schema(&self, schema: &SchemaModel) -> AppliedAnnotations {
        let Some(base_annotations) = self.bases.get(&schema.base_id) else {
            return AppliedAnnotations {
                base_id: schema.base_id.clone(),
                tables: BTreeMap::new(),
                unmatched_tables: Vec::new(),
                unmatched_fields: Vec::new(),
            };
        };

        let mut tables = BTreeMap::new();
        let mut unmatched_tables = Vec::new();
        let mut unmatched_fields = Vec::new();

        for (table_id, table_annotations) in &base_annotations.tables {
            if let Some(schema_table) = schema.table(table_id) {
                let mut fields = BTreeMap::new();
                for (field_id, field_annotations) in &table_annotations.fields {
                    if schema_table
                        .fields
                        .iter()
                        .any(|field| field.id == *field_id)
                    {
                        fields.insert(field_id.clone(), field_annotations.clone());
                    } else {
                        unmatched_fields.push(format!("{}.{}", table_id, field_id));
                    }
                }

                tables.insert(
                    table_id.clone(),
                    TableAnnotations {
                        fields,
                        ..table_annotations.clone()
                    },
                );
            } else {
                unmatched_tables.push(table_id.clone());
            }
        }

        AppliedAnnotations {
            base_id: schema.base_id.clone(),
            tables,
            unmatched_tables,
            unmatched_fields,
        }
    }
}

/// Annotations for one Airtable base.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BaseAnnotations {
    #[serde(default)]
    pub tables: BTreeMap<String, TableAnnotations>,
}

/// Annotations for one table.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TableAnnotations {
    pub role: Option<String>,
    pub parent_table_id: Option<String>,
    #[serde(default)]
    pub path: Vec<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, FieldAnnotations>,
}

/// Annotations for one field.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FieldAnnotations {
    pub role: Option<String>,
    pub notes: Option<String>,
}

/// Annotations matched to known tables and fields in one base.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppliedAnnotations {
    pub base_id: String,
    pub tables: BTreeMap<String, TableAnnotations>,
    pub unmatched_tables: Vec<String>,
    pub unmatched_fields: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::SchemaAnnotations;
    use crate::adapters::airtable::discovery::SchemaModel;

    fn sample_schema() -> SchemaModel {
        SchemaModel::from_schema_value(
            "appTasks",
            &serde_json::json!({
                "tables": [
                    {
                        "id": "tblTasks",
                        "name": "Tasks",
                        "primaryFieldId": "fldAction",
                        "fields": [
                            {"id": "fldAction", "name": "Action", "type": "singleLineText"},
                            {"id": "fldStatus", "name": "Status", "type": "singleSelect", "options": {"choices": [{"name": "Todo"}]}}
                        ]
                    },
                    {
                        "id": "tblFeatures",
                        "name": "Features",
                        "primaryFieldId": "fldTitle",
                        "fields": [{"id": "fldTitle", "name": "Title", "type": "singleLineText"}]
                    }
                ]
            }),
        )
        .unwrap()
    }

    #[test]
    fn loads_toml_annotations() {
        let annotations: SchemaAnnotations = toml::from_str(
            r#"
                [bases.appTasks.tables.tblTasks]
                role = "task"
                parent_table_id = "tblFeatures"
                path = ["tblFeatures", "tblTasks"]

                [bases.appTasks.tables.tblTasks.fields.fldStatus]
                role = "status"
                notes = "drives workflow"
            "#,
        )
        .unwrap();

        let table = &annotations.bases["appTasks"].tables["tblTasks"];
        assert_eq!(table.role.as_deref(), Some("task"));
        assert_eq!(table.parent_table_id.as_deref(), Some("tblFeatures"));
        assert_eq!(table.path, vec!["tblFeatures", "tblTasks"]);
        assert_eq!(table.fields["fldStatus"].role.as_deref(), Some("status"));
    }

    #[test]
    fn rejects_retired_annotation_keys() {
        for source in [
            "[bases.appTasks.tables.tblTasks]\nsemantic_role = 'task'",
            "[bases.appTasks.tables.tblTasks]\ncanonical_parent = 'tblFeatures'",
            "[bases.appTasks.tables.tblTasks.fields.fldStatus]\nsemantic_role = 'status'",
        ] {
            assert!(toml::from_str::<SchemaAnnotations>(source).is_err());
        }
    }

    #[test]
    fn matches_annotations_to_known_tables_and_fields() {
        let schema = sample_schema();
        let annotations: SchemaAnnotations = toml::from_str(
            r#"
                [bases.appTasks.tables.tblTasks]
                role = "task"
                parent_table_id = "tblFeatures"
                path = ["tblFeatures", "tblTasks"]

                [bases.appTasks.tables.tblTasks.fields.fldStatus]
                role = "status"
                notes = "drives workflow"

                [bases.appTasks.tables.tblTasks.fields.fldMissing]
                role = "missing"

                [bases.appTasks.tables.tblGhost]
                role = "ghost"
            "#,
        )
        .unwrap();

        let applied = annotations.apply_to_schema(&schema);
        assert_eq!(applied.tables.len(), 1);
        assert_eq!(applied.tables["tblTasks"].fields.len(), 1);
        assert_eq!(applied.tables["tblTasks"].role.as_deref(), Some("task"));
        assert_eq!(
            applied.tables["tblTasks"].fields["fldStatus"]
                .role
                .as_deref(),
            Some("status")
        );
        assert_eq!(
            applied.tables["tblTasks"].fields["fldStatus"]
                .notes
                .as_deref(),
            Some("drives workflow")
        );
        assert_eq!(
            applied.tables["tblTasks"].parent_table_id.as_deref(),
            Some("tblFeatures")
        );
        assert_eq!(
            applied.tables["tblTasks"].path,
            vec!["tblFeatures", "tblTasks"]
        );
        assert_eq!(applied.unmatched_tables, vec!["tblGhost"]);
        assert_eq!(applied.unmatched_fields, vec!["tblTasks.fldMissing"]);
    }
}
