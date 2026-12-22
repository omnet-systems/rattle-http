//! A closed-loop HTTP/1.1 load generator for Linux with no dependencies.
//!
//! A few threads, by default one per CPU that it may use, each drive many
//! connections with epoll. A connection sends `pipeline` requests, reads that
//! many responses, and repeats. Latency is measured per request from just
//! before the write of its batch to when the end of its response was read,
//! into a log-linear histogram with about 1.6% resolution. Every response is
//! parsed, and only status 200 counts as success.
//!
//! loadgen ADDR PATH [--connections N] [--duration S] [--warmup S] [--threads T]
//!                   [--pipeline P] [--close] [--post FILE] [--json]
//!
//! With `--close` every request opens its own connection, and the time to
//! connect is part of its latency.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const SUB_BUCKETS: usize = 64;
const BUCKETS: usize = 40 * SUB_BUCKETS;

/// Latencies in nanoseconds, bucketed by power of two and then linearly.
#[derive(Clone)]
struct Histogram {
    counts: Vec<u64>,
    total: u64,
    max: u64,
}

impl Histogram {
    fn new() -> Histogram {
        Histogram { counts: vec![0; BUCKETS], total: 0, max: 0 }
    }

    fn index(value: u64) -> usize {
        if value < SUB_BUCKETS as u64 {
            return value as usize;
        }
        let exponent = 63 - value.leading_zeros() as usize; // >= 6
        let shift = exponent - 6;
        let sub = ((value >> shift) as usize) - SUB_BUCKETS;
        let index = (shift + 1) * SUB_BUCKETS + sub;
        index.min(BUCKETS - 1)
    }

    /// The largest value that falls in bucket `index`.
    fn upper(index: usize) -> u64 {
        if index < SUB_BUCKETS {
            return index as u64;
        }
        let shift = index / SUB_BUCKETS - 1;
        let sub = (index % SUB_BUCKETS + SUB_BUCKETS) as u64;
        ((sub + 1) << shift) - 1
    }

    fn record(&mut self, value: u64) {
        self.counts[Histogram::index(value)] += 1;
        self.total += 1;
        if value > self.max {
            self.max = value;
        }
    }

    fn merge(&mut self, other: &Histogram) {
        for (a, b) in self.counts.iter_mut().zip(other.counts.iter()) {
            *a += *b;
        }
        self.total += other.total;
        self.max = self.max.max(other.max);
    }

    fn quantile(&self, q: f64) -> u64 {
        if self.total == 0 {
            return 0;
        }
        let rank = ((self.total as f64) * q).ceil().max(1.0) as u64;
        let mut seen = 0u64;
        for (index, count) in self.counts.iter().enumerate() {
            seen += *count;
            if seen >= rank {
                return Histogram::upper(index).min(self.max);
            }
        }
        self.max
    }
}

struct Options {
    address: SocketAddr,
    path: String,
    connections: usize,
    duration: Duration,
    warmup: Duration,
    threads: usize,
    pipeline: usize,
    close: bool,
    body: Option<Vec<u8>>,
    json: bool,
}

fn parse_options() -> Options {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: loadgen ADDR PATH [--connections N] [--duration S] [--warmup S] [--threads T] [--pipeline P] [--close] [--post FILE] [--json]");
        std::process::exit(2);
    }
    let mut options = Options {
        address: args[1].parse().expect("ADDR like 127.0.0.1:8080"),
        path: args[2].clone(),
        connections: 16,
        duration: Duration::from_secs(10),
        warmup: Duration::from_secs(2),
        threads: thread::available_parallelism().map_or(1, |n| n.get()),
        pipeline: 1,
        close: false,
        body: None,
        json: false,
    };
    let mut i = 3;
    while i < args.len() {
        let value = || args.get(i + 1).expect("missing value").clone();
        match args[i].as_str() {
            "--connections" => { options.connections = value().parse().unwrap(); i += 1; }
            "--duration" => { options.duration = Duration::from_secs_f64(value().parse().unwrap()); i += 1; }
            "--warmup" => { options.warmup = Duration::from_secs_f64(value().parse().unwrap()); i += 1; }
            "--threads" => { options.threads = value().parse::<usize>().unwrap().max(1); i += 1; }
            "--pipeline" => { options.pipeline = value().parse::<usize>().unwrap().max(1); i += 1; }
            "--post" => { options.body = Some(std::fs::read(value()).expect("read --post file")); i += 1; }
            "--close" => options.close = true,
            "--json" => options.json = true,
            other => { eprintln!("unknown option {}", other); std::process::exit(2); }
        }
        i += 1;
    }
    options
}

