//! The URL that each provided variable of a workspace's start receives,
//! which `mxv needs -w` prints beside the need that the variable's bind
//! names. It reads the same plan as `mxv status`, and no secret.

use std::collections::BTreeMap;

use crate::manifest::Manifest;
use crate::needs::Met;
use crate::record::Workspace;
use crate::runs::Runs;

impl Runs {
    /// Returns the URL that each provided variable of each unit of
    /// `workspace`'s `manifest` receives, by the unit's merged name and
    /// then the variable, or `None` when the plan cannot be built, such as
    /// before the first `up` gave the workspace its ports. A variable that
    /// a port of the workspace meets receives the route's URL when the
    /// proxy serves the port and `http://127.0.0.1:<port>` otherwise. A
    /// deployed provider's URL keeps its scheme, host and path, and
    /// prints its user name and password as `<userinfo>`. A variable that
    /// the plan leaves unset has no URL.
    #[must_use]
    pub fn need_urls(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
    ) -> Option<BTreeMap<(String, String), Option<String>>> {
        let built = self.plan(workspace, manifest)?;
        let urls = self.proxy_urls_of(workspace);
        let mut found = BTreeMap::new();
        for (unit, plan) in &built.needs.units {
            for variable in &plan.provided {
                let url = match &variable.met {
                    Met::Port { port, .. } => urls.url(port).map(str::to_owned).or_else(|| {
                        workspace
                            .ports
                            .get(port)
                            .map(|number| format!("http://127.0.0.1:{number}"))
                    }),
                    Met::Deployed { url, .. } => Some(without_userinfo(url)),
                    Met::Unset => None,
                };
                found.insert((unit.clone(), variable.variable.clone()), url);
            }
        }
        Some(found)
    }
}

/// Returns `url` with the user name and password of its authority, if it
/// has either, printed as `<userinfo>`, such as
/// `https://<userinfo>@auth.example.com/` for
/// `https://someone:token@auth.example.com/`.
fn without_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    match authority.rfind('@') {
        Some(at) => format!(
            "{scheme}://<userinfo>@{}{tail}",
            authority.get(at + 1..).unwrap_or_default()
        ),
        None => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::without_userinfo;

    #[test]
    fn a_url_prints_its_user_name_and_password_as_userinfo() {
        assert_eq!(
            without_userinfo("https://someone:token@auth.example.com/v1?x=1"),
            "https://<userinfo>@auth.example.com/v1?x=1"
        );
        assert_eq!(
            without_userinfo("https://auth.example.com/a@b"),
            "https://auth.example.com/a@b"
        );
        assert_eq!(without_userinfo("not a url"), "not a url");
    }
}
