use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Airtable schema model used by discovery commands.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaModel {
    pub base_id: String,
    pub tables: Vec<TableModel>,
}

impl SchemaModel {
    /// Build a typed schema model from Airtable meta API JSON.
    pub fn from_schema_value(base_id: &str, value: &Value) -> Result<Self> {
        let raw: RawSchema = serde_json::from_value(value.clone())
            .context("Failed to parse Airtable schema JSON into typed model")?;
        let tables = raw.tables.into_iter().map(TableModel::from_raw).collect();
        Ok(Self {
            base_id: base_id.to_string(),
            tables,
        })
    }

    /// Look up a table by Airtable table ID.
    pub fn table(&self, table_id: &str) -> Option<&TableModel> {
        self.tables.iter().find(|table| table.id == table_id)
    }
}

/// One Airtable table plus its typed field model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TableModel {
    pub id: String,
    pub name: String,
    pub primary_field_id: Option<String>,
    pub primary_field_name: Option<String>,
    pub fields: Vec<FieldModel>,
}

impl TableModel {
    fn from_raw(raw: RawTable) -> Self {
        let primary_field_name = raw.primary_field_id.as_ref().and_then(|primary_field_id| {
            raw.fields
                .iter()
                .find(|field| &field.id == primary_field_id)
                .map(|field| field.name.clone())
        });
        let fields = raw.fields.into_iter().map(FieldModel::from_raw).collect();
        Self {
            id: raw.id,
            name: raw.name,
            primary_field_id: raw.primary_field_id,
            primary_field_name,
            fields,
        }
    }

    /// Count fields that are directly writable through Airtable APIs.
    pub fn writable_field_count(&self) -> usize {
        self.fields
            .iter()
            .filter(|field| field.is_writable())
            .count()
    }

    /// Count fields whose values are derived or computed.
    pub fn derived_field_count(&self) -> usize {
        self.fields
            .iter()
            .filter(|field| field.is_derived())
            .count()
    }
}

/// An Airtable field and its classification.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FieldModel {
    pub id: String,
    pub name: String,
    pub field_type: String,
    pub description: Option<String>,
    pub source: FieldSourceKind,
    pub linked_table_id: Option<String>,
    pub choices: Vec<SelectChoice>,
    pub options: Option<Value>,
}

impl FieldModel {
    fn from_raw(raw: RawField) -> Self {
        let linked_table_id = raw
            .options
            .as_ref()
            .and_then(|options| options.get("linkedTableId"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let choices = raw
            .options
            .as_ref()
            .and_then(|options| options.get("choices"))
            .and_then(Value::as_array)
            .map(|choices| {
                choices
                    .iter()
                    .filter_map(SelectChoice::from_value)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let source = FieldSourceKind::from_field_type(&raw.field_type);

        Self {
            id: raw.id,
            name: raw.name,
            field_type: raw.field_type,
            description: raw.description,
            source,
            linked_table_id,
            choices,
            options: raw.options,
        }
    }

    /// Return field classification tags.
    pub fn classification_tags(&self) -> Vec<FieldClassificationTag> {
        let mut tags = Vec::new();
        if self.is_writable() {
            tags.push(FieldClassificationTag::Writable);
        }
        if self.source == FieldSourceKind::Linked {
            tags.push(FieldClassificationTag::Linked);
        }
        if self.source == FieldSourceKind::Lookup {
            tags.push(FieldClassificationTag::Lookup);
        }
        if self.source == FieldSourceKind::Rollup {
            tags.push(FieldClassificationTag::Rollup);
        }
        if self.source == FieldSourceKind::Formula {
            tags.push(FieldClassificationTag::Formula);
        }
        if self.is_derived() {
            tags.push(FieldClassificationTag::Computed);
        }
        if self.is_select() {
            tags.push(FieldClassificationTag::Select);
        }
        tags
    }

    /// True when the field can be written directly through Airtable CRUD APIs.
    pub fn is_writable(&self) -> bool {
        matches!(
            self.source,
            FieldSourceKind::Stored | FieldSourceKind::Linked
        )
    }

    /// True when the field is backed by derived or computed data.
    pub fn is_derived(&self) -> bool {
        !matches!(
            self.source,
            FieldSourceKind::Stored | FieldSourceKind::Linked
        )
    }

    /// True for single-select and multiple-select fields.
    pub fn is_select(&self) -> bool {
        matches!(self.field_type.as_str(), "singleSelect" | "multipleSelects")
    }
}

/// A named choice for an Airtable select field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SelectChoice {
    pub id: Option<String>,
    pub name: String,
}

impl SelectChoice {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            id: value.get("id").and_then(Value::as_str).map(str::to_string),
            name: value.get("name")?.as_str()?.to_string(),
        })
    }
}

