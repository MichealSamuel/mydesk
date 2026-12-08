//! H.264 decode on a worker thread (never on the UI thread).
//!
//! The network task calls [`VideoDecoder::push`] for each received access unit.
//! The worker decodes with openh264, converts YUV to RGBA into an egui
//! [`ColorImage`], and parks it in a one-slot mailbox the UI takes from.
//!
//! Latency over completeness: the queue is short, and when the worker falls
//! behind it still decodes every frame (P-frames need their references) but
//! converts and shows only the newest one. After a decode error or a queue
//! overflow, frames are skipped until the next keyframe, and the
//! `on_need_keyframe` callback runs for every frame skipped meanwhile, so the
//! request is repeated (the callback rate-limits) until a keyframe arrives.
//! Network gaps are handled earlier, by `Session::recv_frame`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui::ColorImage;
use mydesk_core::proto::FrameHeader;
use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::OpenH264API;
use openh264::formats::YUVSource;

/// Frames that may wait for the decoder before we start dropping. Small, so
/// latency can't build up; big enough to absorb the burst that follows a
/// network hiccup (frames waiting behind a newer one are decoded but not
/// converted, which is fast). Beyond it, a fresh keyframe beats catching up.
const QUEUE_DEPTH: usize = 6;

pub struct DecodedFrame {
    /// Sequence number of the frame, for diagnostics.
    #[allow(dead_code)]
    pub seq: u32,
    pub image: ColorImage,
}

#[derive(Default)]
struct Timing {
    first: Option<Instant>,
    last: Option<Instant>,
    interval_sum_s: f64,
    intervals: u64,
    /// Longest wait between two decoded pictures (a visible freeze).
    max_interval_s: f64,
    /// Waits of 100 ms or more (a visible stutter at 30 fps).
    slow_intervals: u64,
}

/// Counters shared between the network task, the worker and the UI.
#[derive(Default)]
pub struct VideoStats {
    pub decoded: AtomicU64,
    pub decode_errors: AtomicU64,
    pub dropped: AtomicU32,
    pub last_seq: AtomicU32,
    pub queued: AtomicU32,
    pub keyframe_requests: AtomicU64,
    awaiting_keyframe: AtomicBool,
    timing: Mutex<Timing>,
    /// Decoded size (w, h), 0 before the first frame.
    pub width: AtomicU32,
    pub height: AtomicU32,
}

impl VideoStats {
    /// (fps over the whole run, mean interval between decoded frames in ms).
    pub fn rates(&self) -> (f64, f64) {
        let t = self.timing.lock().unwrap();
        let mean_ms = if t.intervals > 0 { t.interval_sum_s / t.intervals as f64 * 1000.0 } else { 0.0 };
        let fps = match (t.first, t.last) {
            (Some(a), Some(b)) if t.intervals > 0 && b > a => t.intervals as f64 / (b - a).as_secs_f64(),
            _ => 0.0,
        };
        (fps, mean_ms)
    }

    /// How many intervals between decoded pictures were 100 ms or longer.
    pub fn slow_frame_gaps(&self) -> u64 {
        self.timing.lock().unwrap().slow_intervals
    }

    /// Longest interval between two decoded pictures so far, in ms,
    /// including the current wait since the last one.
    pub fn max_frame_gap_ms(&self) -> f64 {
        let t = self.timing.lock().unwrap();
        let current = t.last.map_or(0.0, |l| l.elapsed().as_secs_f64());
        t.max_interval_s.max(current) * 1000.0
    }
}

type Callback = Box<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct VideoDecoder {
    tx: SyncSender<(FrameHeader, Vec<u8>)>,
    pub stats: Arc<VideoStats>,
    /// Latest decoded picture; the UI `take`s it.
    pub latest: Arc<Mutex<Option<DecodedFrame>>>,
    on_need_keyframe: Arc<Callback>,
}

