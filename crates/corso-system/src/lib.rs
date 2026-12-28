//! What the daemon needs from the machine it runs on: files, processes, sockets, HTTP and time.

pub mod child;
pub mod clock;
pub mod digest;
pub mod file_errors;
pub mod files;
pub mod host_file;
pub mod http;
pub mod https;
pub mod identity;
pub mod kept;
pub mod launch;
pub mod leftovers;
pub mod lock_file;
pub mod log_values;
pub mod machine;
pub mod machine_file;
pub mod node;
pub mod open_files;
pub mod owner_socket;
pub mod processes;
pub mod project_command;
pub mod response;
pub mod service_ports;
pub mod shell;
pub mod shrink;
pub mod starting;