fn build_request(options: &Options) -> Vec<u8> {
    let mut text = String::new();
    let method = if options.body.is_some() { "POST" } else { "GET" };
    text.push_str(&format!("{} {} HTTP/1.1\r\nHost: localhost\r\n", method, options.path));
    if options.close {
        text.push_str("Connection: close\r\n");
    }
    if let Some(body) = &options.body {
        text.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    text.push_str("\r\n");
    let mut bytes = text.into_bytes();
    if let Some(body) = &options.body {
        bytes.extend_from_slice(body);
    }
    bytes
}

/// What the start of `bytes` holds.
#[derive(Debug, PartialEq)]
enum Parsed {
    More,
    Bad,
    /// A whole response: its size, its status, and whether the server closes the connection after it.
    Response(usize, u16, bool),
    /// A head without a length, so that the body ends with the connection.
    UntilClose(u16),
}

fn find(bytes: &[u8], from: usize, end: &[u8]) -> Option<usize> {
    bytes.get(from..)?.windows(end.len()).position(|w| w == end).map(|at| from + at)
}

fn parse_response(bytes: &[u8]) -> Parsed {
    let mut length: Option<usize> = None;
    let mut chunked = false;
    let mut closing = false;
    let mut status = 0u16;
    let mut at = 0usize;
    // The status line and headers, a line at a time.
    loop {
        let Some(feed) = bytes[at..].iter().position(|b| *b == b'\n') else { return Parsed::More };
        let line = &bytes[at..at + feed + 1];
        let Some(line) = line.strip_suffix(b"\r\n") else { return Parsed::Bad };
        let first = at == 0;
        at += feed + 1;
        if first {
            let digits = match line.strip_prefix(b"HTTP/1.1 ").or(line.strip_prefix(b"HTTP/1.0 ")) {
                Some(rest) if rest.len() >= 3 => &rest[..3],
                _ => return Parsed::Bad,
            };
            match std::str::from_utf8(digits).ok().and_then(|d| d.parse().ok()) {
                Some(value) => status = value,
                None => return Parsed::Bad,
            }
            continue;
        }
        if line.is_empty() {
            break;
        }
        let Some(colon) = line.iter().position(|b| *b == b':') else { return Parsed::Bad };
        let (name, value) = (&line[..colon], line[colon + 1..].trim_ascii());
        if name.eq_ignore_ascii_case(b"content-length") {
            match std::str::from_utf8(value).ok().and_then(|v| v.parse().ok()) {
                Some(value) => length = Some(value),
                None => return Parsed::Bad,
            }
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            chunked = value.eq_ignore_ascii_case(b"chunked");
        } else if name.eq_ignore_ascii_case(b"connection") {
            closing = value.eq_ignore_ascii_case(b"close");
        }
    }
    if chunked {
        loop {
            let Some(end) = find(bytes, at, b"\r\n") else { return Parsed::More };
            let size = std::str::from_utf8(&bytes[at..end]).ok().and_then(|line| usize::from_str_radix(line.split(';').next()?.trim(), 16).ok());
            let Some(size) = size else { return Parsed::Bad };
            at = end + 2 + size + 2;
            if bytes.len() < at {
                return Parsed::More;
            }
            if size == 0 {
                return Parsed::Response(at, status, closing);
            }
        }
    }
    match length {
        Some(length) if bytes.len() >= at + length => Parsed::Response(at + length, status, closing),
        Some(_) => Parsed::More,
        None => Parsed::UntilClose(status),
    }
}

struct Tally {
    histogram: Histogram,
    ok: u64,
    bad_status: u64,
    failures: u64,
    connects: u64,
}

/// Linux's epoll and sockets, from the C library that std links anyway.
mod epoll {
    #[repr(C, packed)]
    #[derive(Clone, Copy)]
    pub struct Event {
        pub flags: u32,
        pub token: u64,
    }
    /// `sockaddr_in`, with the port and address as they go on the wire.
    #[repr(C)]
    pub struct Address {
        pub family: u16,
        pub port: [u8; 2],
        pub ip: [u8; 4],
        pub zero: [u8; 8],
    }
    unsafe extern "C" {
        pub fn epoll_create1(flags: i32) -> i32;
        pub fn epoll_ctl(poll: i32, operation: i32, descriptor: i32, event: *mut Event) -> i32;
        pub fn socket(family: i32, kind: i32, protocol: i32) -> i32;
        pub fn connect(descriptor: i32, address: *const Address, size: u32) -> i32;
        pub fn epoll_wait(poll: i32, events: *mut Event, count: i32, timeout: i32) -> i32;
    }
    pub const IN: u32 = 1;
    pub const OUT: u32 = 4;
    pub const GONE: u32 = 0x8 | 0x10 | 0x2000; // ERR, HUP, RDHUP
    pub const EDGE: u32 = 1 << 31;
}

struct Connection {
    stream: Option<TcpStream>,
    input: Vec<u8>,
    /// Bytes of the batch written, and responses still to come.
    sent: usize,
    expected: usize,
    started: Instant,
}

/// Starts to connect and doesn't wait. Writes and reads say `WouldBlock` until it is done. A server whose
/// accept queue is full can take a second to answer, which must not hold up this thread's other connections.
fn connect(address: SocketAddr) -> std::io::Result<TcpStream> {
    let SocketAddr::V4(v4) = address else { panic!("ADDR has to be IPv4") };
    const STREAM: i32 = 1 | 0o4000 | 0o2000000; // SOCK_STREAM, SOCK_NONBLOCK, SOCK_CLOEXEC
    const IN_PROGRESS: i32 = 115;
    let descriptor = unsafe { epoll::socket(2, STREAM, 0) };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let stream = unsafe { TcpStream::from_raw_fd(descriptor) };
    stream.set_nodelay(true)?;
    let address = epoll::Address { family: 2, port: v4.port().to_be_bytes(), ip: v4.ip().octets(), zero: [0; 8] };
    if unsafe { epoll::connect(descriptor, &address, 16) } < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(IN_PROGRESS) {
            return Err(error);
        }
    }
    Ok(stream)
}

