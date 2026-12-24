//! The four checks that the dependency plan of a start must pass before mxv
//! builds or starts anything.
//!
//! 1. [`Check::RequiredMet`]: every provided variable that the starmap file
//!    requires is met.
//! 2. [`Check::KnownProviders`]: every met variable names a checkout, unit
//!    and port that the workspace has, or a deployed provider that the
//!    workspace manifest declares.
//! 3. [`Check::SecretReach`]: a secret reaches only the units whose starmap
//!    file declares it.
//! 4. [`Check::StartOrder`]: every unit that a unit starts after is in the
//!    plan, and the start order has no cycle.
//!
//! A failure names its check, its unit and its variable, and never quotes
//! a value, because the plan holds none.
//!
//! A manifest `env` value for a variable that the unit's starmap file
//! declares `source = "secret"` is no check of the plan, because it fails
//! only its unit and the units that depend on it, and every other unit
//! still starts. The secret delivery in `phase_plan::secrets` refuses it.
//!
//! No plan that mxv builds today fails a check. The checks guard the plans
//! that later steps build: today the resolver of provided variables
//! already refuses an unset required variable, an unknown unit or port and
//! a bind to a deployed provider that gives it no URL, the received
//! secrets come from the same starmap file as the declared ones, a
//! deployed table's `secret` entry for a variable that the starmap file
//! does not declare a secret is refused before the plan is checked, and
//! the manifest already refuses a missing dependency and a cycle.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use super::plan::{Met, Plan};

#[cfg(test)]
mod tests;

/// One of the four checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Check {
    /// Every required provided variable is met.
    RequiredMet,
    /// Every met variable names a checkout, unit and port of the
    /// workspace.
    KnownProviders,
    /// A secret reaches only the units that declare it.
    SecretReach,
    /// Every unit a unit starts after exists, and the start order has no
    /// cycle.
    StartOrder,
}

impl Check {
    /// Every check, in the order [`check`] runs them.
    pub const ALL: &'static [Self] = &[
        Self::RequiredMet,
        Self::KnownProviders,
        Self::SecretReach,
        Self::StartOrder,
    ];

    /// Returns the check's name, such as `required-met`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::RequiredMet => "required-met",
            Self::KnownProviders => "known-providers",
            Self::SecretReach => "secret-reach",
            Self::StartOrder => "start-order",
        }
    }
}

impl fmt::Display for Check {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// One unit, and the variable when there is one, that failed a check.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckFailure {
    /// The check that failed.
    pub check: Check,
    /// The unit, by its merged name.
    pub unit: String,
    /// The variable, or `None` for a failure of the unit's start order.
    pub variable: Option<String>,
    /// What is wrong, in a clause that holds no value.
    pub reason: String,
}

impl CheckFailure {
    /// Returns the sentence that names the check, the unit, the variable
    /// and what is wrong.
    #[must_use]
    pub fn sentence(&self) -> String {
        match &self.variable {
            Some(variable) => format!(
                "{}: the variable {variable} of the unit `{}` {}",
                self.check, self.unit, self.reason
            ),
            None => format!("{}: the unit `{}` {}", self.check, self.unit, self.reason),
        }
    }
}

/// The failures of a plan's checks, at least one, in the order of the
/// checks and then of their unit and variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckFailures {
    /// The first failure.
    first: CheckFailure,
    /// The failures after the first.
    rest: Vec<CheckFailure>,
}

impl CheckFailures {
    /// Returns the failures of `failures`, or `None` when it is empty. It is
    /// public for the tests of a program that prints them.
    #[doc(hidden)]
    #[must_use]
    pub fn of(failures: Vec<CheckFailure>) -> Option<Self> {
        let mut failures = failures.into_iter();
        let first = failures.next()?;
        Some(Self {
            first,
            rest: failures.collect(),
        })
    }

    /// Returns the first failure.
    #[must_use]
    pub fn first(&self) -> &CheckFailure {
        &self.first
    }

    /// Returns every failure, the first one first.
    pub fn iter(&self) -> impl Iterator<Item = &CheckFailure> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    /// Returns how many failures there are, at least one.
    #[must_use]
    pub fn len(&self) -> usize {
        1 + self.rest.len()
    }

    /// Reports whether there are no failures, which is never so.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }
}

impl fmt::Display for CheckFailures {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sentences: Vec<String> = self.iter().map(CheckFailure::sentence).collect();
        write!(
            formatter,
            "the dependency plan fails {} of its checks: {}",
            self.len(),
            sentences.join("; ")
        )
    }
}

