//! A small WebSocket client (RFC 6455) for Soloist's local API on 127.0.0.1: text frames out, text frames in, pings
//! answered. No TLS and no extensions, because Soloist offers neither.
//!
//! The handshake does not check `Sec-WebSocket-Accept`: that needs SHA-1, and on 127.0.0.1 it proves nothing that the
//! `101` answer from the port Soloist wrote does not already show.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The longest message Soloist's events are expected to reach. A queue with cover art stays far below it.
pub const MAX_MESSAGE: usize = 1 << 20;
/// The longest answer to the handshake.
const MAX_HANDSHAKE: usize = 8 * 1024;

const TEXT: u8 = 0x1;
const CLOSE: u8 = 0x8;
const PING: u8 = 0x9;
const PONG: u8 = 0xA;

/// What the reading side heard.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    Text(String),
    /// The connection ended, by a close frame, an error or a frame that breaks the rules.
    Closed,
}

/// An open connection. Dropping it closes the socket, which ends the reading thread.
#[derive(Debug)]
pub struct Connection {
    writer: Arc<Mutex<Writer>>,
    incoming: Receiver<Incoming>,
    closed: bool,
}

impl Connection {
    /// Connects to `127.0.0.1:port` and finishes the handshake within `timeout`.
    pub fn open(port: u16, timeout: Duration) -> io::Result<Self> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&address, timeout)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let mut writer = Writer {
            stream: stream.try_clone()?,
            seed: seed(),
        };
        let key = writer.key();
        write!(
            writer.stream,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut reader = BufReader::new(stream);
        read_handshake(&mut reader)?;
        reader.get_ref().set_read_timeout(None)?;
        let writer = Arc::new(Mutex::new(writer));
        let (send, incoming) = mpsc::channel();
        let pong = Arc::clone(&writer);
        thread::Builder::new()
            .name("soloist-ws".into())
            .spawn(move || {
                let mut reader = reader;
                loop {
                    match read_message(&mut reader, &pong) {
                        Ok(Some(text)) => {
                            if send.send(Incoming::Text(text)).is_err() {
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => {
                            let _ = send.send(Incoming::Closed);
                            return;
                        }
                    }
                }
            })?;
        Ok(Self {
            writer,
            incoming,
            closed: false,
        })
    }

    /// Sends one text message.
    pub fn send(&self, text: &str) -> io::Result<()> {
        lock(&self.writer).frame(TEXT, text.as_bytes())
    }

    /// The next message already received, without waiting.
    pub fn try_next(&mut self) -> Option<Incoming> {
        if self.closed {
            return None;
        }
        match self.incoming.try_recv() {
            Ok(Incoming::Closed) | Err(TryRecvError::Disconnected) => {
                self.closed = true;
                Some(Incoming::Closed)
            }
            Ok(message) => Some(message),
            Err(TryRecvError::Empty) => None,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let writer = lock(&self.writer);
        let _ = writer.stream.shutdown(std::net::Shutdown::Both);
    }
}

fn lock(writer: &Mutex<Writer>) -> std::sync::MutexGuard<'_, Writer> {
    writer.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The sending half. Client frames are masked, as the protocol requires; the mask only has to vary, not be secret.
#[derive(Debug)]
struct Writer {
    stream: TcpStream,
    seed: u32,
}

impl Writer {
    fn next(&mut self) -> u32 {
        // xorshift32
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        x
    }

    /// The `Sec-WebSocket-Key`: 16 bytes in base64.
    fn key(&mut self) -> String {
        let mut bytes = [0u8; 16];
        for chunk in bytes.chunks_mut(4) {
            chunk.copy_from_slice(&self.next().to_le_bytes());
        }
        base64(&bytes)
    }

    fn frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | opcode);
        match payload.len() {
            n @ 0..=125 => frame.push(0x80 | u8::try_from(n).unwrap_or(125)),
            n @ 126..=0xFFFF => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&u16::try_from(n).unwrap_or(u16::MAX).to_be_bytes());
            }
            n => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        let mask = self.next().to_le_bytes();
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&frame)
    }
}

fn seed() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    (nanos ^ std::process::id().rotate_left(16)) | 1
}

