use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AppliedAnnotations, FieldClassificationTag, SchemaModel, SelectChoice};

/// Human-readable legend for field classification tags.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClassificationRule {
    pub tag: FieldClassificationTag,
    pub meaning: String,
}

impl ClassificationRule {
    pub fn all() -> Vec<Self> {
        vec![
            Self {
                tag: FieldClassificationTag::Writable,
                meaning: "Field can be written directly through Airtable CRUD APIs.".to_string(),
            },
            Self {
                tag: FieldClassificationTag::Linked,
                meaning: "Field stores linked record IDs and points at another table.".to_string(),
            },
            Self {
                tag: FieldClassificationTag::Lookup,
                meaning: "Field is derived from linked records through lookup configuration."
                    .to_string(),
            },
            Self {
                tag: FieldClassificationTag::Rollup,
                meaning: "Field is aggregated from linked records through rollup logic."
                    .to_string(),
            },
            Self {
                tag: FieldClassificationTag::Formula,
                meaning: "Field is computed by Airtable formula logic.".to_string(),
            },
            Self {
                tag: FieldClassificationTag::Computed,
                meaning: "Field is computed or managed by Airtable.".to_string(),
            },
            Self {
                tag: FieldClassificationTag::Select,
                meaning:
                    "Field allows a single selection or multiple selections from named choices."
                        .to_string(),
            },
        ]
    }
}

/// Per-field classification view for one table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TableFieldCatalog {
    pub base_id: String,
    pub table_id: String,
    pub table_name: String,
    pub rules: Vec<ClassificationRule>,
    pub fields: Vec<TableFieldCatalogEntry>,
}

impl TableFieldCatalog {
    pub fn from_schema(
        schema: &SchemaModel,
        table_id: &str,
        annotations: Option<&AppliedAnnotations>,
    ) -> Result<Self> {
        let table = schema
            .table(table_id)
            .ok_or_else(|| anyhow!("Unknown table `{}` in base `{}`", table_id, schema.base_id))?;
        let table_annotations = annotations.and_then(|applied| applied.tables.get(table_id));
        let fields = table
            .fields
            .iter()
            .map(|field| TableFieldCatalogEntry {
                id: field.id.clone(),
                name: field.name.clone(),
                field_type: field.field_type.clone(),
                tags: field.classification_tags(),
                linked_table_id: field.linked_table_id.clone(),
                choices: field.choices.clone(),
                options: field.options.clone(),
                role: table_annotations
                    .and_then(|table_entry| table_entry.fields.get(&field.id))
                    .and_then(|field_entry| field_entry.role.as_ref())
                    .cloned(),
            })
            .collect();

        Ok(Self {
            base_id: schema.base_id.clone(),
            table_id: table.id.clone(),
            table_name: table.name.clone(),
            rules: ClassificationRule::all(),
            fields,
        })
    }

    pub fn render_text(&self) -> String {
        let mut lines = vec![format!(
            "Table: {} ({}) in {}",
            self.table_name, self.table_id, self.base_id
        )];
        lines.push("Rules:".to_string());
        for rule in &self.rules {
            lines.push(format!("- {:?}: {}", rule.tag, rule.meaning));
        }
        lines.push("Fields:".to_string());
        for field in &self.fields {
            let tags = field
                .tags
                .iter()
                .map(|tag| format!("{:?}", tag))
                .collect::<Vec<_>>()
                .join(", ");
            let links = field
                .linked_table_id
                .as_ref()
                .map(|table_id| format!(" | linked: {}", table_id))
                .unwrap_or_default();
            let choices = if field.choices.is_empty() {
                String::new()
            } else {
                let names = field
                    .choices
                    .iter()
                    .map(|choice| choice.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(" | choices: {}", names)
            };
            let role = field
                .role
                .as_ref()
                .map(|role| format!(" | role: {}", role))
                .unwrap_or_default();
            lines.push(format!(
                "- {} ({}) | type: {} | tags: {}{}{}{}",
                field.name, field.id, field.field_type, tags, links, choices, role
            ));
        }
        lines.join("\n")
    }
}

/// Field classification entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TableFieldCatalogEntry {
    pub id: String,
    pub name: String,
    pub field_type: String,
    pub tags: Vec<FieldClassificationTag>,
    pub linked_table_id: Option<String>,
    pub choices: Vec<SelectChoice>,
    pub options: Option<Value>,
    pub role: Option<String>,
}

#[cfg(test)]
mod tests {
    use crate::adapters::airtable::discovery::{SchemaAnnotations, SchemaModel, TableFieldCatalog};

    #[test]
    fn builds_field_catalog_with_classifications_and_choices() {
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
                            {"id": "fldStatus", "name": "Status", "type": "singleSelect", "options": {"choices": [{"id": "selTodo", "name": "Todo"}, {"id": "selDone", "name": "Done"}]}},
                            {"id": "fldFeature", "name": "Feature", "type": "multipleRecordLinks", "options": {"linkedTableId": "tblFeatures"}},
                            {"id": "fldLookup", "name": "Project", "type": "multipleLookupValues"}
                        ]
                    }
                ]
            }),
        )
        .unwrap();
        let annotations: SchemaAnnotations = toml::from_str(
            r#"
                [bases.appTasks.tables.tblTasks.fields.fldStatus]
                role = "status"
            "#,
        )
        .unwrap();
        let annotations = annotations.apply_to_schema(&schema);
        let catalog =
            TableFieldCatalog::from_schema(&schema, "tblTasks", Some(&annotations)).unwrap();
        let status = catalog
            .fields
            .iter()
            .find(|field| field.id == "fldStatus")
            .unwrap();

        assert_eq!(catalog.rules.len(), 7);
        assert_eq!(status.choices.len(), 2);
        assert!(status.tags.iter().any(|tag| matches!(
            tag,
            crate::adapters::airtable::discovery::FieldClassificationTag::Select
        )));
        assert_eq!(status.role.as_deref(), Some("status"));
    }
}
