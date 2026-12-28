//! Scripts and services in the form that clients read.

use corso_core::scripts::Shown;
use corso_protocol::{
    TunnelExposure, TunnelExposureState, WorkspaceScriptHealth, WorkspaceScriptLifecycle,
    WorkspaceScriptPayload, WorkspaceScriptPayloadType, WorkspaceScriptTunnel,
};
use corso_tunnels::{Service, Tunnels};

/// The scripts of one workspace.
pub fn scripts(
    workspace: &str,
    scripts: Vec<Shown>,
    tunnels: &Tunnels,
) -> Vec<WorkspaceScriptPayload> {
    let scripts = scripts.into_iter().map(|one| {
        let runs = one.is_service && one.is_running;
        let tunnel = runs.then(|| Service::new(workspace, &one.name));
        let tunnel = tunnel.and_then(|service| tunnels.of_service(&service));
        script(one, tunnel)
    });
    scripts.collect()
}

fn script(script: Shown, tunnel: Option<TunnelExposure>) -> WorkspaceScriptPayload {
    let ready = tunnel.as_ref();
    let ready = ready.filter(|tunnel| tunnel.state == TunnelExposureState::Ready);
    let address = ready.and_then(|tunnel| tunnel.url.clone());
    WorkspaceScriptPayload {
        hostname: script.name.clone(),
        script_name: script.name,
        r#type: Some(match script.is_service {
            true => WorkspaceScriptPayloadType::Service,
            false => WorkspaceScriptPayloadType::Script,
        }),
        port: script.port.map(|port| port.0),
        local_proxy_url: Some(None),
        public_proxy_url: Some(address.clone()),
        proxy_url: Some(address),
        tunnel: Some(tunnel.map(|tunnel| WorkspaceScriptTunnel {
            exposure_id: tunnel.id,
            provider_id: tunnel.provider_id,
            state: tunnel.state,
            url: tunnel.url,
            stability: tunnel.stability,
            detail: tunnel.detail,
            error: tunnel.error,
        })),
        lifecycle: match script.is_running {
            true => WorkspaceScriptLifecycle::Running,
            false => WorkspaceScriptLifecycle::Stopped,
        },
        health: script.is_healthy.map(|is_healthy| match is_healthy {
            true => WorkspaceScriptHealth::Healthy,
            false => WorkspaceScriptHealth::Unhealthy,
        }),
        exit_code: Some(script.code.map(|code| (code as f64).into())),
        terminal_id: Some(script.terminal),
    }
}
