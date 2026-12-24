use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde_json::json;

use super::file_schema;

/// The settings file.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
#[expect(dead_code, reason = "only the JSON Schema reads the fields")]
struct Settings {
    /// The number of books
    /// on a page.
    page: Option<u16>,
    /// The shelves, by name.
    #[schemars(default)]
    shelves: BTreeMap<String, Shelf>,
}

/// One shelf.
#[derive(JsonSchema)]
#[expect(dead_code, reason = "only the JSON Schema reads the fields")]
struct Shelf {
    /// The room.
    room: String,
}

#[test]
fn a_file_schema_holds_each_table_in_place_and_nothing_that_toml_lacks() {
    assert_eq!(
        file_schema::<Settings>().to_value(),
        json!({
            "description": "The settings file.",
            "type": "object",
            "properties": {
                "page": {
                    "description": "The number of books on a page.",
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 65535,
                },
                "shelves": {
                    "description": "The shelves, by name.",
                    "type": "object",
                    "additionalProperties": {
                        "type": "object",
                        "properties": {
                            "room": {"description": "The room.", "type": "string"},
                        },
                        "required": ["room"],
                    },
                },
            },
            "additionalProperties": false,
        })
    );
}