/// Runs every check on `plan`.
///
/// # Errors
///
/// Returns every failure of every check, in the order of [`Check::ALL`].
pub fn check(plan: &Plan) -> Result<(), CheckFailures> {
    let mut failures = Vec::new();
    required_met(plan, &mut failures);
    known_providers(plan, &mut failures);
    secret_reach(plan, &mut failures);
    start_order(plan, &mut failures);
    CheckFailures::of(failures).map_or(Ok(()), Err)
}

/// Returns the failure of `check` for `unit`'s `variable`.
fn failure(check: Check, unit: &str, variable: Option<&str>, reason: &str) -> CheckFailure {
    CheckFailure {
        check,
        unit: unit.to_owned(),
        variable: variable.map(str::to_owned),
        reason: reason.to_owned(),
    }
}

/// Check 1: every required provided variable is met.
fn required_met(plan: &Plan, failures: &mut Vec<CheckFailure>) {
    for (name, unit) in &plan.units {
        for provided in &unit.provided {
            if provided.required && provided.met == Met::Unset {
                failures.push(failure(
                    Check::RequiredMet,
                    name,
                    Some(&provided.variable),
                    "is required by its starmap file, and the plan leaves it unset",
                ));
            }
        }
    }
}

/// Check 2: every met variable names a checkout, unit and port of the
/// workspace, or a deployed provider that the workspace manifest
/// declares.
fn known_providers(plan: &Plan, failures: &mut Vec<CheckFailure>) {
    for (name, unit) in &plan.units {
        for provided in &unit.provided {
            let (checkout, provider, port) = match &provided.met {
                Met::Port {
                    checkout,
                    unit,
                    port,
                } => (checkout, unit, port),
                Met::Deployed { folder, .. } => {
                    if !plan.known.deployed.contains(folder) {
                        failures.push(failure(
                            Check::KnownProviders,
                            name,
                            Some(&provided.variable),
                            "names a deployed provider that the workspace manifest does not declare",
                        ));
                    }
                    continue;
                }
                Met::Unset => continue,
            };
            let reason = if checkout
                .as_ref()
                .is_some_and(|checkout| !plan.known.checkouts.contains(checkout))
            {
                Some("names a checkout that the workspace does not have")
            } else {
                match plan.known.ports.get(provider) {
                    None => Some("names a unit that the workspace does not have"),
                    Some(ports) if !ports.contains(port) => {
                        Some("names a port that its unit does not have")
                    }
                    Some(_) => None,
                }
            };
            if let Some(reason) = reason {
                failures.push(failure(
                    Check::KnownProviders,
                    name,
                    Some(&provided.variable),
                    reason,
                ));
            }
        }
    }
}

/// Check 3: a secret reaches only the units whose starmap file declares
/// it.
fn secret_reach(plan: &Plan, failures: &mut Vec<CheckFailure>) {
    for (name, unit) in &plan.units {
        for secret in &unit.secrets {
            if !unit.declared_secrets.contains_key(&secret.variable) {
                failures.push(failure(
                    Check::SecretReach,
                    name,
                    Some(&secret.variable),
                    "receives a secret that its starmap file does not declare",
                ));
            }
        }
    }
}

/// Check 4: every unit that a unit starts after is in the plan, and the
/// start order has no cycle.
fn start_order(plan: &Plan, failures: &mut Vec<CheckFailure>) {
    for (name, unit) in &plan.units {
        if unit
            .after
            .iter()
            .any(|after| !plan.units.contains_key(after))
        {
            failures.push(failure(
                Check::StartOrder,
                name,
                None,
                "starts after a unit that is not in the plan",
            ));
        }
    }
    let after: BTreeMap<&str, Vec<&str>> = plan
        .units
        .iter()
        .map(|(name, unit)| {
            (
                name.as_str(),
                unit.after
                    .iter()
                    .map(String::as_str)
                    .filter(|after| plan.units.contains_key(*after))
                    .collect(),
            )
        })
        .collect();
    for name in in_cycles(&after) {
        failures.push(failure(
            Check::StartOrder,
            name,
            None,
            "is in a cycle of the start order",
        ));
    }
}

/// Returns each unit of `after` that a cycle of the start order holds, in
/// name order. A unit is in a cycle when it can reach itself.
fn in_cycles<'a>(after: &BTreeMap<&'a str, Vec<&'a str>>) -> Vec<&'a str> {
    after
        .keys()
        .copied()
        .filter(|start| {
            let mut seen = BTreeSet::new();
            let mut waiting: Vec<&str> = after.get(start).cloned().unwrap_or_default();
            while let Some(next) = waiting.pop() {
                if next == *start {
                    return true;
                }
                if seen.insert(next) {
                    waiting.extend(after.get(next).into_iter().flatten().copied());
                }
            }
            false
        })
        .collect()
}
