//! JNI bridge for the Android app (`libmydesk_android.so`). Owned by the Android agent.
//!
//! Kotlin side: `app.mydesk.core.NativeBridge` (an `object` with `@JvmStatic
//! external fun`s, so every export takes a `JClass`). Handles are opaque
//! `Long`s that index a registry, so a stale or destroyed handle is an error,
//! never a dangling pointer.
//!
//! Panics never cross the JNI boundary: every export runs inside
//! `EnvUnowned::with_env` (which wraps `catch_unwind`), and errors or panics are
//! turned into `Error` events on the handle's queue. Only `init` reports
//! failure by throwing a `RuntimeException`, because there is no handle yet.

pub mod bridge;
pub mod events;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JByteArray, JByteBuffer, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::{Env, EnvUnowned, Outcome};

use bridge::Bridge;
use events::{bye_reason_from_code, panic_message, Event};

fn registry() -> &'static Mutex<HashMap<i64, Arc<Bridge>>> {
    static R: OnceLock<Mutex<HashMap<i64, Arc<Bridge>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

fn get(handle: jlong) -> Option<Arc<Bridge>> {
    registry().lock().unwrap_or_else(|p| p.into_inner()).get(&handle).cloned()
}

/// Error type for the exports: JNI errors (from `with_env`) or our own.
#[derive(Debug)]
struct BridgeError(String);

impl From<jni::errors::Error> for BridgeError {
    fn from(e: jni::errors::Error) -> Self {
        BridgeError(format!("JNI: {e}"))
    }
}

impl From<anyhow::Error> for BridgeError {
    fn from(e: anyhow::Error) -> Self {
        BridgeError(format!("{e:#}"))
    }
}

type BResult<T> = Result<T, BridgeError>;

fn jstr(env: &Env<'_>, s: &JString<'_>) -> BResult<String> {
    if s.is_null() {
        return Err(BridgeError("null string argument".into()));
    }
    Ok(s.try_to_string(env)?)
}

/// Resolve an export's outcome: on error or panic, post an `Error` event to the
/// handle (if it still exists) and return `T::default()`.
fn finish<T: Default>(handle: jlong, what: &str, outcome: Outcome<T, BridgeError>) -> T {
    let msg = match outcome {
        Outcome::Ok(v) => return v,
        Outcome::Err(BridgeError(m)) => format!("{what}: {m}"),
        Outcome::Panic(p) => format!("{what} panicked: {}", panic_message(&*p)),
    };
    // Even the reporting path must not panic across the boundary.
    let _ = std::panic::catch_unwind(|| {
        if let Some(b) = get(handle) {
            b.emit(Event::Error { msg });
        }
    });
    T::default()
}

/// Run `f` with the bridge for `handle`, mapping failures to Error events.
macro_rules! with_bridge {
    ($env:ident, $handle:expr, $what:literal, |$e:ident, $b:ident| $body:expr) => {{
        let handle = $handle;
        let outcome = $env
            .with_env(|$e: &mut Env<'_>| -> BResult<_> {
                #[allow(unused_variables)]
                let $e = $e;
                let $b = get(handle).ok_or_else(|| BridgeError("invalid handle".into()))?;
                $body
            })
            .into_outcome();
        finish(handle, $what, outcome)
    }};
}

