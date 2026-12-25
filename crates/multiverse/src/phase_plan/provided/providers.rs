//! The two providers that give starmap the value of a bind: the host port of
//! a unit's port, or its URL.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::time::Instant;

use starmap::{Name, ProvidedRef, ProviderKind};
use starmap_resolve::{Provider, ProviderError};

use super::need::deployed_target;
use super::place::Place;
use super::refusal::{Unknown, port_phrase};
use super::target::{Found, Target, target};
use super::{PORT_KIND, URL_KIND};
use crate::manifest::Manifest;
use crate::name::quoted;
use crate::phase_plan::{Inputs, ProxyUrls, Unrunnable, UnrunnableKind};
use crate::printable::in_quotes;

/// What the two providers read: the workspace's merged manifest, its host
/// ports and the proxy's routes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Neighbours<'a> {
    /// The workspace's merged manifest.
    manifest: &'a Manifest,
    /// The workspace's host ports, by port name.
    ports: &'a BTreeMap<String, u16>,
    /// The proxy's routes of the workspace.
    urls: &'a ProxyUrls,
    /// The checkouts of the workspace and the one that holds the process.
    place: &'a Place,
}

impl<'a> Neighbours<'a> {
    /// Returns what the providers of the process at `place` read from
    /// `inputs`.
    pub(crate) fn new(inputs: &'a Inputs<'a>, place: &'a Place) -> Self {
        Self {
            manifest: inputs.manifest,
            ports: inputs.ports,
            urls: &inputs.urls,
            place,
        }
    }

    /// Returns the deployed provider or the unit and port that the bind
    /// `reference` of the variable `variable` names.
    pub(super) fn found(&self, variable: &Name, reference: &ProvidedRef) -> Result<Found, Unknown> {
        match deployed_target(self.place, variable, reference) {
            Some(deployed) => deployed.map(Found::Deployed),
            None => target(self.manifest, self.place, reference).map(Found::Local),
        }
    }

    /// Returns the host port of `target`.
    fn number(&self, target: &Target) -> Result<u16, ProviderError> {
        self.ports.get(&target.port).copied().ok_or_else(|| {
            ProviderError::new(format!(
                "the workspace holds no host port yet for {}; `mxv up` gives it one",
                port_phrase(&target.app, &target.shown)
            ))
        })
    }
}

/// The provider of `multiverse/port`, whose value is a host port.
#[derive(Debug)]
pub(crate) struct PortProvider<'a> {
    /// What it reads.
    neighbours: Neighbours<'a>,
    /// Its kind.
    kind: ProviderKind,
}

/// The provider of `multiverse/url`, whose value is the URL of a port.
#[derive(Debug)]
pub(crate) struct UrlProvider<'a> {
    /// What it reads.
    neighbours: Neighbours<'a>,
    /// Its kind.
    kind: ProviderKind,
}

/// Returns the two providers, which read `neighbours`.
///
/// # Errors
///
/// Returns [`Unrunnable`] when a provider's kind does not parse, which
/// this module's constants always do.
pub(crate) fn providers(
    neighbours: Neighbours<'_>,
) -> Result<(PortProvider<'_>, UrlProvider<'_>), Unrunnable> {
    Ok((
        PortProvider {
            neighbours,
            kind: kind(PORT_KIND)?,
        },
        UrlProvider {
            neighbours,
            kind: kind(URL_KIND)?,
        },
    ))
}

/// Returns the provider kind `text`.
fn kind(text: &str) -> Result<ProviderKind, Unrunnable> {
    text.parse().map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: None,
        message: format!(
            "the provider kind {text} does not parse: {error}",
            text = in_quotes(&text)
        ),
    })
}

impl Provider for PortProvider<'_> {
    fn kind(&self) -> &ProviderKind {
        &self.kind
    }

    fn provide(
        &self,
        name: &Name,
        reference: &ProvidedRef,
        _deadline: Instant,
    ) -> Result<OsString, ProviderError> {
        match self
            .neighbours
            .found(name, reference)
            .map_err(|unknown| unknown.error())?
        {
            Found::Local(target) => self
                .neighbours
                .number(&target)
                .map(|number| OsString::from(number.to_string())),
            // `deployed_target` refuses a port bind to a deployed
            // provider, so this is not reached.
            Found::Deployed(deployed) => Err(ProviderError::new(format!(
                "{} is deployed, and a deployed provider has no local port",
                quoted(&deployed.folder)
            ))),
        }
    }

    fn check(&self, name: &Name, reference: &ProvidedRef) -> Result<(), ProviderError> {
        self.neighbours
            .found(name, reference)
            .map(drop)
            .map_err(|unknown| unknown.error())
    }
}

impl Provider for UrlProvider<'_> {
    fn kind(&self) -> &ProviderKind {
        &self.kind
    }

    fn provide(
        &self,
        name: &Name,
        reference: &ProvidedRef,
        _deadline: Instant,
    ) -> Result<OsString, ProviderError> {
        let target = match self
            .neighbours
            .found(name, reference)
            .map_err(|unknown| unknown.error())?
        {
            Found::Local(target) => target,
            Found::Deployed(deployed) => return Ok(OsString::from(deployed.url)),
        };
        let number = self.neighbours.number(&target)?;
        Ok(OsString::from(
            self.neighbours
                .urls
                .url(&target.port)
                .map_or_else(|| format!("http://127.0.0.1:{number}"), str::to_owned),
        ))
    }

    fn check(&self, name: &Name, reference: &ProvidedRef) -> Result<(), ProviderError> {
        self.neighbours
            .found(name, reference)
            .map(drop)
            .map_err(|unknown| unknown.error())
    }
}