/// Source classification for an Airtable field.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum FieldSourceKind {
    Stored,
    Linked,
    Lookup,
    Rollup,
    Formula,
    Computed,
}

impl FieldSourceKind {
    fn from_field_type(field_type: &str) -> Self {
        match field_type {
            "multipleRecordLinks" => Self::Linked,
            "multipleLookupValues" => Self::Lookup,
            "rollup" => Self::Rollup,
            "formula" => Self::Formula,
            "autoNumber" | "button" | "count" | "createdBy" | "createdTime" | "lastModifiedBy"
            | "lastModifiedTime" => Self::Computed,
            _ => Self::Stored,
        }
    }
}

/// Field classification tags exposed by discovery commands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum FieldClassificationTag {
    Writable,
    Linked,
    Lookup,
    Rollup,
    Formula,
    Computed,
    Select,
}

#[derive(Debug, Clone, Deserialize)]
struct RawSchema {
    tables: Vec<RawTable>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawTable {
    id: String,
    name: String,
    #[serde(rename = "primaryFieldId")]
    primary_field_id: Option<String>,
    fields: Vec<RawField>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawField {
    id: String,
    name: String,
    #[serde(rename = "type")]
    field_type: String,
    description: Option<String>,
    #[serde(default)]
    options: Option<Value>,
}

#[cfg(test)]
mod tests {
    use super::{FieldClassificationTag, FieldSourceKind, SchemaModel};

    fn sample_schema() -> serde_json::Value {
        serde_json::json!({
            "tables": [
                {
                    "id": "tblTasks",
                    "name": "Tasks",
                    "primaryFieldId": "fldAction",
                    "fields": [
                        {"id": "fldAction", "name": "Action", "type": "singleLineText"},
                        {"id": "fldStatus", "name": "Status", "type": "singleSelect", "options": {"choices": [{"id": "selTodo", "name": "Todo"}]}},
                        {"id": "fldFeature", "name": "Feature", "type": "multipleRecordLinks", "options": {"linkedTableId": "tblFeatures"}},
                        {"id": "fldCount", "name": "Count", "type": "count"},
                        {"id": "fldLookup", "name": "Project", "type": "multipleLookupValues"},
                        {"id": "fldFormula", "name": "Slug", "type": "formula"},
                        {"id": "fldRollup", "name": "Progress", "type": "rollup"}
                    ]
                }
            ]
        })
    }

    #[test]
    fn parses_schema_into_typed_model() {
        let model = SchemaModel::from_schema_value("appTest", &sample_schema()).unwrap();
        let table = model.table("tblTasks").unwrap();

        assert_eq!(model.base_id, "appTest");
        assert_eq!(table.primary_field_name.as_deref(), Some("Action"));
        assert_eq!(table.writable_field_count(), 3);
        assert_eq!(table.derived_field_count(), 4);
    }

    #[test]
    fn classifies_fields() {
        let model = SchemaModel::from_schema_value("appTest", &sample_schema()).unwrap();
        let table = model.table("tblTasks").unwrap();
        let status = table
            .fields
            .iter()
            .find(|field| field.id == "fldStatus")
            .unwrap();
        let feature = table
            .fields
            .iter()
            .find(|field| field.id == "fldFeature")
            .unwrap();
        let count = table
            .fields
            .iter()
            .find(|field| field.id == "fldCount")
            .unwrap();

        assert_eq!(status.source, FieldSourceKind::Stored);
        assert!(status.is_select());
        assert!(status
            .classification_tags()
            .contains(&FieldClassificationTag::Select));
        assert_eq!(feature.source, FieldSourceKind::Linked);
        assert_eq!(feature.linked_table_id.as_deref(), Some("tblFeatures"));
        assert!(feature
            .classification_tags()
            .contains(&FieldClassificationTag::Linked));
        assert_eq!(count.source, FieldSourceKind::Computed);
        assert!(!count.is_writable());
    }

    #[test]
    fn classifies_select_fields_without_choices() {
        let model = SchemaModel::from_schema_value(
            "appTest",
            &serde_json::json!({
                "tables": [{
                    "id": "tblTest",
                    "name": "Test",
                    "fields": [
                        {"id": "fldSingle", "name": "Single", "type": "singleSelect"},
                        {"id": "fldMultiple", "name": "Multiple", "type": "multipleSelects", "options": {"choices": []}},
                        {"id": "fldText", "name": "Text", "type": "singleLineText"}
                    ]
                }]
            }),
        )
        .unwrap();
        let table = model.table("tblTest").unwrap();

        for field in &table.fields[..2] {
            assert!(field.choices.is_empty());
            assert!(field.is_select());
            assert!(field
                .classification_tags()
                .contains(&FieldClassificationTag::Select));
        }
        assert!(!table.fields[2].is_select());
        assert!(!table.fields[2]
            .classification_tags()
            .contains(&FieldClassificationTag::Select));
    }
}
