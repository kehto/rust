//! Run the Field desk host on a loopback port.

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    kehto_host_shell::run(std::env::args().skip(1))
}
