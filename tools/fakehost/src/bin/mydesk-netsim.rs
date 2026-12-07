//! `mydesk-netsim`: a UDP relay that behaves like a slow shared Wi-Fi link,
//! for tests on one machine (no root, no `tc`).
//!
//! The client (fakehost) sends to `--listen`; packets are relayed to
//! `--target` and replies come back the same way. Both directions share one
//! FIFO served at `--rate-mbit` (a phone hotspot is half-duplex airtime),
//! with a drop-tail limit of `--queue-kb`, a fixed one-way `--delay-ms` and
//! `--loss-pct` random loss (Wi-Fi interference), deterministic per `--seed`.
//! With `--dip-mbit` the rate drops to that value for `--dip-secs` out of
//! every `--period-secs`, like Wi-Fi rate adaptation when the signal fades:
//! a sender that keeps the buffer full then holds everyone behind it.
//! Prints `LISTEN <addr>` on stdout, then runs until killed.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Parser;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, Notify};
use tokio::time::Instant;

#[derive(Parser, Debug)]
#[command(name = "mydesk-netsim", about = "UDP relay that simulates a slow, buffered Wi-Fi link")]
struct Cli {
    #[arg(long, default_value = "127.0.0.1:0")]
    listen: SocketAddr,
    #[arg(long)]
    target: SocketAddr,
    /// Link rate shared by both directions, in Mbit/s.
    #[arg(long, default_value_t = 40.0)]
    rate_mbit: f64,
    /// Bottleneck buffer; packets beyond it are dropped.
    #[arg(long, default_value_t = 256)]
    queue_kb: usize,
    /// One-way propagation delay added to every packet.
    #[arg(long, default_value_t = 3)]
    delay_ms: u64,
    /// Percentage of packets lost at random, both directions.
    #[arg(long, default_value_t = 0.0)]
    loss_pct: f64,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Rate during a dip (0 = no dips).
    #[arg(long, default_value_t = 0.0)]
    dip_mbit: f64,
    #[arg(long, default_value_t = 2.0)]
    dip_secs: f64,
    #[arg(long, default_value_t = 6.0)]
    period_secs: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dir {
    ToTarget,
    ToClient,
}

#[derive(Default)]
struct Queue {
    packets: VecDeque<(Dir, Vec<u8>)>,
    bytes: usize,
    dropped: u64,
    lost: u64,
    rng: u64,
}

impl Queue {
    /// xorshift64: true with probability `pct` %.
    fn coin(&mut self, pct: f64) -> bool {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        ((x >> 11) as f64 / (1u64 << 53) as f64) * 100.0 < pct
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let front = Arc::new(UdpSocket::bind(cli.listen).await?);
    let back = Arc::new(UdpSocket::bind(if cli.target.is_ipv4() { "127.0.0.1:0" } else { "[::1]:0" }).await?);
    back.connect(cli.target).await?;
    println!("LISTEN {}", front.local_addr()?);
    let client: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
    let queue: Arc<Mutex<Queue>> =
        Arc::new(Mutex::new(Queue { rng: cli.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, ..Default::default() }));
    let loss = cli.loss_pct;
    let notify = Arc::new(Notify::new());
    let limit = cli.queue_kb * 1024;

    let enqueue = {
        let (queue, notify) = (queue.clone(), notify.clone());
        move |dir: Dir, data: Vec<u8>| {
            let mut q = queue.lock().unwrap();
            if q.bytes + data.len() > limit {
                q.dropped += 1;
                return;
            }
            if loss > 0.0 && q.coin(loss) {
                q.lost += 1;
                return;
            }
            q.bytes += data.len();
            q.packets.push_back((dir, data));
            drop(q);
            notify.notify_one();
        }
    };
    {
        let (front, client, enqueue) = (front.clone(), client.clone(), enqueue.clone());
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, from)) = front.recv_from(&mut buf).await {
                *client.lock().unwrap() = Some(from);
                enqueue(Dir::ToTarget, buf[..n].to_vec());
            }
        });
    }
    {
        let back = back.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok(n) = back.recv(&mut buf).await {
                enqueue(Dir::ToClient, buf[..n].to_vec());
            }
        });
    }

    // Delay line: packets leave the link in order, `delay` after serialisation.
    let (line_tx, mut line_rx) = mpsc::unbounded_channel::<(Instant, Dir, Vec<u8>)>();
    {
        let (front, back, client) = (front.clone(), back.clone(), client.clone());
        tokio::spawn(async move {
            while let Some((due, dir, data)) = line_rx.recv().await {
                tokio::time::sleep_until(due).await;
                match dir {
                    Dir::ToTarget => {
                        let _ = back.send(&data).await;
                    }
                    Dir::ToClient => {
                        let to = *client.lock().unwrap();
                        if let Some(to) = to {
                            let _ = front.send_to(&data, to).await;
                        }
                    }
                }
            }
        });
    }

    // Serialiser: one packet at a time at the link rate.
    let start = Instant::now();
    let rate_at = |t: Instant| {
        let phase = t.saturating_duration_since(start).as_secs_f64() % cli.period_secs.max(0.1);
        let mbit = if cli.dip_mbit > 0.0 && phase >= cli.period_secs - cli.dip_secs { cli.dip_mbit } else { cli.rate_mbit };
        mbit * 1e6 / 8.0
    };
    let delay = Duration::from_millis(cli.delay_ms);
    let mut free_at = Instant::now();
    let mut last_report = Instant::now();
    loop {
        let next = queue.lock().unwrap().packets.pop_front();
        let Some((dir, data)) = next else {
            notify.notified().await;
            continue;
        };
        let now = Instant::now();
        // Virtual link clock: while busy it runs on its own, so late timer
        // wake-ups don't slow the link down; after idle it restarts at now.
        if free_at + Duration::from_millis(2) < now {
            free_at = now;
        }
        free_at += Duration::from_secs_f64((data.len() + 28) as f64 / rate_at(free_at));
        // Sleep in ≥1 ms steps (timer resolution); keep the byte count until sent.
        if free_at > now + Duration::from_millis(1) {
            tokio::time::sleep_until(free_at).await;
        }
        {
            let mut q = queue.lock().unwrap();
            q.bytes -= data.len();
            if last_report.elapsed() >= Duration::from_secs(5) {
                eprintln!("netsim: queue {} KB, dropped {} packets (full), lost {} (random)", q.bytes / 1024, q.dropped, q.lost);
                last_report = Instant::now();
            }
        }
        let _ = line_tx.send((free_at + delay, dir, data));
    }
}
