//! The notes that `up` and `restart` put beside a process's state.

use crate::service::Extension;

/// Something that `up` or `restart` found about a process beside its
/// state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessNote {
    /// `up` rewrote the secret files of the running container from a fresh
    /// environment, and the container kept running.
    SecretsRewritten {
        /// phase's sentence, which names the app and the process, such as
        /// `rewrote 2 secret files of db/main`.
        message: String,
    },
    /// `up` could not rewrite the secret files of the running container,
    /// so it still runs with its earlier files. The next `up` tries again.
    SecretsKept {
        /// phase's sentence, which names the app, the process and why, and
        /// holds no value.
        message: String,
    },
    /// `up` restarted a running host process because its part of the plan
    /// changed since phase started it, such as its `permissions` table,
    /// because the value of a variable that mxv sets for it changed, such as
    /// one of the manifest's `env`, or because its run record does not say
    /// which part of the plan or which values it started with.
    PlanChanged {
        /// phase's sentence, which names the app, the process and why, such
        /// as `restarted api/main because its part of the plan changed`.
        message: String,
    },
    /// `up` found a container running and could not check the owner of a
    /// volume it mounts, so it left the volume as it was. The next `up`
    /// checks again.
    VolumeOwnerUnchecked {
        /// phase's sentence, which names the app and why.
        message: String,
    },
    /// `up` or `restart` left a provided variable of the process's starmap
    /// file unset, because the variable is optional and its bind names a
    /// checkout that the workspace does not have.
    ProvidedSkipped {
        /// The variable, such as `CATALOGUE_URL`.
        variable: String,
        /// The checkout that the bind names, such as `catalogue`.
        checkout: String,
        /// mxv's sentence, which names the variable and the checkout.
        message: String,
    },
    /// `up` or `restart` gave a secret variable its default or left it
    /// unset, because its secret could not be read, or ignored the source
    /// table that names it, because the starmap file keeps no secret there.
    SecretDefaulted {
        /// The variable, such as `CLIENT_SECRET`.
        variable: String,
        /// mxv's sentence, which names the variable, the store or the
        /// reference, and why, and holds no value.
        message: String,
    },
    /// `up` or `restart` started a sandboxed process whose starmap file
    /// binds a provider that the workspace manifest marks as deployed,
    /// and the sandbox lets it reach no host off the machine, so its calls
    /// to the provider fail until phase's allowlist proxy exists.
    DeployedUnreachable {
        /// The host of the deployed provider's URL, such as
        /// `auth.staging.acme.example`.
        host: String,
        /// mxv's sentence, which names the unit and the host.
        message: String,
    },
    /// `up` or `restart` started a sandboxed process whose starmap file
    /// binds a unit of another checkout that its `permissions.connect`
    /// omits, and the sandbox lets it connect only to the units that
    /// `connect` names, so its calls to that unit fail.
    Unconnected {
        /// The unit, as the bind names it, such as `auth/api`.
        unit: String,
        /// mxv's sentence, which names the process and the unit.
        message: String,
    },
    /// `up` or `restart` did not start the unit, because a unit it
    /// depends on did not start for want of a secret.
    NotStarted {
        /// The unit it depends on, which did not start.
        needs: String,
        /// mxv's sentence, which names that unit.
        message: String,
    },
    /// `up` or `restart` started the unit, then failed or was cancelled,
    /// and could not stop the unit again, so it may still run until
    /// `mxv down` stops it.
    NotStopped {
        /// The unit.
        unit: String,
        /// mxv's sentence, which names the unit, phase's reason and the
        /// command that stops it.
        message: String,
    },
    /// `up` or `restart` started the unit with the credentials of an AWS
    /// profile that it read before the builds, because the profile did not give
    /// them again after a build ran, so they may have expired.
    CredentialsKept {
        /// The profile, such as `deploy`.
        profile: String,
        /// mxv's sentence, which names the unit, the profile and its sign-in,
        /// and holds no value and no text of `aws`.
        message: String,
    },
    /// `up` of a service left out the backend of another one, because this
    /// machine cannot start it, such as when its program is not on `PATH`.
    ServiceLeftOut {
        /// mxv's sentence, which names the backend's app and why.
        message: String,
    },
    /// The plan of a task or of a command with no unit left out the host
    /// process, because its starmap file or a bind in it is refused. A plan
    /// that starts processes refuses it instead.
    ProcessLeftOut {
        /// mxv's sentence, which names the command that prints the refusal and
        /// holds nothing of the starmap file.
        message: String,
    },
    /// The host's PostgreSQL has an extension that a postgres service names in
    /// a version with a known fault. `up` puts it on the server's status each
    /// time it covers the service, also when the server runs already.
    ExtensionOutdated {
        /// The extension.
        extension: Extension,
        /// mxv's sentences, which name the installed version, the PostgreSQL,
        /// the fault, the version that fixes it and what to run.
        message: String,
    },
}

impl ProcessNote {
    /// Returns the note's sentence, which phase writes for each note but
    /// [`ProcessNote::ProvidedSkipped`], [`ProcessNote::DeployedUnreachable`],
    /// [`ProcessNote::Unconnected`], [`ProcessNote::ServiceLeftOut`],
    /// [`ProcessNote::ProcessLeftOut`] and [`ProcessNote::ExtensionOutdated`],
    /// whose sentences mxv writes.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::SecretsRewritten { message }
            | Self::SecretsKept { message }
            | Self::PlanChanged { message }
            | Self::VolumeOwnerUnchecked { message }
            | Self::ProvidedSkipped { message, .. }
            | Self::SecretDefaulted { message, .. }
            | Self::DeployedUnreachable { message, .. }
            | Self::Unconnected { message, .. }
            | Self::NotStarted { message, .. }
            | Self::NotStopped { message, .. }
            | Self::CredentialsKept { message, .. }
            | Self::ServiceLeftOut { message }
            | Self::ProcessLeftOut { message }
            | Self::ExtensionOutdated { message, .. } => message,
        }
    }

    /// Reports whether the note is a warning, which says that something
    /// did not happen as asked.
    #[must_use]
    pub const fn is_warning(&self) -> bool {
        matches!(
            self,
            Self::SecretsKept { .. }
                | Self::VolumeOwnerUnchecked { .. }
                | Self::SecretDefaulted { .. }
                | Self::DeployedUnreachable { .. }
                | Self::Unconnected { .. }
                | Self::NotStarted { .. }
                | Self::NotStopped { .. }
                | Self::CredentialsKept { .. }
                | Self::ServiceLeftOut { .. }
                | Self::ExtensionOutdated { .. }
        )
    }
}
