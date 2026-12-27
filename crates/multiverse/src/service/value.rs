//! The values of a service's `env`: literal text with placeholders, such
//! as `{endpoint}`, `{url}` or `{table.<name>}`, which render with the
//! host port of the service's backend and the URLs of a native kind.

use super::{ACCOUNT, HOST, Urls};
use crate::braces::{self, BadBrace, Piece};

/// A placeholder of a service's `env` value.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Placeholder {
    /// `{endpoint}`, the backend's `http://127.0.0.1:<port>`.
    Endpoint,
    /// `{port}`, the backend's host port.
    Port,
    /// `{host_port}`, `127.0.0.1:<port>` without a scheme, for a client
    /// such as DuckDB's httpfs that takes a host and a port.
    HostPort,
    /// `{url}`, a native service's connection URL, such as
    /// `postgres://web:<password>@...` with the process's own role and
    /// password, `redis://127.0.0.1:<port>/<index>` or
    /// `smtp://127.0.0.1:<port>`.
    Url,
    /// `{database}`, the name of a postgres service's database, which is
    /// the service's name in the workspace's merged manifest, such as
    /// `api-db` for the service `db` of the checkout `api`.
    Database,
    /// `{inbox_url}`, the URL of an smtp service's inbox,
    /// `http://127.0.0.1:<port>`, whose web interface a person browses and
    /// whose API, such as `/api/v1/messages`, a test reads.
    InboxUrl,
    /// `{table.<name>}`, the table's name.
    Table(String),
    /// `{bucket.<name>}`, the bucket's name.
    Bucket(String),
    /// `{queue.<name>}`, the queue's name.
    Queue(String),
    /// `{queue_url.<name>}`, the queue's URL.
    QueueUrl(String),
    /// `{key.<name>}`, the key's alias, `alias/<name>`.
    Key(String),
    /// `{role_arn.<name>}`, the ARN that the role has locally,
    /// `arn:aws:iam::000000000000:role/<name>`.
    RoleArn(String),
}

impl Placeholder {
    /// Returns the placeholder that `inside`, the text between the braces,
    /// names, or `None`.
    fn parse(inside: &str) -> Option<Self> {
        match inside {
            "endpoint" => return Some(Self::Endpoint),
            "port" => return Some(Self::Port),
            "host_port" => return Some(Self::HostPort),
            "url" => return Some(Self::Url),
            "database" => return Some(Self::Database),
            "inbox_url" => return Some(Self::InboxUrl),
            _ => {}
        }
        let (kind, name) = inside.split_once('.')?;
        if name.is_empty() {
            return None;
        }
        let name = name.to_owned();
        Some(match kind {
            "table" => Self::Table(name),
            "bucket" => Self::Bucket(name),
            "queue" => Self::Queue(name),
            "queue_url" => Self::QueueUrl(name),
            "key" => Self::Key(name),
            "role_arn" => Self::RoleArn(name),
            _ => return None,
        })
    }

    /// Returns the placeholder as a manifest writes it, such as
    /// `{table.inbox}`.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Endpoint => "{endpoint}".to_owned(),
            Self::Port => "{port}".to_owned(),
            Self::HostPort => "{host_port}".to_owned(),
            Self::Url => "{url}".to_owned(),
            Self::Database => "{database}".to_owned(),
            Self::InboxUrl => "{inbox_url}".to_owned(),
            Self::Table(name) => format!("{{table.{name}}}"),
            Self::Bucket(name) => format!("{{bucket.{name}}}"),
            Self::Queue(name) => format!("{{queue.{name}}}"),
            Self::QueueUrl(name) => format!("{{queue_url.{name}}}"),
            Self::Key(name) => format!("{{key.{name}}}"),
            Self::RoleArn(name) => format!("{{role_arn.{name}}}"),
        }
    }

    /// Returns the value of the placeholder with the backend's host port
    /// `port`, or with `<port>` in its place when it is `None`, and with
    /// `urls` for `{url}`, `{database}` and `{inbox_url}`, or `<url>`,
    /// `<database>` and `<inbox_url>` when they are `None`.
    pub(super) fn render(&self, port: Option<u16>, urls: &Urls) -> String {
        let port = port.map_or_else(|| "<port>".to_owned(), |port| port.to_string());
        match self {
            Self::Url => urls.url.clone().unwrap_or_else(|| "<url>".to_owned()),
            Self::Database => urls
                .database
                .clone()
                .unwrap_or_else(|| "<database>".to_owned()),
            Self::InboxUrl => urls
                .inbox_url
                .clone()
                .unwrap_or_else(|| "<inbox_url>".to_owned()),
            Self::Endpoint => format!("http://{HOST}:{port}"),
            Self::Port => port,
            Self::HostPort => format!("{HOST}:{port}"),
            Self::Table(name) | Self::Bucket(name) | Self::Queue(name) => name.clone(),
            Self::QueueUrl(name) => format!("http://{HOST}:{port}/{ACCOUNT}/{name}"),
            Self::Key(name) => format!("alias/{name}"),
            Self::RoleArn(name) => format!("arn:aws:iam::{ACCOUNT}:role/{name}"),
        }
    }
}

/// The value of a service's `env` variable: literal text and
/// placeholders. A literal brace is written `{{` or `}}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceValue {
    /// The value's literal text and placeholders, in order.
    parts: Vec<ValuePart>,
}

/// One part of a [`ServiceValue`].
#[derive(Clone, Debug, PartialEq, Eq)]
enum ValuePart {
    /// Literal text, with each doubled brace read as one brace.
    Text(String),
    /// A placeholder.
    Placeholder(Placeholder),
}

impl ServiceValue {
    /// Reads `text`, or returns the text of the first brace that is
    /// neither doubled nor part of a placeholder.
    ///
    /// # Errors
    ///
    /// Returns the text from the bad brace to the end of `text`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let parts = braces::split(text, Placeholder::parse)
            .map_err(|BadBrace(bad)| bad.to_owned())?
            .into_iter()
            .map(|piece| match piece {
                Piece::Text(literal) => ValuePart::Text(literal),
                Piece::Placeholder(placeholder) => ValuePart::Placeholder(placeholder),
            })
            .collect();
        Ok(Self { parts })
    }

    /// Returns the placeholders of the value, in order.
    pub fn placeholders(&self) -> impl Iterator<Item = &Placeholder> {
        self.parts.iter().filter_map(|part| match part {
            ValuePart::Placeholder(placeholder) => Some(placeholder),
            ValuePart::Text(_) => None,
        })
    }

    /// Returns the value with each placeholder replaced, for the backend's
    /// host port `port`, or with `<port>` in its place when it is `None`.
    #[must_use]
    pub fn render(&self, port: Option<u16>) -> String {
        self.render_with(port, &Urls::default())
    }

    /// Returns the value that [`ServiceValue::render`] returns, with `urls`
    /// for the native placeholders.
    #[must_use]
    pub fn render_with(&self, port: Option<u16>, urls: &Urls) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                ValuePart::Text(text) => text.clone(),
                ValuePart::Placeholder(placeholder) => placeholder.render(port, urls),
            })
            .collect()
    }
}
