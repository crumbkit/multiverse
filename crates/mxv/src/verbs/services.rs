//! The workspace's service data, as a removal finds it and names it in its
//! question.

use crate::environment::Environment;

/// Returns the directory of the service data of the workspace whose stable
/// id is `id`, which holds its servers' data and secret, or `None`
/// when the workspace has no id or no service data.
pub(crate) fn service_dir(
    environment: &Environment,
    id: Option<&multiverse::phase::WorkspaceId>,
) -> Result<Option<std::path::PathBuf>, crumbkit::Error> {
    let Some(id) = id else {
        return Ok(None);
    };
    let dir = environment.service_data()?.join(id.as_str());
    Ok(dir.is_dir().then_some(dir))
}

/// Returns the sentence of a question that names the service data
/// `services` that the command deletes, and the servers whose databases it
/// holds, or nothing.
pub(crate) fn services_clause(services: Option<&std::path::Path>) -> String {
    services.map_or_else(String::new, |dir| {
        let shown = crate::question::seen(dir);
        match multiverse::ServiceData::at(dir.to_path_buf()).database_servers() {
            Some(servers) => format!(
                " It deletes the service data {shown}, with the workspace's {servers} databases."
            ),
            None => format!(" It deletes the service data {shown}."),
        }
    })
}
