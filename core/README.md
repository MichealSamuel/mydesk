# mydesk-core

Shared core for every MyDesk app: device identity, QR pairing, trust store,
wire protocol and the QUIC transport. Roles and session flow are in
`../CONTRACT.md`.

```
CARGO_TARGET_DIR=target-core cargo test -p mydesk-core
```

## Identity

- Each device has one long-term **Ed25519** key (ring, PKCS#8). The prototype
  stores it in a file written with mode 0600 (`Identity::load_or_create`).
- **Device ID** = SHA-256 of the raw 32-byte public key. It is shown as a
  fingerprint (`4F2A-91C3-0B7E-55D1`, the first 8 bytes) and written as
  lowercase base32 (52 characters) in QR codes and the trust file.
- The TLS certificate is self-signed (rcgen) with the **same key**, so the TLS
  identity is the device identity.

## Pairing (QR)

The listener (Phase 0: the PC) shows
`mydesk://p?v=1&id=<base32 id>&a=<ip:port>,<[v6]:port>&s=<base64url 16-byte secret>&n=<name>[&wifi=<ssid>:<psk>]`
(name and Wi-Fi fields percent-encoded).

1. The joiner (phone) dials one of the addresses. All addresses are tried in
   parallel and the first handshake to finish wins; the other attempts are
   dropped. The listener lists its addresses best first
   (`pairing::local_addresses`): Wi-Fi, then Ethernet, then VPNs; virtual
   adapters (VirtualBox host-only 192.168.56.0/24, Hyper-V, WSL, Docker,
   VMware, link-local) are left out unless nothing else exists. Interfaces
   are classified by name (`pairing::rank_interface`) and well-known subnets. The joiner **pins** the
   listener's key: the TLS handshake fails unless SHA-256 of the server
   certificate key equals `id`.
2. The joiner sends `PairProof { mac }` with
   `mac = HMAC-SHA256(secret, "mydesk-pair-v1" || exporter || joiner_id || listener_id)`,
   where `exporter` is 32 bytes of TLS exporter output (label
   `EXPORTER-mydesk-pair-v1`, empty context). This binds the secret to this
   TLS connection and both keys, so a relayed or replayed proof fails.
3. The listener checks the MAC in constant time and answers `PairResult`.
   The offer is **burned on the first attempt**, whether it succeeds or fails.
   A wrong secret gets `PairResult { accepted: false }` and the connection is
   closed.
4. `Hello` both ways. Each side adds the other to its trust store (name from
   `Hello`) and saves it.

Reconnects (`Dial::Known`) pin the stored ID and need no secret. The listener
accepts a connection only if the client key is in its trust store, or if the
client sends a valid `PairProof` for the current offer **within 10 s** of the
handshake.

## Discovery (finding a paired PC whose IP changed)

`core/src/discovery.rs`, UDP port **47101** (`DISCOVERY_PORT`), next to QUIC
on 47100. A phone hotspot hands out a new subnet every day, so the address a
phone stored yesterday is often wrong; discovery finds the PC again with no QR.

```
probe (38 B): "MDdy" | ver 1 | kind 1 | nonce[16] | HMAC-SHA256(phone_id, "mydesk-discovery-v1 probe" || nonce)[..16]
reply (40 B): "MDdy" | ver 1 | kind 2 | nonce[16] | quic_port u16 BE |
              HMAC-SHA256(pc_id, "mydesk-discovery-v1 reply" || nonce || phone_id || quic_port)[..16]
```

- The phone (`discover`) sends the probe to the directed broadcast address of
  every IPv4 interface (address | !netmask; on the phone's own hotspot this is
  what reaches the PC, the hotspot is not the default route) and to
  255.255.255.255, at 0, 0.4 and 0.9 s, and listens for unicast replies
  (default 1.5 s). Mobile-data interfaces (`rmnet*`, `ccmni*`, `v4-*`) are
  skipped. Before a Connect, the Android bridge also sends one unicast probe
  to every host of small Wi-Fi/Ethernet subnets (up to /23) in round two if
  the PC has not answered yet, in case a network drops broadcasts.
- The PC (`Responder`, bound to `0.0.0.0:47101` with SO_REUSEADDR so a test
  PC and the real one can share the port) answers only probes whose tag
  matches a device in its trust store, by unicast to the probe's source, with
  its QUIC port (also a random fallback port). The phone dials the reply's
  source IP on that port with `Dial::Known`.
- **Privacy:** no name, id or fingerprint is on the wire; nonces are fresh
  per search, so packets are unlinkable to anyone who doesn't know the ids. A
  stranger's probe gets no reply. Only a device knowing both ids can check a
  reply, and a reply is bound to the nonce (an old reply replayed never
  matches). The ids are not secret keys: the PC's id is in the certificate
  it shows anyone opening a TLS handshake, and the phone's goes to PCs that
  pass pinning; someone who knows a paired phone's id can make its PC answer.
  That is fine for an address hint: **the pinned QUIC handshake remains the
  only authentication**, and a forged reply can only make the phone try a
  wrong address.
- **Limits:** per source address 4 replies/s (burst 8); copies of one probe
  within 300 ms (the same round via several broadcast addresses) get one
  reply; 100 probes/s checked overall; at most 256 sources remembered.
- **Android:** sending broadcast needs only SO_BROADCAST (`set_broadcast`),
  no permission beyond INTERNET; receiving the unicast reply needs no
  `WifiManager.MulticastLock` (that lock is only for receiving broadcast or
  multicast frames as a Wi-Fi client). On Android 17 with targetSdk 37+ it
  needs ACCESS_LOCAL_NETWORK like the rest of MyDesk. Not yet measured on a
  real hotspot (`ap0` / `swlan0`), hence the unicast sweep at Connect.
- **Tests:** `mydesk --headless --discovery-bind 127.0.0.1:0` prints
  `DISCOVERY <addr>`; `mydesk-fakehost --discover <addr|broadcast>` finds a
  paired PC without a URI (`tools/e2e.sh` phase `discover`;
  `DISCOVER_BROADCAST=1` adds a real broadcast phase).

## Transport

- QUIC (quinn) with rustls on the ring provider. **TLS 1.3 only**, ALPN
  `mydesk/0`, **mutual TLS**, no CA and no hostname checks. Session
  resumption is disabled so every connection checks the keys again.
- Custom verifiers parse the certificate (strict DER), require an Ed25519 key
  and a valid self-signature, and verify the TLS 1.3 `CertificateVerify`
  signature with the ring provider's algorithms. Only `ed25519` is offered.
- Keepalive 5 s, idle timeout 30 s, datagrams on.
- **Flow control** (tuned for LAN speeds): 16 MB per stream, 48 MB per
  connection, 64 MB send buffer. quinn's 1.25 MB default capped one stream
  at 1.25 MB per round trip. The send buffer stays well above the stream
  window, so file data can never fill it and block `send_frame`.
- **Send priorities** (`SendStream::set_priority`, higher goes first, default
  0): control 3, input 2, video frames 1, thumbnails 0, file data -1. Buffered data of a
  higher priority is always sent before lower priorities, so files only use
  what control, input and video leave.
- **File pacing:** priorities can't help once file data sits in a bloated
  Wi-Fi queue (a phone hotspot can buffer a second of traffic), so file
  senders share a rate that follows the queueing delay seen in the RTT
  (LEDBAT-like "scavenger" traffic): it starts at 1 MB/s, grows while the
  RTT stays within 12 ms of its minimum, and backs off when it rises 25 ms
  above it. Without this the larger windows let a transfer fill the queue
  and freeze video for over a second (`tools/bigfile.sh`).

| Channel | Carries |
| --- | --- |
| Bidirectional stream (opened by the joiner) | `Control` messages: u32-LE length + postcard |
| Uni stream, tag `0x01` | One video frame: 24-byte `FrameHeader` + payload |
| Uni stream, tag `0x02` | Reliable input: length-prefixed postcard `(u32 seq, Input)`, one stream per session so events stay ordered |
| Uni stream, tag `0x03` | File data: u64-LE file id, then the bytes |
| Uni stream, tag `0x04` | A thumbnail (protocol 5): u64-LE browse request id, then the JPEG (at most 1 MiB) |
| Datagram | `(u32 seq, Input::Pointer)` moves, postcard |

- **Frames:** the receiver returns frames in sequence order. It waits for a
  frame whose payload is still arriving (up to 1 s) and for a gap with no
  header yet (1.5 × RTT + 10 ms, between 30 and 120 ms, so a QUIC
  retransmission can land). A keyframe is returned at once: what comes before
  it is obsolete. It drops frames older than the last one delivered, and
  stops their streams early. When it falls behind (the oldest buffered frame is
  more than 200 ms old), it skips to the newest buffered keyframe. A keyframe
  more than 1000 below the expected sequence number counts as a sender restart.
- **Loss recovery:** after any discontinuity (a missing, late or skipped frame,
  the stream start, or a sender restart) `recv_frame` returns no predicted
  frame until a keyframe, because a decoder fed frames with missing references
  shows a stale or corrupt picture, often without an error. Predicted frames
  are held up to 200 ms (a late keyframe numbered before them is still used),
  then dropped. While they keep arriving and no keyframe is buffered or in
  flight, the session sends `RequestKeyframe` itself, every 300 ms until one
  is delivered (a new loss after that may ask again after 100 ms). `Session::request_keyframe` (for decode errors)
  shares that limit. `Session::frame_stats` counts frames delivered and lost
  and keyframe requests.
- **Input:** pointer moves with unchanged buttons go as datagrams. Presses,
  releases and all other events go on the reliable stream. The receiver
  coalesces queued moves (latest wins) and uses `seq` to drop stale moves. A
  late reliable press is delivered, and then the newest position is restored.
- **Files:** `FileOffer`, then `FileAccept` or `FileReject`, then data on a
  `0x03` stream. The sender sends `FileDone` and the receiver confirms with
  `FileDone { ok }` after checking the size. `send_file` returns after that
  confirmation. `send_file_from(std::fs::File, name, size, progress)` sends an
  already open file (Android: a content-URI descriptor, no copy first);
  `send_file(path)` wraps it. The sender waits for the accept with no time
  limit (a person decides). The receiver sanitises the name: it strips path components,
  leading dots, and control and Windows-reserved characters, and prefixes
  reserved names (`CON`, `NUL`…). It never overwrites a file; it appends
  ` (1)`, ` (2)`… instead. Partial files are deleted on failure. File IDs are
  random u64s.
- **File queue, pause, cancel** (`docs/FILE_QUEUE.md`): all offers go out at
  once, but each side sends data for **one accepted file at a time**, in the
  order the files were offered (a session-wide turn; the next file starts
  when the current one has been delivered, fails, is cancelled or is
  paused). `Session::file_control(id, Pause | Resume | Cancel)` works from
  either side, for outgoing and incoming ids, at any stage (offered, queued,
  sending); it sends `Control::FileControl` (protocol 3, appended after
  `Bye`) and the peer applies the same state. A paused file gives up its
  turn and keeps its data stream open; resumed, it rejoins the back of the
  queue and continues where it stopped. A cancel resets (sender) or stops
  (receiver) the stream with code 4, so the other side reports it as
  cancelled even before the control message lands; the partial file is
  deleted, and the calls fail with `transport::Cancelled { by_peer }` (find
  it with `transport::cancelled(&err)`), which UIs show as "Cancelled", not
  as an error. With a peer older than protocol 3, pause is refused and a
  cancel falls back to `FileReject` / `FileDone { ok: false }` / stream reset.
- **Status:** `send_file_with_id(id, …, report)` (id from
  `Session::new_file_id()`, so the UI knows it before the offer) and
  `accept_file_with(offer, dir, report)` report `FileUpdate { status, bytes }`
  on every change: `Waiting` (offered), `Queued`, `Active` (at least every
  100 ms) and `Paused { by_peer }`. The receiver shows `Queued` until the
  sender's turn comes and its data arrives. The old `progress(u64)`
  callbacks get the bytes while active; `progress(0)` marks the start of the
  data. When the peer pauses or cancels an offer nobody has accepted yet,
  `recv_control` also returns its `FileControl`, so apps can update the offer.
- **Timeouts:** a file that makes no progress for 60 s *while sending* fails
  with a "transfer stalled" error on either side (the sender can't write, or
  the receiver gets no bytes) instead of hanging. Waiting for the accept,
  waiting for the turn (queued) and paused files have no time limit while
  the session lives; closing the session ends them at once. A dead peer is
  caught sooner by the idle timeout.
- **Share modes** (`docs/SESSION_MODES.md`, protocol 4): the host's
  `SessionDecision.granted` is `Control`, `ViewOnly` or `FilesOnly`
  (appended to `Role`: no video, no input; files work as always). The host
  sends `SessionDecision` again whenever it changes what it shares (stops
  control, stops or restarts its screen); a restarted screen then sends a new
  `StreamConfig` and starts with a keyframe, its frame sequence numbers
  continuing, so the receiver delivers it at once (the core keeps no mode
  state; a long pause between frames is fine). `FilesOnly` is only sent to
  peers announcing protocol 4 (`Session::peer_knows_share_modes`); an older
  controller gets `ViewOnly` and simply no video.
- **Browse** (`docs/BROWSE.md`, protocol 5, `core/src/browse.rs`): the
  controller lists the host's photos, videos, music and shared folders and
  fetches items. `Control::Browse` (appended after `FileControl`) carries
  `List` / `Folders` / `Thumb` / `Fetch` requests and `Items` /
  `FolderList` / `Error` / `FetchStarted` answers, matched by the asker's
  `req` / `fetch` ids. Asker: `browse_folders`, `browse_list` (pages, at most
  `MAX_PAGE` = 500), `browse_thumb` (a `0x04` stream, or an `Error`) wait up
  to 90 s (the phone asks its user first) / 30 s for a thumbnail, and fail
  with `BrowseFailure` (`Refused { code, message }`, `TimedOut`,
  `Unsupported`, `Closed`); `browse_fetch(ids)` returns a `FetchHandle`
  (`Started { item, file }` / `Failed` events). Each fetched item is a normal
  `FileOffer` through the one-at-a-time queue, announced first by
  `FetchStarted { fetch, id, file }` on the same ordered control stream;
  `fetched_offer(&offer)` recognises it (only items this side asked for,
  each once), so the app may accept it without asking. Host:
  `recv_browse()` yields `BrowseRequest`s, answered with `browse_items`,
  `browse_folders_reply`, `browse_error`, `send_thumb(req, Some(jpeg) | None)`
  and `send_fetched(fetch, item, id, file, name, size, mime, report)`. The
  core answers `Denied` itself until this side has sent `SessionDecision {
  accepted: true }` (and after a decline), and while
  `set_files_allowed(false)`; more than 512 unanswered requests get
  `Failed`. Thumbnails go at priority 0 (below frames, above files) and share
  the file pacer while video is live, so a burst never delays control or
  input. Nothing browse-related is ever sent to a peer below protocol 5
  (`peer_can_browse`): it would fail to decode `Control::Browse` and drop
  the connection.
- **Bye:** `close()` sends `Bye`, waits up to 0.5 s for the peer to close,
  then closes. When the peer receives `Bye`, `recv_control` returns it and the
  connection closes. Dropping the last `Session` clone also closes the
  connection.

## Security model (Phase 0)

- **Confidentiality and integrity:** always TLS 1.3 over QUIC. There is no
  plaintext mode.
- **Authentication:** pinned Ed25519 keys only. The first contact is
  authenticated by the out-of-band QR code (key + 128-bit one-time secret).
  Someone who can read the QR can pair while that offer is live. That is the
  trust model: whoever sees the screen can pair. Each offer allows a single
  attempt.
- **Authorisation of sessions** (Accept prompt, view versus control) is the
  apps' job through `SessionRequest` and `SessionDecision`. The core only
  guarantees who the peer is.
- A trusted peer is still treated as potentially buggy. Message sizes are
  capped (1 MiB control and input, 32 MiB per frame), queues are bounded, and
  unsolicited file streams are refused.

## Not done yet / known gaps

- **Typed-code pairing (PAKE)** for devices without a camera (Phase 1). Only
  the QR path exists.
- **OS keystore:** the private key is a 0600 PKCS#8 file. It should move to
  Android Keystore, macOS Keychain, Windows DPAPI/CNG, or Secret Service.
  Ed25519 support in those keystores varies, so this may need wrapping keys.
- **Unaudited:** the custom rustls verifiers, the hand-written certificate DER
  parser, the pairing protocol, and the file-name sanitiser have only been
  unit tested, not reviewed externally or fuzzed. Do not rely on them beyond
  the prototype until they have been audited.
- Trust-store removal does not drop live sessions. The trust file is plain
  JSON, without integrity protection against local tampering.
- No rate limiting of connection attempts (discovery replies are limited). Wi-Fi credentials in the offer
  are parsed but not used yet (Phase 2). No 0-RTT, no connection migration
  tuning, no bitrate feedback in the core (`ReceiverReport` is for the apps;
  the Android encoder adapts its bitrate to keyframe requests and its own
  send-queue overflows).
- `local_addresses` lists IPv4 and global or ULA IPv6 addresses. A listener
  bound to `0.0.0.0` can only be reached on the IPv4 ones. Bind `[::]` for
  dual-stack where the OS allows it.
