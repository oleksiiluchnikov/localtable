use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{AppliedAnnotations, SchemaModel};

/// Summary of tables and fields in an Airtable base.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaSummary {
    pub base_id: String,
    pub table_count: usize,
    pub link_count: usize,
    pub writable_field_count: usize,
    pub derived_field_count: usize,
    pub tables: Vec<SchemaSummaryTable>,
    pub unmatched_tables: Vec<String>,
    pub unmatched_fields: Vec<String>,
}

impl SchemaSummary {
    pub fn from_schema(schema: &SchemaModel, annotations: Option<&AppliedAnnotations>) -> Self {
        let tables = schema
            .tables
            .iter()
            .map(|table| {
                let linked_tables = table
                    .fields
                    .iter()
                    .filter_map(|field| field.linked_table_id.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                let role = annotations
                    .and_then(|applied| applied.tables.get(&table.id))
                    .and_then(|entry| entry.role.as_ref())
                    .cloned();

                SchemaSummaryTable {
                    id: table.id.clone(),
                    name: table.name.clone(),
                    primary_field_name: table.primary_field_name.clone(),
                    field_count: table.fields.len(),
                    writable_field_count: table.writable_field_count(),
                    derived_field_count: table.derived_field_count(),
                    linked_tables,
                    role,
                }
            })
            .collect::<Vec<_>>();

        Self {
            base_id: schema.base_id.clone(),
            table_count: schema.tables.len(),
            link_count: tables.iter().map(|table| table.linked_tables.len()).sum(),
            writable_field_count: tables.iter().map(|table| table.writable_field_count).sum(),
            derived_field_count: tables.iter().map(|table| table.derived_field_count).sum(),
            tables,
            unmatched_tables: annotations
                .map(|applied| applied.unmatched_tables.clone())
                .unwrap_or_default(),
            unmatched_fields: annotations
                .map(|applied| applied.unmatched_fields.clone())
                .unwrap_or_default(),
        }
    }

    pub fn render_text(&self) -> String {
        let mut lines = vec![
            format!("Base: {}", self.base_id),
            format!(
                "Tables: {} | Links: {} | Writable fields: {} | Derived fields: {}",
                self.table_count,
                self.link_count,
                self.writable_field_count,
                self.derived_field_count
            ),
        ];

        for table in &self.tables {
            let role = table
                .role
                .as_ref()
                .map(|role| format!(" | role: {}", role))
                .unwrap_or_default();
            let primary = table
                .primary_field_name
                .as_ref()
                .map(|name| format!(" | primary: {}", name))
                .unwrap_or_default();
            let links = if table.linked_tables.is_empty() {
                String::new()
            } else {
                format!(" | links: {}", table.linked_tables.join(", "))
            };
            lines.push(format!(
                "- {} ({}) | fields: {} | writable: {} | derived: {}{}{}{}",
                table.name,
                table.id,
                table.field_count,
                table.writable_field_count,
                table.derived_field_count,
                primary,
                links,
                role,
            ));
        }

        if !self.unmatched_tables.is_empty() {
            lines.push(format!(
                "Annotated tables not found: {}",
                self.unmatched_tables.join(", ")
            ));
        }
        if !self.unmatched_fields.is_empty() {
            lines.push(format!(
                "Annotated fields not found: {}",
                self.unmatched_fields.join(", ")
            ));
        }

        lines.join("\n")
    }
}

/// One table row in the compact schema summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaSummaryTable {
    pub id: String,
    pub name: String,
    pub primary_field_name: Option<String>,
    pub field_count: usize,
    pub writable_field_count: usize,
    pub derived_field_count: usize,
    pub linked_tables: Vec<String>,
    pub role: Option<String>,
}

#[cfg(test)]
mod tests {
    use crate::adapters::airtable::discovery::{SchemaAnnotations, SchemaModel};

    use super::SchemaSummary;

    #[test]
    fn summary_captures_table_metrics_and_annotations_roles() {
        let schema = SchemaModel::from_schema_value(
            "appTasks",
            &serde_json::json!({
                "tables": [
                    {
                        "id": "tblTasks",
                        "name": "Tasks",
                        "primaryFieldId": "fldAction",
                        "fields": [
                            {"id": "fldAction", "name": "Action", "type": "singleLineText"},
                            {"id": "fldFeature", "name": "Feature", "type": "multipleRecordLinks", "options": {"linkedTableId": "tblFeatures"}},
                            {"id": "fldFormula", "name": "Slug", "type": "formula"}
                        ]
                    }
                ]
            }),
        )
        .unwrap();
        let annotations: SchemaAnnotations = toml::from_str(
            r#"
                [bases.appTasks.tables.tblTasks]
                role = "task"
            "#,
        )
        .unwrap();
        let annotations = annotations.apply_to_schema(&schema);
        let summary = SchemaSummary::from_schema(&schema, Some(&annotations));

        assert_eq!(summary.table_count, 1);
        assert_eq!(summary.link_count, 1);
        assert_eq!(summary.writable_field_count, 2);
        assert_eq!(summary.derived_field_count, 1);
        assert_eq!(summary.tables[0].role.as_deref(), Some("task"));
    }
}
