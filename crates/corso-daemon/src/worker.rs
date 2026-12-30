//! The process that does the work: it opens the data folder, listens, and ends in good order.

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, bail};
use axum::{Extension, Router};
use corso_agents::Agents;
use corso_agents::catalogs::{self, Catalogs, Known};
use corso_agents::installations::Installations;
use corso_agents::post::AgentAudience;
use corso_agents::schedules::Schedules;
use corso_code_hosts::CodeHosts;
use corso_code_hosts::watches::Watches;
use corso_config::listening::{Address, Listener, without_delay};
use corso_config::log_lines::FATAL;
use corso_config::passwords::Passwords;
use corso_config::{Config, Settings, catalog_limit};
use corso_events::EventBus;
use corso_git as git;
use corso_opencode as opencode;
use corso_plugins::providers::PluginProviders;
use corso_plugins::service::{Plugins, Setup};
use corso_plugins::sessions::PluginId;
use corso_plugins::sources::Sources as PluginSources;
use corso_plugins::sources::registry::Registries;
use corso_server as connections;
use corso_server::agent_hooks::AgentHooks;
use corso_server::far_watch::RemoteLookout;
use corso_server::lifecycle::{Notice, Stopping, TerminalFate, begun};
use corso_server::machines::KnownMachines;
use corso_server::phones::PushService;
use corso_server::plugin_changes::Changes;
use corso_server::pushes::Pushes;
use corso_server::skill_folders::SkillFolders;
use corso_server::skills::Skills;
use corso_server::{
    ConnectedHosts, Creations, Daemon, Downloads, Lists, MoreAddresses, PASEO_VERSION, Pairing,
    Peer, PluginDoor, Relay, Screens, ServerIdentity, Sessions, WebApp, agent_door, settings,
    terminal_reports,
};
use corso_storage::Storage;
use corso_storage::catalog_file::CatalogFile;
use corso_system::leftovers::Leftovers;
use corso_system::lock_file::Endpoints;
use corso_system::machine_file::{self, MachineFile};
use corso_system::owner_socket::{self, OwnerSocket};
use corso_system::{identity, machine};
use corso_terminal_host as terminal_worker;
use corso_terminal_host::terminals::{self, Terminals};
use corso_tunnels::Tunnels;
use corso_workspaces::Directory;
use corso_workspaces::icons::Icons;
use corso_workspaces::scripts::Scripts;
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};

use crate::adapters::configured;
use crate::adapters::equipped::{self, Door};
use crate::older_agents;

/// How long the end may take. The supervisor is about to use force then.
const LIMIT: Duration = Duration::from_secs(10);
/// How long clients have to take their last messages. Longer than they wait for answers.
const GOODBYES: Duration = Duration::from_secs(4);
/// How long plugins may take for what they still heard of. As in Paseo.
const HOOKS: Duration = Duration::from_secs(5);

