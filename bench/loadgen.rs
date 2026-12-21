//! A closed-loop HTTP/1.1 load generator with no dependencies.
//!
//! Each connection runs on its own thread: it sends `pipeline` requests,
//! reads that many responses, and repeats. Latency is measured per request
//! from the write of its batch to the end of its response, into a log-linear
//! histogram with about 1.6% resolution. Only status 200 counts as success.
//!
//! loadgen ADDR PATH [--connections N] [--duration S] [--warmup S]
//!                   [--pipeline P] [--close] [--post FILE] [--json]
//!
//! With `--close` every request opens its own connection, and the time to
//! connect is part of its latency.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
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
    pipeline: usize,
    close: bool,
    body: Option<Vec<u8>>,
    json: bool,
}

fn parse_options() -> Options {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: loadgen ADDR PATH [--connections N] [--duration S] [--warmup S] [--pipeline P] [--close] [--post FILE] [--json]");
        std::process::exit(2);
    }
    let mut options = Options {
        address: args[1].parse().expect("ADDR like 127.0.0.1:8080"),
        path: args[2].clone(),
        connections: 16,
        duration: Duration::from_secs(10),
        warmup: Duration::from_secs(2),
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

/// Reads one response, using and refilling `buffer`. Returns its status, or
/// `None` if the connection failed or closed early.
/// The status, and whether the server will close the connection after it.
fn read_response(stream: &mut TcpStream, buffer: &mut Vec<u8>, until_close: bool) -> Option<(u16, bool)> {
    let mut chunk = [0u8; 65536];
    // The head.
    let head_end = loop {
        if let Some(position) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break position + 4;
        }
        let count = stream.read(&mut chunk).ok()?;
        if count == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..count]);
    };
    let head = std::str::from_utf8(&buffer[..head_end]).ok()?.to_ascii_lowercase();
    let status: u16 = head.split(' ').nth(1)?.parse().ok()?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    let closing = head.contains("\r\nconnection: close\r\n");
    for line in head.split("\r\n") {
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().ok();
        } else if line.starts_with("transfer-encoding:") && line.contains("chunked") {
            chunked = true;
        }
    }
    buffer.drain(..head_end);
    if chunked {
        loop {
            let line_end = loop {
                if let Some(position) = buffer.windows(2).position(|w| w == b"\r\n") {
                    break position;
                }
                let count = stream.read(&mut chunk).ok()?;
                if count == 0 { return None; }
                buffer.extend_from_slice(&chunk[..count]);
            };
            let size_text = std::str::from_utf8(&buffer[..line_end]).ok()?;
            let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
            let need = line_end + 2 + size + 2;
            while buffer.len() < need {
                let count = stream.read(&mut chunk).ok()?;
                if count == 0 { return None; }
                buffer.extend_from_slice(&chunk[..count]);
            }
            buffer.drain(..need);
            if size == 0 {
                return Some((status, closing));
            }
        }
    }
    match length {
        Some(length) => {
            while buffer.len() < length {
                let count = stream.read(&mut chunk).ok()?;
                if count == 0 { return None; }
                buffer.extend_from_slice(&chunk[..count]);
            }
            buffer.drain(..length);
        }
        None if until_close => {
            loop {
                let count = stream.read(&mut chunk).ok()?;
                if count == 0 { break; }
            }
            buffer.clear();
        }
        None => {}
    }
    Some((status, closing))
}

struct Tally {
    histogram: Histogram,
    ok: u64,
    bad_status: u64,
    failures: u64,
    connects: u64,
}

fn run_connection(options: Arc<Options>, request: Arc<Vec<u8>>, measuring: Arc<AtomicBool>, stop: Arc<AtomicBool>) -> Tally {
    let mut tally = Tally { histogram: Histogram::new(), ok: 0, bad_status: 0, failures: 0, connects: 0 };
    let batch: Vec<u8> = request.repeat(options.pipeline);
    let mut buffer: Vec<u8> = Vec::with_capacity(65536);
    let mut stream: Option<TcpStream> = None;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        if stream.is_none() {
            match TcpStream::connect(options.address) {
                Ok(s) => {
                    if measuring.load(Ordering::Relaxed) { tally.connects += 1; }
                    let _ = s.set_nodelay(true);
                    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                    buffer.clear();
                    stream = Some(s);
                }
                Err(_) => {
                    tally.failures += 1;
                    thread::sleep(Duration::from_millis(1));
                    continue;
                }
            }
        }
        let s = stream.as_mut().unwrap();
        if s.write_all(if options.close { &request } else { &batch }).is_err() {
            if measuring.load(Ordering::Relaxed) { tally.failures += 1; }
            stream = None;
            continue;
        }
        let expected = if options.close { 1 } else { options.pipeline };
        let mut broken = false;
        for _ in 0..expected {
            match read_response(s, &mut buffer, options.close) {
                Some((status, closing)) => {
                    if measuring.load(Ordering::Relaxed) {
                        tally.histogram.record(started.elapsed().as_nanos() as u64);
                        if status == 200 { tally.ok += 1; } else { tally.bad_status += 1; }
                    }
                    if closing {
                        // Requests pipelined after this one are lost; resend.
                        broken = true;
                        break;
                    }
                }
                None => {
                    if measuring.load(Ordering::Relaxed) { tally.failures += 1; }
                    broken = true;
                    break;
                }
            }
        }
        if broken || options.close {
            stream = None;
        }
    }
    tally
}

fn main() {
    let options = Arc::new(parse_options());
    let request = Arc::new(build_request(&options));
    let measuring = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    for _ in 0..options.connections {
        let (o, r, m, s) = (options.clone(), request.clone(), measuring.clone(), stop.clone());
        handles.push(thread::Builder::new().stack_size(256 * 1024).spawn(move || run_connection(o, r, m, s)).unwrap());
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
}