// ---- lifecycle ---------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_init<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    files_dir: JString<'caller>,
    device_name: JString<'caller>,
    color: jint,
) -> jlong {
    env.with_env(|env: &mut Env<'_>| -> jni::errors::Result<jlong> {
        let dir = files_dir.try_to_string(env)?;
        let name = device_name.try_to_string(env)?;
        match Bridge::new(&dir, &name, color_arg(color)) {
            Ok(b) => {
                let h = NEXT_HANDLE.fetch_add(1, Ordering::SeqCst);
                registry().lock().unwrap_or_else(|p| p.into_inner()).insert(h, b);
                Ok(h)
            }
            // Panics from the core are caught by with_env and thrown as
            // RuntimeException as well.
            Err(e) => Err(jni::errors::Error::ParseFailed(format!("MyDesk core init failed: {e:#}"))),
        }
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// A Kotlin `Int` colour slot as `u8` (negative values become 0; the bridge wraps the rest).
fn color_arg(color: jint) -> u8 {
    (color.max(0) % i32::from(mydesk_core::proto::COLOR_SLOTS)) as u8
}

/// This device's colour slot (0..=5), announced in `Hello.color` from the next connection.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_setColor<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    color: jint,
) {
    with_bridge!(env, handle, "setColor", |e, b| {
        b.set_color(color_arg(color));
        Ok(())
    })
}

/// The name announced to peers in `Hello`, from the next connection.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_setDeviceName<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    name: JString<'caller>,
) {
    with_bridge!(env, handle, "Rename", |e, b| {
        let name = jstr(e, &name)?;
        Ok(b.set_device_name(&name)?)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_destroy<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) {
    let outcome = env
        .with_env(|_env: &mut Env<'_>| -> BResult<()> {
            let b = registry().lock().unwrap_or_else(|p| p.into_inner()).remove(&handle);
            if let Some(b) = b {
                b.stop(mydesk_core::proto::ByeReason::UserStop, false);
                b.events.wake();
            }
            Ok(())
        })
        .into_outcome();
    finish(handle, "destroy", outcome)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_fingerprint<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> jstring {
    with_bridge!(env, handle, "fingerprint", |e, b| {
        let fp = b.fingerprint();
        Ok(e.new_string(fp)?.into_raw())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_pollEvent<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    timeout_ms: jint,
) -> jstring {
    with_bridge!(env, handle, "pollEvent", |e, b| {
        let timeout = Duration::from_millis(timeout_ms.max(0) as u64);
        match b.events.pop(timeout) {
            Some(ev) => Ok(e.new_string(ev.to_json())?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        }
    })
}

// ---- dialling ----------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_dialUri<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    uri: JString<'caller>,
) {
    with_bridge!(env, handle, "Pairing", |e, b| {
        let uri = jstr(e, &uri)?;
        Ok(b.dial_uri(uri.trim())?)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_dialKnown<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    id_base32: JString<'caller>,
) {
    with_bridge!(env, handle, "Reconnect", |e, b| {
        let id = jstr(e, &id_base32)?;
        Ok(b.dial_known(&id)?)
    })
}

/// Probe the local network for trusted PCs (blocking, up to `timeoutMs`).
/// JSON array of `{id, name, addrs}`; `[]` when none answered.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_discover<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    timeout_ms: jint,
) -> jstring {
    with_bridge!(env, handle, "discover", |e, b| {
        let json = b.discover(timeout_ms.clamp(0, 10_000) as u32);
        Ok(e.new_string(json)?.into_raw())
    })
}

// ---- session -----------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_sendDecision<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    accepted: jboolean,
    allow_control: jboolean,
) {
    with_bridge!(env, handle, "sendDecision", |e, b| Ok(b.send_decision(accepted, allow_control)?))
}

/// Accept the last request, or change what is shared mid-session:
/// `screen` false = files only (no video, no input); otherwise view only, or
/// control when `control` is set and the PC asked for it.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_sendGrant<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    screen: jboolean,
    control: jboolean,
) {
    with_bridge!(env, handle, "sendGrant", |e, b| Ok(b.send_grant(screen, control)?))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_sendStreamConfig<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    width: jint,
    height: jint,
    fps: jint,
    bitrate_kbps: jint,
) {
    with_bridge!(env, handle, "sendStreamConfig", |e, b| {
        let u = |v: jint| v.max(0) as u32;
        Ok(b.send_stream_config(u(width), u(height), u(fps), u(bitrate_kbps))?)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_sendFrame<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    buf: JByteBuffer<'caller>,
    offset: jint,
    len: jint,
    pts_us: jlong,
    flags: jint,
    width: jint,
    height: jint,
) {
    with_bridge!(env, handle, "sendFrame", |e, b| {
        let addr = e.get_direct_buffer_address(&buf)?;
        let cap = e.get_direct_buffer_capacity(&buf)?;
        let (off, len) = (offset.max(0) as usize, len.max(0) as usize);
        if addr.is_null() || !matches!(off.checked_add(len), Some(end) if end <= cap) {
            return Err(BridgeError(format!("bad frame buffer range {off}+{len} > {cap}")));
        }
        // Safety: the direct buffer stays valid and unmodified for the
        // duration of this call (the encoder thread owns it until it calls
        // releaseOutputBuffer after we return), and the range is checked above.
        let data = unsafe { std::slice::from_raw_parts(addr.add(off) as *const u8, len) };
        let dim = |v: jint| v.clamp(0, u16::MAX as jint) as u16;
        Ok(b.send_frame(data, pts_us.max(0) as u64, (flags & 0xff) as u8, dim(width), dim(height))?)
    })
}

/// Ends the session with `Bye`. `reason`: 0 = user stop, 1 = permission
/// revoked, 2 = screen locked.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_stop<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    reason: jint,
) {
    with_bridge!(env, handle, "stop", |e, b| {
        b.stop(bye_reason_from_code(reason), true);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_isConnected<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> jboolean {
    with_bridge!(env, handle, "isConnected", |e, b| Ok(b.is_connected()))
}

/// Round-trip time of the current session in ms, or -1 when not connected.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_rttMs<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> jint {
    let rtt: Option<u32> = with_bridge!(env, handle, "rttMs", |e, b| Ok(b.rtt_ms()));
    rtt.map(|ms| jint::try_from(ms).unwrap_or(jint::MAX)).unwrap_or(-1)
}

/// Frames queued for sending in the current session.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_framesSent<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> jlong {
    let n: u64 = with_bridge!(env, handle, "framesSent", |e, b| Ok(b.frames_sent()));
    jlong::try_from(n).unwrap_or(jlong::MAX)
}

// ---- files -------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_sendFile<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    path: JString<'caller>,
) {
    with_bridge!(env, handle, "Send file", |e, b| {
        let path = jstr(e, &path)?;
        Ok(b.send_file(&path)?)
    })
}

/// `external fun sendFileFd(handle: Long, fd: Int, name: String, size: Long)`:
/// send from a detached `ParcelFileDescriptor` (see `Bridge::send_file_fd`).
/// The descriptor is owned from the first line, so it is closed on every
/// path, even with a bad handle or a null name. `size` <= 0 = unknown.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_sendFileFd<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    fd: jint,
    name: JString<'caller>,
    size: jlong,
) {
    #[cfg(unix)]
    let file = bridge::owned_fd(fd);
    with_bridge!(env, handle, "Send file", |e, b| {
        #[cfg(unix)]
        {
            let file = file.ok_or_else(|| BridgeError(format!("invalid file descriptor {fd}")))?;
            let name = jstr(e, &name)?;
            Ok(b.send_open_file(file, &name, size)?)
        }
        #[cfg(not(unix))]
        {
            let _ = (b, &name, size);
            Err(BridgeError(format!("file descriptors are not supported on this platform (fd {fd})")))
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_acceptFile<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    id: jlong,
    dir: JString<'caller>,
) {
    with_bridge!(env, handle, "Accept file", |e, b| {
        let dir = jstr(e, &dir)?;
        Ok(b.accept_file(id as u64, &dir)?)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_rejectFile<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    id: jlong,
) {
    with_bridge!(env, handle, "Reject file", |e, b| Ok(b.reject_file(id as u64)?))
}

/// `external fun fileControl(handle: Long, id: Long, action: Int): String?`
/// (docs/FILE_QUEUE.md). `action`: 0 = pause, 1 = resume, 2 = cancel, for
/// any transfer id from the events (outgoing or incoming, any stage).
/// Returns null, or an error message for the app to show; errors are not
/// posted as `Error` events.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_fileControl<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    id: jlong,
    action: jint,
) -> jstring {
    let outcome = env
        .with_env(|e: &mut Env<'_>| -> BResult<jstring> {
            let result = match get(handle) {
                Some(b) => b.file_control(id as u64, action),
                None => Err(anyhow::anyhow!("invalid handle")),
            };
            match result {
                Ok(()) => Ok(std::ptr::null_mut()),
                Err(err) => Ok(e.new_string(format!("{err:#}"))?.into_raw()),
            }
        })
        .into_outcome();
    finish(handle, "fileControl", outcome)
}

// ---- browse (docs/BROWSE.md) -------------------------------------------------

/// Run `f` for a `String?`-returning export: null on success, else the error
/// text (not posted as an `Error` event).
fn string_result(e: &mut Env<'_>, r: anyhow::Result<()>) -> BResult<jstring> {
    match r {
        Ok(()) => Ok(std::ptr::null_mut()),
        Err(err) => Ok(e.new_string(format!("{err:#}"))?.into_raw()),
    }
}

/// `external fun browseReply(handle: Long, reqId: Long, json: String): String?`:
/// `{"items":[MediaItem...],"next":Int?,"total":Int?}`, `{"folders":[MediaFolder...]}`
/// or `{"error":"denied|permission|nofolders|notfound|failed","message":"..."}`.
/// Also reports a failed `BrowseFetch` when given its fetchId.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_browseReply<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    req_id: jlong,
    json: JString<'caller>,
) -> jstring {
    let outcome = env
        .with_env(|e: &mut Env<'_>| -> BResult<jstring> {
            let r = match (get(handle), jstr(e, &json)) {
                (Some(b), Ok(json)) => b.browse_reply(req_id as u64, &json),
                (None, _) => Err(anyhow::anyhow!("invalid handle")),
                (_, Err(BridgeError(m))) => Err(anyhow::anyhow!(m)),
            };
            string_result(e, r)
        })
        .into_outcome();
    finish(handle, "browseReply", outcome)
}

/// `external fun thumbReply(handle: Long, reqId: Long, jpeg: ByteArray?): String?`:
/// JPEG bytes, or null when no thumbnail could be made.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_thumbReply<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    req_id: jlong,
    jpeg: JByteArray<'caller>,
) -> jstring {
    let outcome = env
        .with_env(|e: &mut Env<'_>| -> BResult<jstring> {
            let bytes = if jpeg.is_null() { None } else { Some(e.convert_byte_array(&jpeg)?) };
            let r = match get(handle) {
                Some(b) => b.thumb_reply(req_id as u64, bytes),
                None => Err(anyhow::anyhow!("invalid handle")),
            };
            string_result(e, r)
        })
        .into_outcome();
    finish(handle, "thumbReply", outcome)
}

/// `external fun sendFetched(handle: Long, fetchId: Long, itemId: String, fd: Int,
/// name: String, size: Long, mime: String): String?`: like `sendFileFd` for an
/// item the PC fetched (announced with FetchStarted, auto-accepted there).
/// Owns `fd` from the first line, so it is closed on every path. Events as
/// for `sendFileFd`.
#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_sendFetched<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    fetch_id: jlong,
    item_id: JString<'caller>,
    fd: jint,
    name: JString<'caller>,
    size: jlong,
    mime: JString<'caller>,
) -> jstring {
    #[cfg(unix)]
    let file = bridge::owned_fd(fd);
    let outcome = env
        .with_env(|e: &mut Env<'_>| -> BResult<jstring> {
            let r = (|| -> anyhow::Result<()> {
                let b = get(handle).ok_or_else(|| anyhow::anyhow!("invalid handle"))?;
                let item = jstr(e, &item_id).map_err(|BridgeError(m)| anyhow::anyhow!(m))?;
                let name = jstr(e, &name).map_err(|BridgeError(m)| anyhow::anyhow!(m))?;
                // A null mime is allowed: guessed from the name.
                let mime = if mime.is_null() { String::new() } else { jstr(e, &mime).map_err(|BridgeError(m)| anyhow::anyhow!(m))? };
                #[cfg(unix)]
                {
                    let file = file.ok_or_else(|| anyhow::anyhow!("invalid file descriptor {fd}"))?;
                    b.send_fetched(fetch_id as u64, &item, file, &name, size, &mime)
                }
                #[cfg(not(unix))]
                {
                    let _ = (b, item, name, mime, size, fetch_id);
                    anyhow::bail!("file descriptors are not supported on this platform (fd {fd})")
                }
            })();
            string_result(e, r)
        })
        .into_outcome();
    finish(handle, "sendFetched", outcome)
}

// ---- trusted devices ---------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_trustedDevicesJson<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> jstring {
    with_bridge!(env, handle, "trustedDevices", |e, b| {
        let json = b.trusted_devices_json();
        Ok(e.new_string(json)?.into_raw())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mydesk_core_NativeBridge_forget<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    id_base32: JString<'caller>,
) {
    with_bridge!(env, handle, "Forget", |e, b| {
        let id = jstr(e, &id_base32)?;
        Ok(b.forget(&id)?)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn color_arg_clamps() {
        assert_eq!(super::color_arg(-1), 0);
        assert_eq!(super::color_arg(0), 0);
        assert_eq!(super::color_arg(5), 5);
        assert_eq!(super::color_arg(7), 1);
        assert_eq!(super::color_arg(i32::MAX), (i32::MAX % 6) as u8);
    }
}
