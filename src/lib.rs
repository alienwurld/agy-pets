pub mod config;

pub mod state {
    pub mod events;
    pub mod tool_labels;
}

pub mod ipc {
    pub mod client;
    pub mod emitter;
    pub mod protocol;
}