struct Client {
    options: Arc<Options>,
    batch: Vec<u8>,
    poll: OwnedFd,
    connections: Vec<Connection>,
    tally: Tally,
    measuring: Arc<AtomicBool>,
    chunk: Vec<u8>,
}

impl Client {
    fn measuring(&self) -> bool {
        self.measuring.load(Ordering::Relaxed)
    }

    /// Starts a batch, on a new connection if there is none.
    fn send(&mut self, index: usize) {
        self.connections[index].started = Instant::now();
        while self.connections[index].stream.is_none() {
            match connect(self.options.address) {
                Ok(stream) => {
                    let mut event = epoll::Event { flags: epoll::IN | epoll::OUT | 0x2000 | epoll::EDGE, token: index as u64 };
                    let answer = unsafe { epoll::epoll_ctl(self.poll.as_raw_fd(), 1, stream.as_raw_fd(), &mut event) };
                    assert!(answer == 0, "epoll_ctl failed");
                    if self.measuring() { self.tally.connects += 1; }
                    self.connections[index].stream = Some(stream);
                    self.connections[index].input.clear();
                }
                Err(_) => {
                    self.tally.failures += 1;
                    thread::sleep(Duration::from_millis(1));
                }
            }
        }
        let connection = &mut self.connections[index];
        connection.sent = 0;
        connection.expected = self.options.pipeline;
        self.write(index);
    }

