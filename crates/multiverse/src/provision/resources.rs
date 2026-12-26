//! The creation of each kind of resource: a table, a bucket, a queue and a
//! key. One that exists already counts as created.

use std::collections::BTreeMap;
use std::time::Instant;

use serde_json::{Value, json};

use super::ProvisionError;
use super::request::{JSON_1_0, JSON_1_1, Request, json_request};
use crate::printable::in_quotes;
use crate::service::{KeyAttribute, Queue, REGION, Table};

/// Returns the `AttributeDefinitions` and the `KeySchema` of a key.
fn key_schema(
    hash: &KeyAttribute,
    range: Option<&KeyAttribute>,
    attributes: &mut BTreeMap<String, &'static str>,
) -> Vec<Value> {
    let mut schema = Vec::new();
    for (attribute, role) in
        std::iter::once((hash, "HASH")).chain(range.map(|range| (range, "RANGE")))
    {
        let kind = match attribute.kind {
            crate::service::AttributeType::S => "S",
            crate::service::AttributeType::N => "N",
            crate::service::AttributeType::B => "B",
        };
        attributes.insert(attribute.name.clone(), kind);
        schema.push(json!({ "AttributeName": attribute.name, "KeyType": role }));
    }
    schema
}

/// Returns the body of DynamoDB's `CreateTable` for the table `name`.
pub(super) fn create_table_body(name: &str, table: &Table) -> Value {
    let mut attributes = BTreeMap::new();
    let schema = key_schema(&table.hash, table.range.as_ref(), &mut attributes);
    let indexes: Vec<Value> = table
        .indexes
        .iter()
        .map(|(index, declared)| {
            json!({
                "IndexName": index,
                "KeySchema": key_schema(&declared.hash, declared.range.as_ref(), &mut attributes),
                "Projection": { "ProjectionType": "ALL" },
            })
        })
        .collect();
    let definitions: Vec<Value> = attributes
        .iter()
        .map(|(attribute, kind)| json!({ "AttributeName": attribute, "AttributeType": kind }))
        .collect();
    let mut body = json!({
        "TableName": name,
        "AttributeDefinitions": definitions,
        "KeySchema": schema,
        "BillingMode": "PAY_PER_REQUEST",
    });
    if !indexes.is_empty()
        && let Some(object) = body.as_object_mut()
    {
        object.insert("GlobalSecondaryIndexes".to_owned(), Value::Array(indexes));
    }
    body
}

/// Returns the parts of a table that the manifest declares, from either
/// a `CreateTable` body or DynamoDB's `Table` description: its key schema,
/// its attribute definitions by name, and the key schema of each global
/// secondary index by name. Other fields, such as its status, are left
/// out, and the order of the definitions and indexes does not matter.
fn table_shape(table: &Value) -> Value {
    let by_name = |list: &str, key: &str, value: &str| -> BTreeMap<String, Value> {
        table
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let name = item.get(key)?.as_str()?.to_owned();
                Some((name, item.get(value).cloned().unwrap_or(Value::Null)))
            })
            .collect()
    };
    json!({
        "KeySchema": table.get("KeySchema").cloned().unwrap_or(Value::Null),
        "AttributeDefinitions": by_name("AttributeDefinitions", "AttributeName", "AttributeType"),
        "Indexes": by_name("GlobalSecondaryIndexes", "IndexName", "KeySchema"),
    })
}

/// Creates the table `name`, and turns on its expiry when it declares a
/// `ttl` attribute, and returns the line that says what it did.
pub(super) fn create_table(
    port: u16,
    name: &str,
    table: &Table,
    resource: &str,
    deadline: Instant,
) -> Result<String, ProvisionError> {
    let created = json_request(
        port,
        "DynamoDB_20120810.CreateTable",
        JSON_1_0,
        &create_table_body(name, table),
    )
    .send(resource, deadline)?;
    let mut line = if created.ok() {
        format!("created the {resource}")
    } else if created.code() == "ResourceInUseException" {
        let described = json_request(
            port,
            "DynamoDB_20120810.DescribeTable",
            JSON_1_0,
            &json!({ "TableName": name }),
        )
        .send(resource, deadline)?;
        if !described.ok() {
            return Err(described.refusal(resource));
        }
        if table_shape(&described.field("Table")) != table_shape(&create_table_body(name, table)) {
            return Err(ProvisionError::Changed {
                resource: resource.to_owned(),
                what: "keys, attribute types or indexes".to_owned(),
                one: false,
            });
        }
        format!("the {resource} exists already")
    } else {
        return Err(created.refusal(resource));
    };
    if let Some(attribute) = &table.ttl {
        let described = json_request(
            port,
            "DynamoDB_20120810.DescribeTimeToLive",
            JSON_1_0,
            &json!({ "TableName": name }),
        )
        .send(resource, deadline)?;
        if !described.ok() {
            return Err(described.refusal(resource));
        }
        let status = described.field("TimeToLiveDescription");
        let state = status.get("TimeToLiveStatus").and_then(Value::as_str);
        let current = status.get("AttributeName").and_then(Value::as_str);
        if matches!(state, Some("ENABLED" | "ENABLING"))
            && let Some(current) = current
            && current != attribute
        {
            return Err(ProvisionError::Changed {
                resource: resource.to_owned(),
                what: format!("expiry on {current}", current = in_quotes(&current)),
                one: true,
            });
        }
        let enabled = state == Some("ENABLED") && current == Some(attribute);
        if !enabled {
            let updated = json_request(
                port,
                "DynamoDB_20120810.UpdateTimeToLive",
                JSON_1_0,
                &json!({
                    "TableName": name,
                    "TimeToLiveSpecification": { "Enabled": true, "AttributeName": attribute },
                }),
            )
            .send(resource, deadline)?;
            if !updated.ok() {
                return Err(updated.refusal(resource));
            }
            line.push_str(&format!(", with expiry on `{attribute}`"));
        }
    }
    Ok(line)
}

