//! The rules for the names of a service's resources: a table, a bucket, a
//! queue, a key and a role.

/// Reports whether `name` is a valid DynamoDB table or index name: 3 to
/// 255 letters, digits, `_`, `-` and `.`.
#[must_use]
pub(crate) fn is_table_name(name: &str) -> bool {
    (3..=255).contains(&name.len())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
}

/// Reports whether `name` is a valid S3 bucket name: 3 to 63 lowercase
/// letters, digits, `-` and `.`, which starts and ends with a letter or a
/// digit and holds no `..`.
#[must_use]
pub(crate) fn is_bucket_name(name: &str) -> bool {
    let edge = |character: Option<char>| {
        character
            .is_some_and(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
    };
    (3..=63).contains(&name.len())
        && name.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || "-.".contains(character)
        })
        && edge(name.chars().next())
        && edge(name.chars().last())
        && !name.contains("..")
}

/// Reports whether `name` is a valid SQS standard queue name: 1 to 80
/// letters, digits, `-` and `_`.
#[must_use]
pub(crate) fn is_queue_name(name: &str) -> bool {
    (1..=80).contains(&name.len())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_".contains(character))
}

/// Reports whether `name` is a valid KMS alias name after `alias/`: 1 to
/// 250 letters, digits, `/`, `_` and `-`, which does not start with
/// `aws/`, the prefix AWS keeps for its own keys.
#[must_use]
pub(crate) fn is_key_name(name: &str) -> bool {
    (1..=250).contains(&name.len())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "/_-".contains(character))
        && !name.starts_with("aws/")
}

/// Reports whether `name` is a role name that mxv takes: 1 to 64 letters,
/// digits, `-` and `_`. AWS also takes `+=,.@`, which mxv leaves out.
#[must_use]
pub(crate) fn is_role_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_".contains(character))
}