pub async fn run(config: Config) -> anyhow::Result<()> {
    let stopping = Stopping::default();
    stopping.obey_supervisor();
    let identity = ServerIdentity {
        server_id: identity::server_id(&config.home, config.server_id.as_deref())?,
        host_name: machine::host_name().await,
        machine_kind: machine::kind().await,
        desktop: config.desktop,
        started_at: format!("{:.3}", jiff::Timestamp::now()),
    };
    let server_id = identity.server_id.clone();
    let machine_file = MachineFile::new(&config.home);
    let known_machines = machine_file.load();
    if let Err(error) = &known_machines {
        tracing::error!("Cannot read the known machines: {error:#}");
    }
    let known_machines = known_machines.ok();
    let mark = known_machines
        .as_ref()
        .and_then(|known| known.mark().clone());
    let passwords = Passwords::after(config.password, &mark)?;
    let machine_keys = machine_file::own_keys(&config.home)?;
    let push_service = PushService::new(config.push_service.as_deref())
        .context("PASEO_PUSH_URL is not an address")?;
    git::limit(config.git);
    let updates = Arc::new(EventBus::default());
    let workspaces = Directory::load(
        &config.home,
        identity.server_id.clone(),
        config.user_home.clone(),
        Arc::clone(&updates),
    )?;
    let workspaces = workspaces.with_worktrees(config.worktrees.clone());
    let development = config.development;
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok();
    let own_place = OwnerSocket::place(&config.home, runtime.as_deref());
    // Then there is one socket for both, and everybody who can open it is the user.
    let is_own = matches!(&config.listen, Address::Socket(path) if *path == own_place);
    let network = match is_own {
        true => None,
        false => Some(config.listen.open().await?),
    };
    let bound = match &network {
        Some(Listener::Network(network)) => Some(network.local_addr()?),
        Some(Listener::Socket(..)) | None => None,
    };
    let (own_door, near) = agent_door::place(bound).await?;
    let door = Door {
        url: format!("{near}{}", agent_door::PATH),
        keys: Arc::default(),
    };
    let agent_keys = Arc::clone(&door.keys);
    let home = config.home.clone();
    let limit = std::env::var("PASEO_PROVIDER_REFRESH_TIMEOUT_MS").ok();
    let limit = limit.and_then(|limit| catalog_limit(limit.trim().parse().ok()?));
    let from_plugins = Arc::new(PluginProviders::new(configured::NAMES));
    let offered = Arc::clone(&from_plugins);
    let make = move |settings: &Settings| {
        let instructions = settings.instructions();
        let limit = settings.catalog_limit().or(limit);
        let tools = settings.chosen();
        let (settings, chosen) = settings.providers()?;
        let (providers, starts) =
            configured::providers(settings, &offered, development, &instructions, &home);
        Ok(Known {
            settings: chosen,
            limit: limit.unwrap_or(catalogs::LIMIT),
            starts,
            ..Known::new(equipped::providers(providers, &tools, &door))
        })
    };
    let known = make(&config.settings).context("config.json: agents.providers")?;
    let keys = identity::key_pair(&config.home)?;
    opencode::unpack_first(&config.home).context("cannot write the plugin for OpenCode")?;
    tokio::spawn(Leftovers::find(&config.home).end());
    let storage = Storage::open(&config.home)?;
    let user_home = config.user_home.to_string_lossy().into_owned();
    let catalogs = Catalogs::new(known, user_home, Arc::clone(&updates));
    let saved = config.home.join("cache/provider-catalogs.json");
    let catalogs = Arc::new(catalogs.keeping(CatalogFile::new(saved)));
    tokio::spawn(Arc::clone(&catalogs).keep_fresh());
    let agents = Arc::new(Agents::load(catalogs, storage, Arc::clone(&updates)).await?);
    older_agents::place(&agents, &workspaces).await?;

    let listen = match bound {
        Some(bound) => config.listen.with_port(bound),
        None => config.listen,
    };
    let listen = listen.to_string();
    settings::shown(&config.settings).context("config.json has a wrong setting")?;
    let prompt = config.settings.resume_prompt();
    let active = workspaces.active().await;
    let code_hosts = Arc::new(CodeHosts::default());
    let schedules = Schedules::load(&config.home, Arc::new(Arc::downgrade(&agents))).await?;
    agents.end_heartbeats(&schedules);
    // Before the followers, for whom an agent that watches something is not done.
    let sources = Arc::<CodeHosts>::clone(&code_hosts);
    let watches = Watches::start(
        &config.home,
        sources,
        Arc::new(AgentAudience(Arc::downgrade(&agents))),
    )
    .await;
    agents.forget_watches(&watches);
    // Before anything happens to the agents, so that their followers miss nothing.
    let followers = agents.tell_followers(server_id.clone()).await?;
    agents.go_on(prompt.as_deref(), &active).await;
    let own = tokio::task::block_in_place(|| OwnerSocket::bind(own_place));
    let own = match own {
        Err(error) if !is_own => {
            tracing::warn!(%error, "Failed to start local owner IPC listener; continuing without local owner IPC");
            None
        }
        own => Some(own.context("cannot open the owner socket")?),
    };
    let (socket, local) = own.unzip();
    let notice = socket.as_ref();
    let notice = notice.map(|socket| owner_socket::Notice::write(&config.home, socket, &server_id));
    let notice = notice.transpose()?;
    let cli = std::env::var("PASEO_CLI").ok();
    let start = terminals::start(cli.as_deref());
    let reports = Some(format!("{near}{}", terminal_reports::PATH));
    let launch = terminal_worker::launch(config.home.clone());
    let terminals = Terminals::load(
        config.home.clone(),
        launch,
        start,
        reports,
        Arc::clone(&updates),
    );
    let agent_hooks = AgentHooks::new(&config.user_home, |name| std::env::var(name).ok());
    agent_hooks
        .follow(|| config.settings.wants_agent_hooks())
        .await;
    let terminals = terminals.await;
    let tunnels = corso_tunnels::built_in(&config.home);
    let built_in = tunnels.iter().map(|it| PluginId::new(&*it.about().plugin));
    let built_in = built_in.collect();
    let tunnels = Arc::new(Tunnels::new(tunnels, Arc::clone(&updates)));
    let registries = Registries::new(config.plugin_registry, &config.plugin_registries);
    let plugin_sources = PluginSources::open(&config.home, registries)
        .context("cannot read where the plugins are from")?;
    let settings = Arc::new(config.settings);
    let daemon = Arc::new_cyclic(|daemon| {
        let plugins = Plugins::new(Setup {
            version: PASEO_VERSION.into(),
            user_home: config.user_home.clone(),
            settings_folder: config.home.join("plugin-settings"),
            sources: plugin_sources,
            built_in,
            settings: Arc::clone(&settings),
            server: Arc::new(PluginDoor(Weak::clone(daemon))),
            updates: Arc::clone(&updates),
            tunnels: Arc::clone(&tunnels),
            providers: from_plugins,
        });
        let changes = Arc::new(Changes::new(Arc::clone(&plugins), Arc::clone(&settings)));
        terminals.prepare_with(Arc::clone(&changes) as _);
        workspaces.change_with(Arc::clone(&changes) as _);
        workspaces.manage_with(Arc::clone(&plugins) as _);
        agents.change_with(Arc::clone(&changes) as _);
        agents.attachments().give_with(Arc::clone(&changes) as _);
        Daemon {
            plugins,
            changes,
            terminals,
            agent_hooks,
            skills: Skills::new(SkillFolders::new(&config.user_home)),
            scripts: Scripts::new(Arc::clone(&updates)),
            tunnels,
            tunnel_tickets: Default::default(),
            browsers: Default::default(),
            agents,
            followers,
            icons: Icons::new(&config.home),
            installations: Arc::new(Installations::new(Arc::clone(&updates))),
            home: config.home.clone(),
            code_hosts,
            watches,
            schedules,
            creations: Creations::new(config.home.join("creations"), Arc::clone(&updates)),
            lists: Lists::default(),
            sessions: Sessions::new(Arc::clone(&updates)),
            hosts: ConnectedHosts::load(
                &config.home,
                config.user_home.clone(),
                &identity.server_id,
                &identity.host_name,
                machine_keys.clone(),
                Arc::clone(&updates),
            ),
            machines: KnownMachines::new(machine_keys, machine_file, known_machines),
            updates,
            screens: Screens::default(),
            pushes: Pushes::load(&config.home, push_service),
            downloads: Downloads::default(),
            lanes: connections::Lanes::default(),
            diffs: Arc::default(),
            identity,
            passwords,
            agent_keys,
            settings,
            providers: Box::new(make),
            workspaces,
            listen: listen.clone(),
            more_addresses: MoreAddresses::new(bound.is_some()),
            is_open: false.into(),
            stopping: stopping.clone(),
            pairing: Pairing {
                public_key: keys.public,
                relay: config.relay.public.clone(),
            },
            relay: Relay::new(config.relay, keys.keys),
            web_app: WebApp {
                folder: config.web_app,
            },
        }
    });
    // It can be another one since the last time.
    daemon.machines.follow(&daemon.passwords);
    daemon.hosts.start();
    daemon
        .followers
        .look_out(Arc::new(RemoteLookout(Arc::downgrade(&daemon))));
    tokio::spawn(connections::watching::keep(Arc::clone(&daemon)));
    let own = Arc::clone(&daemon);
    tokio::spawn(async move { own.scripts.look_after().await });
    connections::script_requests::close_tunnels_of_ended(Arc::clone(&daemon));
    let own = Arc::clone(&daemon);
    tokio::spawn(corso_agents::stop_idle(
        Arc::clone(&daemon.agents),
        move || own.settings.stops_idle_agents(),
    ));
    tokio::spawn(connections::host_looks::keep(Arc::clone(&daemon)));
    tokio::spawn(connections::merge_archives::keep(Arc::clone(&daemon)));
    tokio::spawn(connections::agent_commands::follow(Arc::clone(&daemon)));
    tokio::spawn(connections::follow_projects(Arc::clone(&daemon)));
    tokio::spawn(connections::load::report(Arc::clone(&daemon)));
    connections::journal::follow(&daemon.updates, daemon.sessions.clone());
    let kept = Arc::clone(&daemon);
    tokio::spawn(async move {
        if let Err(error) = kept.skills.repair_installed(&kept.settings).await {
            tracing::error!(%error, "Failed to maintain orchestration skills at startup");
        }
    });
    let followed = Arc::clone(&daemon);
    tokio::spawn(async move {
        let archived = |id: &str| followed.scripts.put_away(id);
        followed.workspaces.follow_repositories(archived).await;
    });
    connections::pushing::follow(Arc::clone(&daemon));
    connections::plugin_hooks::follow(&daemon).await;
    let plugins = Arc::clone(&daemon.plugins);
    let may_answer = move || plugins.has_hook("agent.permission.before");
    daemon.followers.hold_questions(may_answer);
    let routes = connections::routes(Arc::clone(&daemon));
    let peer = match network {
        Some(Listener::Socket(..)) => Peer::Socket,
        _ => Peer::Network,
    };
    let strangers = routes.clone().layer(Extension(peer));
    let strangers = strangers_at(network, strangers, stopping.clone());
    let owner = owner_at(
        local,
        routes.layer(Extension(Peer::Owner)),
        stopping.clone(),
    );
    let servers = tokio::spawn(async { tokio::try_join!(strangers, owner) });
    if let Some(own_door) = own_door {
        let routes = agent_door::alone(Arc::clone(&daemon));
        let routes = routes.into_make_service_with_connect_info::<SocketAddr>();
        let door = axum::serve(without_delay(own_door), routes)
            .with_graceful_shutdown(begun(stopping.follow()));
        tokio::spawn(door.into_future());
    }
    stop_on_signals(stopping.clone())?;
    tokio::select! {
        started = daemon.plugins.start() => {
            started.map_err(|error| anyhow::anyhow!("{error}"))?;
            let plugins = Arc::clone(&daemon.plugins);
            tokio::spawn(async move {
                let reason = plugins.needed_one_failed().await;
                tracing::error!(target: FATAL, "{reason}");
                Notice::Fail { reason }.send();
            });
            // The agents of a schedule may need a plugin.
            connections::schedule_runs::begin(&daemon);
            daemon.is_open.store(true, Ordering::SeqCst);
        }
        () = begun(stopping.follow()) => {}
    }
    daemon.more_addresses.follow(&daemon, config.more).await;
    Relay::follow(&daemon)?;
    tracing::info!(listen, home = %config.home.display(), "ready");
    Notice::ready(Endpoints {
        listen,
        server_id,
        owner: socket
            .as_ref()
            .map(|socket| socket.path.to_string_lossy().into_owned()),
    })
    .send();

    begun(stopping.follow()).await;
    tracing::info!("stopping");
    daemon.schedules.stop();
    daemon.hosts.stop();
    daemon.watches.close().await;
    daemon.followers.stop();
    daemon.agents.refuse_new();
    let end = async {
        // A client that does not listen must not keep the others' agents from being saved.
        if tokio::time::timeout(GOODBYES, stopping.all_done())
            .await
            .is_err()
        {
            tracing::warn!("some clients did not take their last messages");
            servers.abort();
        }
        if daemon.settings.resume_prompt().is_some() {
            daemon.agents.note_interrupted().await;
        }
        let terminals = async {
            match stopping.terminals() {
                TerminalFate::Stay => daemon.terminals.leave().await,
                // The supervisor tries again.
                TerminalFate::End => {
                    if let Err(error) = daemon.terminals.close().await {
                        tracing::error!("{error}");
                    }
                }
            }
        };
        let updates = daemon.installations.updates.stop();
        let tunnels = daemon.tunnels.close_all();
        let agents = async {
            daemon.agents.close().await;
            // Plugins still hear that the agents are gone.
            let heard = daemon.plugins.hooks_are_done();
            if tokio::time::timeout(HOOKS, heard).await.is_err() {
                tracing::warn!("Plugin lifecycle events did not finish");
            }
            daemon.plugins.stop().await;
        };
        tokio::join!(agents, terminals, updates, tunnels);
    };
    let ended = tokio::time::timeout(LIMIT, end).await;
    drop((notice, socket));
    if ended.is_err() {
        bail!("the daemon did not end in time");
    }
    tracing::info!("Server closed");
    Ok(())
}

/// Serves whoever reaches the address of the daemon, until the daemon stops.
async fn strangers_at(
    at: Option<Listener>,
    routes: Router,
    stopping: Stopping,
) -> std::io::Result<()> {
    let end = begun(stopping.follow());
    match at {
        None => Ok(()),
        Some(Listener::Network(listener)) => {
            let routes = routes.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(without_delay(listener), routes)
                .with_graceful_shutdown(end)
                .await
        }
        Some(Listener::Socket(_file, listener)) => {
            axum::serve(listener, routes)
                .with_graceful_shutdown(end)
                .await
        }
    }
}

/// Serves the user, who needs no password.
async fn owner_at(
    at: Option<UnixListener>,
    routes: Router,
    stopping: Stopping,
) -> std::io::Result<()> {
    let Some(listener) = at else { return Ok(()) };
    axum::serve(listener, routes)
        .with_graceful_shutdown(begun(stopping.follow()))
        .await
}

fn stop_on_signals(stopping: Stopping) -> anyhow::Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        stopping.begin(TerminalFate::End);
    });
    Ok(())
}
