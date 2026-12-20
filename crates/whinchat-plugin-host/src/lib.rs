//! `whinchat-plugin-host` (EXPERIMENTAL): runs one WebAssembly plugin in wasmtime inside a
//! sandbox of its own (no file, no socket, no network, no new process). The interface talks
//! to it over standard input and output (`whinchat_ipc::plugin`); the plugin's `http_get` is
//! a request the interface answers, so this process never opens a socket.

pub mod runtime;
pub mod service;
