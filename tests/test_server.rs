use agw::{r#async::AGW, test_server::TestServer, Call, Packet, Pid, Port, Result};
use std::time::Duration;

#[tokio::test]
async fn concurrent_callers() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let server = TestServer::start()?;
        let addr = server.local_addr().to_string();
        let service = AGW::new(&addr).await?;
        let first = AGW::new(&addr).await?;
        let second = AGW::new(&addr).await?;
        let destination = Call::from_bytes(b"SERVICE")?;
        let a = Call::from_bytes(b"FIRST")?;
        let b = Call::from_bytes(b"SECOND")?;
        let port = Port(1);
        let pid = Pid(0xf0);
        assert!(first
            .connect(port, pid, &a, &destination, &[])
            .await
            .is_err());
        let mut listener = service.listen(port, &destination).await?;
        assert!(second.register_callsign(port, &destination).await.is_err());
        let mut outgoing_a = first.connect(port, pid, &a, &destination, &[]).await?;
        let mut incoming_a = listener.accept().await?;
        let mut outgoing_b = second.connect(port, pid, &b, &destination, &[]).await?;
        let mut incoming_b = listener.accept().await?;
        outgoing_a.send(&[0, 255]).await?;
        outgoing_b.send(&[255, 0]).await?;
        assert!(matches!(incoming_b.recv().await?,Packet::Data{data,..} if data == [255,0]));
        assert!(matches!(incoming_a.recv().await?,Packet::Data{data,..} if data == [0,255]));
        incoming_b.send(b"B").await?;
        incoming_a.send(b"A").await?;
        assert!(matches!(outgoing_a.recv().await?,Packet::Data{data,..} if data == b"A"));
        assert!(matches!(outgoing_b.recv().await?,Packet::Data{data,..} if data == b"B"));
        tokio::io::AsyncWriteExt::shutdown(&mut outgoing_a).await?;
        assert!(matches!(
            incoming_a.recv().await?,
            Packet::Disconnect { .. }
        ));
        outgoing_b.send(b"again").await?;
        assert!(matches!(incoming_b.recv().await?,Packet::Data{data,..} if data == b"again"));
        drop(server);
        Ok(())
    })
    .await
    .expect("AGW exchange timed out")
}

#[tokio::test]
async fn socket_loss_releases_callsign() -> Result<()> {
    use agw::r#async::AGWServer;
    use tokio::net::TcpStream;
    tokio::time::timeout(Duration::from_secs(10), async {
        let server = TestServer::start()?;
        let mut owner = AGWServer::new(TcpStream::connect(server.local_addr()).await?);
        let mut caller = AGWServer::new(TcpStream::connect(server.local_addr()).await?);
        let call = Call::from_bytes(b"SERVICE")?;
        let registration = Packet::RegisterCallsign(Port(1), call.clone());
        owner.send(&registration).await?;
        assert!(matches!(
            owner.recv().await?,
            Packet::RegisterCallsignReply { success: true, .. }
        ));
        caller
            .send(&Packet::Connect {
                port: Port(1),
                pid: Pid(0xf0),
                src: Call::from_bytes(b"CLIENT")?,
                dst: call,
            })
            .await?;
        assert!(matches!(
            caller.recv().await?,
            Packet::ConnectionEstablished { .. }
        ));
        drop(owner);
        assert!(matches!(caller.recv().await?, Packet::Disconnect { .. }));
        caller.send(&registration).await?;
        assert!(matches!(
            caller.recv().await?,
            Packet::RegisterCallsignReply { success: true, .. }
        ));
        drop(server);
        assert!(caller.recv().await.is_err());
        Ok(())
    })
    .await
    .expect("AGW cleanup timed out")
}