    fn write(&mut self, index: usize) {
        let connection = &mut self.connections[index];
        while connection.sent < self.batch.len() {
            let Some(stream) = connection.stream.as_mut() else { return };
            match stream.write(&self.batch[connection.sent..]) {
                Ok(count) => connection.sent += count,
                Err(error) if error.kind() == ErrorKind::WouldBlock => return,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                // Reading finds out what happened, and may find a response first.
                Err(_) => return,
            }
        }
    }

    fn fail(&mut self, index: usize) {
        if self.measuring() { self.tally.failures += 1; }
        self.connections[index].stream = None;
        self.send(index);
    }

    fn record(&mut self, index: usize, status: u16) {
        if self.measuring() {
            self.tally.histogram.record(self.connections[index].started.elapsed().as_nanos() as u64);
            if status == 200 { self.tally.ok += 1; } else { self.tally.bad_status += 1; }
        }
    }

    fn ready(&mut self, index: usize, flags: u32) {
        if self.connections[index].sent < self.batch.len() {
            self.write(index);
        }
        if flags & (epoll::IN | epoll::GONE) == 0 {
            return;
        }
        loop {
            let connection = &mut self.connections[index];
            let Some(stream) = connection.stream.as_mut() else { return };
            let count = match stream.read(&mut self.chunk) {
                Ok(count) => count,
                Err(error) if error.kind() == ErrorKind::WouldBlock => return,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return self.fail(index),
            };
            connection.input.extend_from_slice(&self.chunk[..count]);
            let mut used = 0usize;
            while self.connections[index].expected > 0 {
                match parse_response(&self.connections[index].input[used..]) {
                    Parsed::More => break,
                    Parsed::Bad => return self.fail(index),
                    Parsed::Response(size, status, closing) => {
                        used += size;
                        self.record(index, status);
                        self.connections[index].expected -= 1;
                        if closing {
                            // Requests pipelined after this one are lost; send new ones.
                            self.connections[index].stream = None;
                            return self.send(index);
                        }
                    }
                    Parsed::UntilClose(status) => {
                        if count > 0 { break; }
                        self.record(index, status);
                        self.connections[index].stream = None;
                        return self.send(index);
                    }
                }
            }
            self.connections[index].input.drain(..used);
            if count == 0 {
                return self.fail(index);
            }
            if self.connections[index].expected == 0 {
                if self.options.close {
                    self.connections[index].stream = None;
                }
                return self.send(index);
            }
            // A short read took everything, and more will be another event, unless the end is already known.
            if count < self.chunk.len() && flags & epoll::GONE == 0 {
                return;
            }
        }
    }

    fn run(mut self, stop: Arc<AtomicBool>) -> Tally {
        let mut events = vec![epoll::Event { flags: 0, token: 0 }; 256];
        for index in 0..self.connections.len() {
            self.send(index);
        }
        let mut checked = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let count = unsafe { epoll::epoll_wait(self.poll.as_raw_fd(), events.as_mut_ptr(), 256, 100) };
            for i in 0..count.max(0) as usize {
                let event = events[i];
                self.ready(event.token as usize, event.flags);
            }
            if checked.elapsed() > Duration::from_secs(1) {
                checked = Instant::now();
                for index in 0..self.connections.len() {
                    if self.connections[index].started.elapsed() > Duration::from_secs(5) {
                        self.fail(index);
                    }
                }
            }
        }
        self.tally
    }
}

fn client(options: &Arc<Options>, request: &[u8], connections: usize, measuring: &Arc<AtomicBool>) -> Client {
    let poll = unsafe { epoll::epoll_create1(0o2000000) };
    assert!(poll >= 0, "epoll_create1 failed");
    let connection = || Connection { stream: None, input: Vec::with_capacity(65536), sent: 0, expected: 0, started: Instant::now() };
    Client {
        options: options.clone(),
        batch: request.repeat(options.pipeline),
        poll: unsafe { OwnedFd::from_raw_fd(poll) },
        connections: (0..connections).map(|_| connection()).collect(),
        tally: Tally { histogram: Histogram::new(), ok: 0, bad_status: 0, failures: 0, connects: 0 },
        measuring: measuring.clone(),
        chunk: vec![0u8; 65536],
    }
}

