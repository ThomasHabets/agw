//! Run with `cargo run --example test_server` and connect clients to the printed address.
use agw::test_server::TestServer;

#[tokio::main(flavor = "current_thread")]
async fn main() -> agw::Result<()> {
    let server = TestServer::start()?;
    println!("AGW test server listening on {}", server.local_addr());
    println!("Press Ctrl-C to stop.");
    tokio::signal::ctrl_c().await?;
    Ok(())
}
