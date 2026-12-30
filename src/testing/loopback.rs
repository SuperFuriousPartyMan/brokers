//! The accept loop behind every fake server.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How long the accept loop sleeps when no connection is waiting.
const IDLE: Duration = Duration::from_millis(2);

/// A server on a loopback port of its own, one thread per connection, until dropped.
///
/// The accept loop polls instead of blocking in `accept`. Waking a blocked `accept` takes a new
/// connection, which fails when the machine has no loopback port left (many test processes at
/// once), and dropping the server then waited for ever.
pub(crate) struct LoopbackServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LoopbackServer {
    pub(crate) fn start(serve: impl Fn(TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("a polling listener");
        let address = listener.local_addr().expect("address");
        let stop = Arc::new(AtomicBool::new(false));
        let serve = Arc::new(serve);
        let thread = {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let Ok((stream, _)) = listener.accept() else {
                        thread::sleep(IDLE);
                        continue;
                    };
                    // Some systems pass the listener's mode on to what it accepts.
                    if stream.set_nonblocking(false).is_err() {
                        continue;
                    }
                    let serve = Arc::clone(&serve);
                    thread::spawn(move || serve(stream));
                }
            })
        };
        Self {
            address,
            stop,
            thread: Some(thread),
        }
    }

    pub(crate) fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    #[test]
    fn serves_until_dropped_and_then_the_port_is_closed() {
        let server = LoopbackServer::start(|mut stream| {
            let _ = stream.write_all(b"hello");
        });
        let address = server.address();
        let mut got = String::new();
        TcpStream::connect(address)
            .unwrap()
            .read_to_string(&mut got)
            .unwrap();
        assert_eq!(got, "hello");
        drop(server);
        assert!(TcpStream::connect(address).is_err());
    }
}