impl VideoDecoder {
    /// Spawn the worker. `on_frame` runs after each decoded picture (e.g.
    /// `ctx.request_repaint()`); `on_need_keyframe` should send
    /// `Control::RequestKeyframe` (it may be called often; rate-limit it).
    /// `make_images = false` skips RGBA conversion (headless mode).
    pub fn spawn(make_images: bool, on_frame: Callback, on_need_keyframe: Callback) -> Self {
        let (tx, rx) = sync_channel::<(FrameHeader, Vec<u8>)>(QUEUE_DEPTH);
        let stats = Arc::new(VideoStats::default());
        let latest = Arc::new(Mutex::new(None));
        let on_need_keyframe: Arc<Callback> = Arc::new(on_need_keyframe);
        stats.awaiting_keyframe.store(true, Ordering::Relaxed);

        let (st, lt, kf) = (stats.clone(), latest.clone(), on_need_keyframe.clone());
        std::thread::Builder::new()
            .name("mydesk-decode".into())
            .spawn(move || {
                // No flush after each frame: flushing mid-stream breaks the
                // decoder's reordering when a phone sends B-frames (some
                // vendor encoders do, whatever we ask), which failed every
                // ~20 frames with "Native:16384". Baseline streams (what the
                // phone asks for) are output at once either way.
                let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
                let mut decoder = match Decoder::with_api_config(OpenH264API::from_source(), config) {
                    Ok(d) => d,
                    Err(e) => {
                        tracing::error!("openh264 decoder init failed: {e}");
                        return;
                    }
                };
                let mut rgba = Vec::new();
                // After a decode error: skip predicted frames until a keyframe.
                let mut skip_until_key = false;
                // Ends when every sender (network side) is dropped.
                while let Ok((header, data)) = rx.recv() {
                    let behind = st.queued.fetch_sub(1, Ordering::Relaxed) > 1;
                    if skip_until_key && !header.is_keyframe() {
                        st.dropped.fetch_add(1, Ordering::Relaxed);
                        kf();
                        continue;
                    }
                    match decoder.decode(&data) {
                        Ok(Some(yuv)) => {
                            skip_until_key = false;
                            let (w, h) = yuv.dimensions();
                            st.width.store(w as u32, Ordering::Relaxed);
                            st.height.store(h as u32, Ordering::Relaxed);
                            // A newer frame is already waiting: don't spend time
                            // converting a picture nobody will see.
                            if make_images && !behind {
                                rgba.resize(w * h * 4, 0);
                                yuv.write_rgba8(&mut rgba);
                                let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                                *lt.lock().unwrap() = Some(DecodedFrame { seq: header.seq, image });
                            }
                            st.decoded.fetch_add(1, Ordering::Relaxed);
                            st.last_seq.store(header.seq, Ordering::Relaxed);
                            let now = Instant::now();
                            let mut t = st.timing.lock().unwrap();
                            if let Some(prev) = t.last {
                                let dt = (now - prev).as_secs_f64();
                                t.interval_sum_s += dt;
                                t.intervals += 1;
                                t.max_interval_s = t.max_interval_s.max(dt);
                                if dt >= 0.1 {
                                    t.slow_intervals += 1;
                                }
                            } else {
                                t.first = Some(now);
                            }
                            t.last = Some(now);
                            drop(t);
                            on_frame();
                        }
                        Ok(None) => {
                            // SPS/PPS only, or decoder needs more data.
                            st.last_seq.store(header.seq, Ordering::Relaxed);
                        }
                        Err(e) => {
                            tracing::warn!("decode error on frame {}: {e}", header.seq);
                            st.decode_errors.fetch_add(1, Ordering::Relaxed);
                            skip_until_key = true;
                            st.awaiting_keyframe.store(true, Ordering::Relaxed);
                            st.keyframe_requests.fetch_add(1, Ordering::Relaxed);
                            kf();
                        }
                    }
                }
                tracing::debug!("decoder thread exiting");
            })
            .expect("spawn decoder thread");

        Self { tx, stats, latest, on_need_keyframe }
    }

