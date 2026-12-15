//! Connecting to a remote MCP server, one reached over the network.

use super::process::McpSupervisor;
use super::server_config::McpServerConfig;
use super::{http, oauth};
use crate::proxy::ProxyConfig;

/// Connect to a remote server: with its pasted token, or the tokens a
/// sign-in kept. A server that wants a sign-in says so in the error.
pub async fn connect(
    supervisor: &McpSupervisor,
    config: McpServerConfig,
    proxy: Option<&ProxyConfig>,
) -> Result<(), String> {
    if !config.is_startable() {
        return Err(format!("{} is turned off", config.label));
    }
    let config = config.resolved().await?;
    let url = config
        .remote_url()
        .ok_or_else(|| format!("{} is not a remote server", config.label))?;
    // A server user's own server: their token, public addresses only, and
    // no sign-in yet (its tokens would be kept as the instance's).
    let own = config.owner.is_some();
    if own {
        let http = http::HttpConfig::bearer(url, config.remote_token()).public_only(true);
        return supervisor
            .connect_remote(&config.id, &http, None, proxy, config.proxy_use)
            .await;
    }
    let signed_in = config.signed_in();
    let manager = if signed_in {
        Some(
            oauth::signed_in_manager(url, &config.id, &config.label, proxy, config.proxy_use)
                .await?,
        )
    } else {
        None
    };
    let http = http::HttpConfig::bearer(url, config.remote_token());
    let result = supervisor
        .connect_remote(&config.id, &http, manager, proxy, config.proxy_use)
        .await;
    // A pasted token is the user's choice of credential; a server that
    // refuses one is reported as it is, not turned into a sign-in.
    let may_sign_in = signed_in || http.auth_header.is_none();
    if result.is_err()
        && may_sign_in
        && oauth::needs_sign_in(
            url,
            signed_in.then_some(config.id.as_str()),
            proxy,
            config.proxy_use,
        )
        .await
    {
        return Err(oauth::sign_in_required(&config.label));
    }
    result
}
