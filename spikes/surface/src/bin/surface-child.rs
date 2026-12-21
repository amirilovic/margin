//! The editor process. The host starts it with the control socket on fd 3.

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_target(false)
        .init();
    if let Err(error) = surface::child::run() {
        log::error!("surface-child: {error:#}");
        std::process::exit(1);
    }
}