/// Reads the server's answer to the handshake: a `101` that upgrades to `websocket`.
fn read_handshake(reader: &mut impl BufRead) -> io::Result<()> {
    let refused = || io::Error::new(io::ErrorKind::InvalidData, "not a WebSocket answer");
    // Each line is read with a cap, so an endless line can't grow without bound before the size check.
    let mut capped_line = |total: usize, line: &mut String| {
        let room = MAX_HANDSHAKE.saturating_sub(total) + 1;
        reader
            .by_ref()
            .take(u64::try_from(room).unwrap_or(u64::MAX))
            .read_line(line)
    };
    let mut total = 0;
    let mut status = String::new();
    total += capped_line(total, &mut status)?;
    if !status.starts_with("HTTP/1.1 101") {
        return Err(refused());
    }
    let mut upgrade = false;
    loop {
        let mut line = String::new();
        let read = capped_line(total, &mut line)?;
        total += read;
        if read == 0 || total > MAX_HANDSHAKE {
            return Err(refused());
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("upgrade")
            && value.trim().eq_ignore_ascii_case("websocket")
        {
            upgrade = true;
        }
    }
    if upgrade { Ok(()) } else { Err(refused()) }
}

/// Reads frames until a whole text message, answering pings on the way. `None` for a message that is not text.
fn read_message(reader: &mut impl Read, writer: &Mutex<Writer>) -> io::Result<Option<String>> {
    let broken = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
    let mut message = Vec::new();
    let mut kind = None;
    loop {
        let (fin, opcode, payload) = read_frame(reader)?;
        match opcode {
            PING => {
                lock(writer).frame(PONG, &payload)?;
                continue;
            }
            PONG => continue,
            CLOSE => {
                let _ = lock(writer).frame(CLOSE, &[]);
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            0 if kind.is_none() => return Err(broken("continuation without a start")),
            0 => {}
            other if kind.is_some() => {
                return Err(broken(&format!("frame {other} inside a message")));
            }
            other => kind = Some(other),
        }
        if message.len() + payload.len() > MAX_MESSAGE {
            return Err(broken("message too long"));
        }
        message.extend_from_slice(&payload);
        if fin {
            break;
        }
    }
    if kind != Some(TEXT) {
        return Ok(None);
    }
    String::from_utf8(message)
        .map(Some)
        .map_err(|_| broken("text that is not UTF-8"))
}

/// One frame: whether it ends the message, its opcode and its (unmasked) payload.
fn read_frame(reader: &mut impl Read) -> io::Result<(bool, u8, Vec<u8>)> {
    let mut head = [0u8; 2];
    reader.read_exact(&mut head)?;
    let fin = head[0] & 0x80 != 0;
    let opcode = head[0] & 0x0F;
    let masked = head[1] & 0x80 != 0;
    let length = match head[1] & 0x7F {
        126 => {
            let mut bytes = [0u8; 2];
            reader.read_exact(&mut bytes)?;
            u64::from(u16::from_be_bytes(bytes))
        }
        127 => {
            let mut bytes = [0u8; 8];
            reader.read_exact(&mut bytes)?;
            u64::from_be_bytes(bytes)
        }
        n => u64::from(n),
    };
    if length > MAX_MESSAGE as u64 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
    }
    let mut mask = [0u8; 4];
    if masked {
        reader.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; usize::try_from(length).unwrap_or(MAX_MESSAGE)];
    reader.read_exact(&mut payload)?;
    if masked {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }
    Ok((fin, opcode, payload))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod server {
    //! The server side, for the fake Soloist in the tests.

    use super::*;
    use std::net::TcpListener;

    /// Reads one masked client message; `None` when the client closed or a frame was not text.
    pub fn read_text(stream: &mut TcpStream) -> io::Result<Option<String>> {
        loop {
            let (_, opcode, payload) = read_frame(stream)?;
            match opcode {
                TEXT => return Ok(String::from_utf8(payload).ok()),
                CLOSE => return Ok(None),
                _ => {}
            }
        }
    }

    /// Writes one unmasked text frame, as a server does.
    pub fn write_text(stream: &mut TcpStream, text: &str) -> io::Result<()> {
        let mut frame = vec![0x80 | TEXT];
        let len = text.len();
        if len < 126 {
            frame.push(u8::try_from(len).unwrap_or(0));
        } else {
            frame.push(126);
            frame.extend_from_slice(&u16::try_from(len).unwrap_or(u16::MAX).to_be_bytes());
        }
        frame.extend_from_slice(text.as_bytes());
        stream.write_all(&frame)
    }

    /// Writes a ping with `payload`.
    pub fn write_ping(stream: &mut TcpStream, payload: &[u8]) -> io::Result<()> {
        let mut frame = vec![0x80 | PING, u8::try_from(payload.len()).unwrap_or(0)];
        frame.extend_from_slice(payload);
        stream.write_all(&frame)
    }

    /// Accepts one client and answers its handshake.
    pub fn accept(listener: &TcpListener) -> io::Result<TcpStream> {
        let (mut stream, _) = listener.accept()?;
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            request.push(byte[0]);
        }
        stream.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
              Sec-WebSocket-Accept: unchecked\r\n\r\n",
        )?;
        Ok(stream)
    }
}

