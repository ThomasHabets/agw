//! In-process connected-mode AGW loopback for application tests.
//! Direct and via requests reach the registered destination on the same port.
use crate::r#async::AGWServer;
use crate::Packet::{
    CallsignHeardQuery, CallsignHeardReply, Connect, ConnectVia, ConnectViaMarked, Data,
    Disconnect, FramesOutstandingConnectionQuery, FramesOutstandingConnectionReply,
    FramesOutstandingPortQuery, FramesOutstandingPortReply, PortCapQuery, PortInfoQuery,
    RegisterCallsign, RegisterCallsignReply, UnregisterCallsign, VersionQuery, VersionReply,
};
use crate::{Baud, Call, Packet, Pid, Port, PortCaps, PortInfo, PortsInfo, Result};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

/// A loopback server with its own runtime. Drop it to stop all connections.
///
/// ```
/// use agw::{Call, Port, test_server::TestServer, v2::{AGW, ConnectRequest}};
/// # fn main() -> agw::Result<()> {
/// let server = TestServer::start()?;
/// let service = AGW::connect_tcp(server.local_addr())?;
/// let caller = AGW::connect_tcp(server.local_addr())?;
/// let destination = Call::from_bytes(b"SERVICE")?;
/// let mut listener = service.listen(Port(1), &destination)?;
/// let mut outgoing = caller.connect(ConnectRequest::new(
///     Port(1), Call::from_bytes(b"CLIENT")?, destination,
/// ))?;
/// let mut incoming = listener.accept()?;
/// outgoing.send(b"ping")?;
/// assert!(matches!(incoming.recv()?, agw::v2::Received::Data(bytes) if bytes == b"ping"));
/// # Ok(()) }
/// ```
pub struct TestServer {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    /// Start listening on an available local TCP port.
    pub fn start() -> Result<Self> {
        let socket = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        socket.set_nonblocking(true)?;
        let addr = socket.local_addr()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let listener = {
            let _guard = runtime.enter();
            tokio::net::TcpListener::from_std(socket)?
        };
        let (stop, mut stopped) = oneshot::channel();
        let thread = std::thread::Builder::new().spawn(move || {
            runtime.block_on(async move {
                let state = Arc::new(Mutex::new(State::default()));
                let mut workers = tokio::task::JoinSet::new();
                let mut id = 0;
                loop {
                    tokio::select! {
                        _result = &mut stopped => break,
                        Some(_) = workers.join_next(), if !workers.is_empty() => {},
                        accepted = listener.accept() => {
                            let Ok((socket,_)) = accepted else {break};
                            id += 1;
                            workers.spawn(client(id, AGWServer::new(socket), state.clone()));
                        }
                    }
                }
                workers.shutdown().await;
            });
        })?;
        Ok(Self {
            addr,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Address for both service and caller TCP connections.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct State {
    clients: HashMap<usize, mpsc::UnboundedSender<Packet>>,
    calls: HashMap<(Port, Call), usize>,
    links: HashMap<(usize, Port, Call, Call), (usize, Pid)>,
}

async fn client(id: usize, socket: AGWServer, state: Arc<Mutex<State>>) {
    let (mut reader, mut writer) = socket.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.lock().unwrap().clients.insert(id, tx);
    tokio::select! {
        () = async { while let Ok(packet) = reader.recv().await {
            state.lock().unwrap().handle(id,packet);
        }} => {},
        () = async { while let Some(packet) = rx.recv().await {
            if writer.send(&packet).await.is_err() {break}
        }} => {},
    }
    let mut state = state.lock().unwrap();
    state.clients.remove(&id);
    state.calls.retain(|_, owner| *owner != id);
    let State { clients, links, .. } = &mut *state;
    links.retain(|(owner, port, src, dst), (peer, pid)| {
        if *peer == id && *owner != id {
            if let Some(tx) = clients.get(owner) {
                let _ = tx.send(Packet::Disconnect {
                    port: *port,
                    pid: *pid,
                    src: dst.clone(),
                    dst: src.clone(),
                });
            }
        }
        *owner != id && *peer != id
    });
}

impl State {
    fn send(&self, id: usize, p: Packet) {
        if let Some(tx) = self.clients.get(&id) {
            let _ = tx.send(p);
        }
    }

    fn connect(&mut self, id: usize, port: Port, pid: Pid, src: Call, dst: Call) {
        let route = (id, port, src.clone(), dst.clone());
        if let Some(&peer) = self.calls.get(&(port, dst.clone())) {
            let reverse = (peer, port, dst.clone(), src.clone());
            if !self.links.contains_key(&route) && !self.links.contains_key(&reverse) {
                self.links.insert(route, (peer, pid));
                self.links.insert(reverse, (id, pid));
                self.send(
                    peer,
                    Packet::IncomingConnect {
                        port,
                        pid,
                        src: src.clone(),
                        dst: dst.clone(),
                    },
                );
                self.send(
                    id,
                    Packet::ConnectionEstablished {
                        port,
                        pid,
                        src: dst,
                        dst: src,
                    },
                );
                return;
            }
        }
        self.send(
            id,
            Packet::ConnectionFailed {
                port,
                pid,
                src: dst,
                dst: src,
                message: "*** CONNECTION FAILED".into(),
            },
        );
    }

    fn disconnect(&mut self, id: usize, port: Port, pid: Pid, src: Call, dst: Call) {
        let Some((peer, _)) = self.links.remove(&(id, port, src.clone(), dst.clone())) else {
            return;
        };
        self.links.remove(&(peer, port, dst.clone(), src.clone()));
        self.send(
            peer,
            Packet::Disconnect {
                port,
                pid,
                src: src.clone(),
                dst: dst.clone(),
            },
        );
        self.send(
            id,
            Packet::Disconnect {
                port,
                pid,
                src: dst,
                dst: src,
            },
        );
    }

    fn handle(&mut self, id: usize, p: Packet) {
        let reply = match p {
            RegisterCallsign(port, call) => {
                let success = *self.calls.entry((port, call.clone())).or_insert(id) == id;
                RegisterCallsignReply {
                    port,
                    call,
                    success,
                }
            }
            UnregisterCallsign(port, call) => {
                let key = (port, call);
                if self.calls.get(&key) == Some(&id) {
                    self.calls.remove(&key);
                }
                return;
            }
            Connect {
                port,
                pid,
                src,
                dst,
            }
            | ConnectVia {
                port,
                pid,
                src,
                dst,
                ..
            }
            | ConnectViaMarked {
                port,
                pid,
                src,
                dst,
                ..
            } => {
                self.connect(id, port, pid, src, dst);
                return;
            }
            Data {
                port,
                ref src,
                ref dst,
                ..
            } => {
                if let Some(&(peer, _)) = self.links.get(&(id, port, src.clone(), dst.clone())) {
                    self.send(peer, p);
                }
                return;
            }
            Disconnect {
                port,
                pid,
                src,
                dst,
            } => {
                self.disconnect(id, port, pid, src, dst);
                return;
            }
            VersionQuery => VersionReply {
                major: 2005,
                minor: 127,
            },
            PortInfoQuery => fake_port_info_reply(),
            PortCapQuery(port) => fake_port_cap_reply(port),
            FramesOutstandingPortQuery(port) => FramesOutstandingPortReply(port, 0),
            FramesOutstandingConnectionQuery { port, src, dst } => {
                FramesOutstandingConnectionReply {
                    port,
                    src,
                    dst,
                    count: 0,
                }
            }
            CallsignHeardQuery(port) => {
                for _ in 0..20 {
                    self.send(
                        id,
                        CallsignHeardReply {
                            port,
                            data: vec![0; 33],
                        },
                    );
                }
                return;
            }
            _ => return,
        };
        self.send(id, reply);
    }
}
fn fake_port_info_reply() -> Packet {
    Packet::PortInfoReply(PortsInfo {
        count: 1,
        ports: vec![PortInfo {
            port: Port(1),
            descr: "Fake AGW port".to_string(),
        }],
    })
}

fn fake_port_cap_reply(port: Port) -> Packet {
    Packet::PortCapReply {
        port,
        caps: PortCaps {
            rate: Baud::B1200,
            traffic_level: None,
            tx_delay: 30,
            tx_tail: 10,
            persist: 63,
            slot_time: 10,
            max_frame: 4,
            active_connections: 0,
            bytes_per_2min: 0,
        },
    }
}
