//! Plugins in TypeScript. They run in Node, on Paseo's own code, which `plugin-host/host.mjs` starts.

use std::path::PathBuf;

use corso_system::node;
use serde_json::{Map, Value};

use crate::parcels::Parcel;
use crate::process::Launch;

const HOST: &str = "plugin-host";
/// Its source, while the daemon is being developed.
const SOURCE: Option<&str> = if cfg!(debug_assertions) {
    Some(env!("CARGO_MANIFEST_DIR"))
} else {
    None
};

/// The Node program for plugins.
#[derive(Debug, Clone)]
pub struct NodeHost(PathBuf);

impl NodeHost {
    /// `None` if it did not come with the daemon.
    pub fn find() -> Option<Self> {
        node::helper(HOST, SOURCE).map(Self)
    }

    /// `bundle` is the plugin's compiled JavaScript. Only this first parcel is for Node alone.
    pub fn plugin(&self, bundle: String) -> Launch {
        self.launch("plugin", Some(("bundle", bundle.into())))
    }

    /// The program that compiles plugins.
    pub fn compiler(&self) -> Launch {
        self.launch("compiler", None)
    }

    fn launch(&self, program: &str, more: Option<(&str, Value)>) -> Launch {
        let start = [("type", "start".into()), ("program", program.into())];
        let start = start.into_iter().chain(more);
        let message: Map<_, _> = start
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        Launch {
            program: node::program(),
            arguments: vec![self.0.join("host.mjs")],
            first: Some(Parcel {
                message,
                bytes: None,
            }),
        }
    }
}