    /// Queue an access unit for decoding. Never blocks.
    pub fn push(&self, header: FrameHeader, data: Vec<u8>) {
        let st = &self.stats;
        if st.awaiting_keyframe.load(Ordering::Relaxed) {
            if !header.is_keyframe() {
                st.dropped.fetch_add(1, Ordering::Relaxed);
                // Frames are flowing but useless: ask (again) for a keyframe.
                // Before the first frame ever decoded, the stream is just starting.
                if st.decoded.load(Ordering::Relaxed) > 0 || st.decode_errors.load(Ordering::Relaxed) > 0 {
                    (self.on_need_keyframe)();
                }
                return;
            }
            st.awaiting_keyframe.store(false, Ordering::Relaxed);
        }
        st.queued.fetch_add(1, Ordering::Relaxed);
        match self.tx.try_send((header, data)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                st.queued.fetch_sub(1, Ordering::Relaxed);
                st.dropped.fetch_add(1, Ordering::Relaxed);
                st.awaiting_keyframe.store(true, Ordering::Relaxed);
                st.keyframe_requests.fetch_add(1, Ordering::Relaxed);
                (self.on_need_keyframe)();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mydesk_core::proto::frame_flags;
    use openh264::encoder::Encoder;
    use openh264::formats::YUVBuffer;

    #[test]
    fn decodes_encoded_frames_and_skips_until_keyframe() {
        let (w, h) = (64usize, 48usize);
        let mut enc = Encoder::new().unwrap();
        let mut frames = Vec::new();
        for i in 0..10u8 {
            let mut buf = vec![0u8; w * h * 3 / 2];
            for (j, px) in buf.iter_mut().enumerate().take(w * h) {
                *px = (j as u8).wrapping_add(i * 9);
            }
            for px in &mut buf[w * h..] {
                *px = 128;
            }
            let yuv = YUVBuffer::from_vec(buf, w, h);
            frames.push(enc.encode(&yuv).unwrap().to_vec());
        }
        let kf = Arc::new(AtomicU64::new(0));
        let kf2 = kf.clone();
        let dec = VideoDecoder::spawn(true, Box::new(|| {}), Box::new(move || {
            kf2.fetch_add(1, Ordering::Relaxed);
        }));
        let hdr = |seq: u32, key: bool| FrameHeader {
            seq,
            pts_us: 0,
            flags: if key { frame_flags::KEYFRAME } else { 0 },
            width: w as u16,
            height: h as u16,
            len: 0,
        };
        // A P-frame before any keyframe is skipped.
        dec.push(hdr(0, false), frames[1].clone());
        assert_eq!(dec.stats.dropped.load(Ordering::Relaxed), 1);
        for (i, f) in frames.iter().enumerate() {
            dec.push(hdr(i as u32 + 1, i == 0), f.clone());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let t0 = Instant::now();
        while dec.stats.decoded.load(Ordering::Relaxed) < 10 && t0.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(dec.stats.decoded.load(Ordering::Relaxed), 10);
        let f = dec.latest.lock().unwrap().take().unwrap();
        assert_eq!(f.image.size, [w, h]);
        assert_eq!(kf.load(Ordering::Relaxed), 0);
    }

    /// Splits an Annex B stream into access units at each AUD (NAL type 9).
    fn access_units(data: &[u8]) -> Vec<(bool, Vec<u8>)> {
        let mut starts = Vec::new();
        let mut i = 0;
        while i + 3 < data.len() {
            if data[i..i + 3] == [0, 0, 1] {
                starts.push(i);
                i += 3;
            } else {
                i += 1;
            }
        }
        let mut aus: Vec<(bool, Vec<u8>)> = Vec::new();
        for (k, &s) in starts.iter().enumerate() {
            let end = starts.get(k + 1).copied().unwrap_or(data.len());
            let nal_type = data[s + 3] & 0x1f;
            if nal_type == 9 || aus.is_empty() {
                aus.push((false, Vec::new()));
            }
            let au = aus.last_mut().unwrap();
            au.0 |= nal_type == 5;
            au.1.extend_from_slice(&[0]);
            au.1.extend_from_slice(&data[s..end]);
        }
        aus
    }

    /// Some phone encoders send B-frames even when asked for none (seen on a
    /// MediaTek Redmi 14C): every frame must still decode, with no errors.
    #[test]
    fn decodes_streams_with_b_frames() {
        let stream = include_bytes!("../tests/data/bframes.h264");
        let aus = access_units(stream);
        assert_eq!(aus.len(), 30);
        let dec = VideoDecoder::spawn(false, Box::new(|| {}), Box::new(|| {}));
        for (seq, (key, au)) in aus.into_iter().enumerate() {
            let header = FrameHeader {
                seq: seq as u32,
                pts_us: 0,
                flags: if key { frame_flags::KEYFRAME } else { 0 },
                width: 160,
                height: 96,
                len: au.len() as u32,
            };
            dec.push(header, au);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let t0 = Instant::now();
        while dec.stats.decoded.load(Ordering::Relaxed) < 28 && t0.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(dec.stats.decode_errors.load(Ordering::Relaxed), 0);
        // Reordering holds back at most the last couple of pictures.
        assert!(dec.stats.decoded.load(Ordering::Relaxed) >= 28);
    }
}
