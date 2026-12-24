//! The JSON Schema of a file that people and agents write, such as
//! `mxv.toml`, as one short schema that a reader takes in from the top.

use schemars::generate::SchemaSettings;
use schemars::transform::{RecursiveTransform, Transform as _};
use schemars::{JsonSchema, Schema};
use serde_json::Value;

#[cfg(test)]
mod tests;

/// Returns the JSON Schema of the TOML file whose content `T` describes. It
/// holds each nested table where the file holds it, with no `$defs`.
///
/// It leaves out what says nothing about a TOML file: `null`, which TOML
/// lacks, the `format` of a number, and the default of an absent key, which
/// the key's description names. A table of named entries has the
/// description of its key, and none of the entry's type.
#[must_use]
pub fn file_schema<T: JsonSchema>() -> Schema {
    let settings = SchemaSettings::draft2020_12().with(|settings| {
        settings.inline_subschemas = true;
        settings.meta_schema = None;
    });
    let mut schema = settings.into_generator().into_root_schema_for::<T>();
    schema.remove("title");
    RecursiveTransform(tidy).transform(&mut schema);
    schema
}

/// Takes out of `schema`, without the schemas in it, what [`file_schema`]
/// leaves out, and writes its description on one line.
fn tidy(schema: &mut Schema) {
    let Some(keywords) = schema.as_object_mut() else {
        return;
    };
    keywords.remove("default");
    keywords.remove("format");
    if let Some(types) = keywords.get_mut("type") {
        if let Value::Array(names) = types {
            names.retain(|name| name != "null");
        }
        if let Some([one]) = types.as_array().map(Vec::as_slice) {
            *types = one.clone();
        }
    }
    if let Some(Value::String(description)) = keywords.get_mut("description") {
        *description = description.replace('\n', " ");
    }
    if let Some(Value::Object(entry)) = keywords.get_mut("additionalProperties") {
        entry.remove("description");
    }
}
