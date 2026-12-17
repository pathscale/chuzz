//! Terminal client for driving a persistent `chuzz-headless` page over the local control socket.

mod agent_cli;

#[path = "bin_caps.rs"]
mod app_caps;

mod memory_cap;

#[global_allocator]
static ALLOC: rusty_alloc::RustyAlloc = rusty_alloc::RustyAlloc;

fn main() {
    chuzz::wasm_retired::reject_flags();
    chuzz::platform_hardening::startup();
    memory_cap::start();
    let _caps = app_caps::start(&[]);
    chuzz::tune_allocator();
    std::process::exit(agent_cli::run_from_env());
}