#[cfg(test)]
mod tests {
    use super::server::*;
    use super::*;
    use crate::tests::PATIENCE;
    use std::net::TcpListener;
    use std::time::Instant;

    fn wait(connection: &mut Connection) -> Incoming {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(message) = connection.try_next() {
                return message;
            }
            assert!(Instant::now() < until, "nothing arrived");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_endless_handshake_line_is_refused_without_reading_it_all() {
        let mut answer = b"HTTP/1.1 101 Switching Protocols\r\nX: ".to_vec();
        answer.resize(10 * MAX_HANDSHAKE, b'a');
        let mut reader = io::Cursor::new(answer);
        assert!(read_handshake(&mut reader).is_err());
        assert!(reader.position() <= (MAX_HANDSHAKE + 1) as u64 * 2);
    }

    #[test]
    fn base64_matches_the_rfc_examples() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0u8; 16]).len(), 24);
    }

    #[test]
    fn messages_go_both_ways_and_pings_are_answered() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let mut stream = accept(&listener).unwrap();
            let got = read_text(&mut stream).unwrap();
            write_ping(&mut stream, b"hi").unwrap();
            let (_, opcode, payload) = read_frame(&mut stream).unwrap();
            write_text(&mut stream, &"x".repeat(300)).unwrap();
            write_text(&mut stream, r#"{"type":"auth_state"}"#).unwrap();
            (got, opcode, payload)
        });
        let mut connection = Connection::open(port, PATIENCE).unwrap();
        connection
            .send(r#"{"type":"command","command":"get_state"}"#)
            .unwrap();
        assert_eq!(wait(&mut connection), Incoming::Text("x".repeat(300)));
        assert_eq!(
            wait(&mut connection),
            Incoming::Text(r#"{"type":"auth_state"}"#.into())
        );
        let (got, opcode, payload) = server.join().unwrap();
        assert_eq!(
            got.as_deref(),
            Some(r#"{"type":"command","command":"get_state"}"#)
        );
        assert_eq!((opcode, payload.as_slice()), (PONG, b"hi".as_slice()));
        // The server went away: the connection says so, once.
        assert_eq!(wait(&mut connection), Incoming::Closed);
        assert_eq!(connection.try_next(), None);
    }

    #[test]
    fn a_port_that_is_not_a_websocket_is_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
        });
        assert!(Connection::open(port, Duration::from_secs(5)).is_err());
        server.join().unwrap();
    }

    #[test]
    fn a_frame_longer_than_the_limit_closes_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let mut stream = accept(&listener).unwrap();
            let mut frame = vec![0x80 | TEXT, 127];
            frame.extend_from_slice(&(MAX_MESSAGE as u64 + 1).to_be_bytes());
            stream.write_all(&frame).unwrap();
            thread::sleep(Duration::from_millis(200));
        });
        let mut connection = Connection::open(port, PATIENCE).unwrap();
        assert_eq!(wait(&mut connection), Incoming::Closed);
        server.join().unwrap();
    }
}