/// Creates the bucket `name`, unless it exists, and returns the line that
/// says what it did. The bucket is looked up first so the line says the
/// bucket existed whatever the backend answers to a repeated create: Rustack
/// 0.12.2 answers `BucketAlreadyOwnedByYou`, which the create below also
/// accepts, but S3 in `us-east-1` may answer a repeated create with success,
/// which would hide that the bucket existed.
pub(super) fn create_bucket(
    port: u16,
    name: &str,
    resource: &str,
    deadline: Instant,
) -> Result<String, ProvisionError> {
    let path = format!("/{name}");
    let request = |method| Request {
        port,
        method,
        path: &path,
        headers: Vec::new(),
        body: String::new(),
    };
    let found = request("HEAD").send(resource, deadline)?;
    if found.ok() {
        return Ok(format!("the {resource} exists already"));
    }
    if found.status != 404 {
        return Err(found.refusal(resource));
    }
    let created = request("PUT").send(resource, deadline)?;
    if created.ok() {
        Ok(format!("created the {resource}"))
    } else if matches!(
        created.code().as_str(),
        "BucketAlreadyOwnedByYou" | "BucketAlreadyExists"
    ) {
        Ok(format!("the {resource} exists already"))
    } else {
        Err(created.refusal(resource))
    }
}

/// SQS's visibility timeout of a queue that declares none, in seconds.
const DEFAULT_VISIBILITY_TIMEOUT_SECONDS: u32 = 30;

/// Creates the queue `name`, or gives an existing one the declared
/// visibility timeout, and returns the line that says what it did. The
/// queue is looked up first because SQS answers a repeated create with the
/// same attributes with success, which would hide that the queue existed.
pub(super) fn create_queue(
    port: u16,
    name: &str,
    queue: &Queue,
    resource: &str,
    deadline: Instant,
) -> Result<String, ProvisionError> {
    // A queue with no declared timeout gets SQS's default, so removing the
    // setting from the manifest resets an existing queue.
    let seconds = queue
        .visibility_timeout_seconds
        .unwrap_or(DEFAULT_VISIBILITY_TIMEOUT_SECONDS);
    let attributes = BTreeMap::from([("VisibilityTimeout", seconds.to_string())]);
    let found = json_request(
        port,
        "AmazonSQS.GetQueueUrl",
        JSON_1_0,
        &json!({ "QueueName": name }),
    )
    .send(resource, deadline)?;
    if !found.ok() {
        if !matches!(
            found.code().as_str(),
            "QueueDoesNotExist" | "AWS.SimpleQueueService.NonExistentQueue"
        ) {
            return Err(found.refusal(resource));
        }
        let created = json_request(
            port,
            "AmazonSQS.CreateQueue",
            JSON_1_0,
            &json!({ "QueueName": name, "Attributes": attributes }),
        )
        .send(resource, deadline)?;
        return if created.ok() {
            Ok(format!("created the {resource}"))
        } else {
            Err(created.refusal(resource))
        };
    }
    let set = json_request(
        port,
        "AmazonSQS.SetQueueAttributes",
        JSON_1_0,
        &json!({ "QueueUrl": found.field("QueueUrl"), "Attributes": attributes }),
    )
    .send(resource, deadline)?;
    if set.ok() {
        Ok(format!(
            "the {resource} exists already, and has the declared attributes"
        ))
    } else {
        Err(set.refusal(resource))
    }
}

/// Creates a symmetric key with the alias `alias/<name>`, unless the alias
/// exists, and returns the line that says what it did.
pub(super) fn create_key(
    port: u16,
    name: &str,
    resource: &str,
    deadline: Instant,
) -> Result<String, ProvisionError> {
    let alias = format!("alias/{name}");
    let described = json_request(
        port,
        "TrentService.DescribeKey",
        JSON_1_1,
        &json!({ "KeyId": alias }),
    )
    .send(resource, deadline)?;
    if described.ok() {
        return Ok(format!("the {resource} exists already"));
    }
    if described.code() != "NotFoundException" {
        return Err(described.refusal(resource));
    }
    // `send` retries after a 5xx answer or a timeout, so a create whose
    // answer was lost can leave a second key without an alias. The extra
    // key lives in Rustack's memory, which `mxv-aws` keeps only while it
    // runs, so it goes on the next `down`; a retry that checks for the
    // alias first would remove it.
    let created = json_request(
        port,
        "TrentService.CreateKey",
        JSON_1_1,
        &json!({ "Description": format!("mxv: {alias} in {REGION}") }),
    )
    .send(resource, deadline)?;
    if !created.ok() {
        return Err(created.refusal(resource));
    }
    let key = created.field("KeyMetadata");
    let aliased = json_request(
        port,
        "TrentService.CreateAlias",
        JSON_1_1,
        &json!({ "AliasName": alias, "TargetKeyId": key.get("KeyId") }),
    )
    .send(resource, deadline)?;
    if aliased.ok() {
        Ok(format!("created the {resource}"))
    } else if aliased.code() == "AlreadyExistsException" {
        Ok(format!("the {resource} exists already"))
    } else {
        Err(aliased.refusal(resource))
    }
}