fn main() {
    let mut options = parse_options();
    if options.close {
        options.pipeline = 1;
    }
    let options = Arc::new(options);
    let request = build_request(&options);
    let measuring = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    let threads = options.threads.min(options.connections).max(1);
    for index in 0..threads {
        let share = options.connections / threads + usize::from(index < options.connections % threads);
        let client = client(&options, &request, share, &measuring);
        let stop = stop.clone();
        handles.push(thread::spawn(move || client.run(stop)));
    }
    thread::sleep(options.warmup);
    measuring.store(true, Ordering::SeqCst);
    let started = Instant::now();
    thread::sleep(options.duration);
    measuring.store(false, Ordering::SeqCst);
    let elapsed = started.elapsed().as_secs_f64();
    stop.store(true, Ordering::SeqCst);

    let mut total = Tally { histogram: Histogram::new(), ok: 0, bad_status: 0, failures: 0, connects: 0 };
    for handle in handles {
        let tally = handle.join().unwrap();
        total.histogram.merge(&tally.histogram);
        total.ok += tally.ok;
        total.bad_status += tally.bad_status;
        total.failures += tally.failures;
        total.connects += tally.connects;
    }
    let h = &total.histogram;
    let micros = |q: f64| h.quantile(q) as f64 / 1000.0;
    let rps = total.ok as f64 / elapsed;
    if options.json {
        println!(
            "{{\"requests\":{},\"rps\":{:.1},\"bad_status\":{},\"failures\":{},\"connects\":{},\"p50_us\":{:.1},\"p90_us\":{:.1},\"p99_us\":{:.1},\"p999_us\":{:.1},\"max_us\":{:.1}}}",
            total.ok, rps, total.bad_status, total.failures, total.connects,
            micros(0.5), micros(0.9), micros(0.99), micros(0.999), h.max as f64 / 1000.0
        );
    } else {
        println!("{} ok, {} bad status, {} failed, {} connects in {:.2}s", total.ok, total.bad_status, total.failures, total.connects, elapsed);
        println!("{:.0} requests/s", rps);
        println!("latency p50 {:.1}us  p90 {:.1}us  p99 {:.1}us  p99.9 {:.1}us  max {:.1}us",
            micros(0.5), micros(0.9), micros(0.99), micros(0.999), h.max as f64 / 1000.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_monotonic_and_tight() {
        let mut last = 0usize;
        for value in [0u64, 1, 63, 64, 65, 127, 128, 1000, 1_000_000, 60_000_000_000] {
            let index = Histogram::index(value);
            assert!(index >= last);
            last = index;
            let upper = Histogram::upper(index);
            assert!(upper >= value, "{} {}", value, upper);
            assert!((upper - value) as f64 <= value as f64 / 32.0 + 1.0, "{} {}", value, upper);
        }
        let mut h = Histogram::new();
        for v in 1..=1000u64 { h.record(v * 1000); }
        let p50 = h.quantile(0.5);
        assert!((490_000..=520_000).contains(&p50), "{}", p50);
    }

    #[test]
    fn parses_responses() {
        let whole = b"HTTP/1.1 200 OK\r\ncontent-LENGTH: 2\r\nConnection: close\r\n\r\nhi";
        assert_eq!(parse_response(whole), Parsed::Response(whole.len(), 200, true));
        let chunked = b"HTTP/1.1 404 No\r\nTransfer-Encoding: chunked\r\n\r\n2;a=b\r\nhi\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked), Parsed::Response(chunked.len(), 404, false));
        for bytes in [&whole[..], &chunked[..]] {
            for size in 0..bytes.len() {
                assert_eq!(parse_response(&bytes[..size]), Parsed::More, "{size}");
            }
        }
        assert_eq!(parse_response(b"HTTP/1.0 200 OK\r\nA: b\r\n\r\nrest"), Parsed::UntilClose(200));
        assert_eq!(parse_response(b"HTTP/1.1 200 OK\nA: b\n\n"), Parsed::Bad);
    }
}
