package app.mydesk.update

import android.app.Activity
import android.app.PendingIntent
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import androidx.core.content.IntentCompat
import androidx.core.content.pm.PackageInfoCompat
import app.mydesk.BuildConfig
import app.mydesk.core.Connection
import app.mydesk.core.MyDeskCore
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/** The newest GitHub release, when it is newer than this app. [notes]: the first lines of its body. */
data class Release(
    val build: Int,
    val notes: String,
    val pageUrl: String,
    val apkUrl: String,
    val apkSize: Long,
)

sealed interface UpdatePhase {
    data object Idle : UpdatePhase

    /** [total] is 0 when the size is unknown. */
    data class Downloading(val done: Long, val total: Long) : UpdatePhase

    /** Downloaded; waiting for the user to allow "Install unknown apps" for MyDesk. */
    data object NeedsPermission : UpdatePhase

    /** Handing the APK to Android, then its confirmation screen. */
    data object Installing : UpdatePhase
}

/** The manual check's answer, for Settings. [problem]: shown as a caution. */
data class UpdateNote(val text: String, val problem: Boolean)

data class UpdateState(
    /** MYDESK_BUILD this app was built with (0 = local build). */
    val ownBuild: Int,
    /** False for local builds (no build number or repo): they never check. */
    val canCheck: Boolean,
    val available: Release?,
    val checking: Boolean,
    /** Wall clock of the last answer from GitHub, 0 = never. */
    val lastCheckedMs: Long,
    val note: UpdateNote?,
    val phase: UpdatePhase,
    /** "Later" was tapped for this build in the last day: Home hides the card (Settings still shows it). */
    val snoozed: Boolean,
)

enum class UpdateAction { Check, Update, Later, Cancel, AllowInstalls }

/**
 * In-app updates from GitHub Releases (docs/UPDATES.md). The only thing in
 * MyDesk that goes online: GET releases/latest, then the MyDesk.apk asset,
 * installed with the PackageInstaller session API (Android shows its own
 * confirmation). State changes happen on the main thread; network and file
 * work on one background thread at a time.
 */
object Updater {
    private const val TAG = "MyDeskUpdate"
    private const val PREFS = "updates"
    private const val KEY_LAST_CHECK = "last_check"
    private const val KEY_REL_BUILD = "rel_build"
    private const val KEY_REL_NOTES = "rel_notes"
    private const val KEY_REL_PAGE = "rel_page"
    private const val KEY_REL_APK = "rel_apk"
    private const val KEY_REL_SIZE = "rel_size"
    private const val KEY_LATER_BUILD = "later_build"
    private const val KEY_LATER_AT = "later_at"
    private const val KEY_LAST_VERSION = "last_version_code"
    private const val KEY_AWAIT_INSTALLS = "await_installs"

    private const val CHECK_EVERY_MS = 12 * 60 * 60 * 1000L
    private const val SNOOZE_MS = 24 * 60 * 60 * 1000L

    /** A failed automatic attempt (online but GitHub unreachable) waits this long before the next. */
    private const val RETRY_AFTER_FAIL_MS = 10 * 60 * 1000L
    private const val APK_ASSET = "MyDesk.apk"
    private const val NOTES_LINES = 6
    private const val ACTION_INSTALL_STATUS = "app.mydesk.update.INSTALL_STATUS"

    val ownBuild: Int = BuildConfig.MYDESK_BUILD
    private val repo: String = BuildConfig.GITHUB_REPOSITORY
    private val canCheck: Boolean = ownBuild > 0 && repo.contains('/')

    private val main = Handler(Looper.getMainLooper())
    private var prefs: SharedPreferences? = null
    private lateinit var app: Context

    private val _state = MutableStateFlow(
        UpdateState(ownBuild, canCheck, null, false, 0L, null, UpdatePhase.Idle, false),
    )
    val state: StateFlow<UpdateState> = _state

    /** Main thread only. */
    private var busy = false
    private var lastAutoFailAt = -RETRY_AFTER_FAIL_MS

    @Volatile
    private var cancelRequested = false

    /** Android's confirmation screen was started; coming back to MyDesk without an answer resets the card. */
    private var confirmShown = false
    private var justUpdated = false

    private fun update(f: (UpdateState) -> UpdateState) {
        _state.value = f(_state.value)
    }

    /** Idempotent; MainActivity.onCreate and the install receiver (maybe a fresh process) call it. */
    fun init(context: Context) {
        if (prefs != null) return
        app = context.applicationContext
        val p = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        prefs = p

        val info = packageInfo(app)
        if (info != null) {
            val vc = PackageInfoCompat.getLongVersionCode(info)
            val last = p.getLong(KEY_LAST_VERSION, -1L)
            // No stored value: the build before this feature. An update shows as lastUpdateTime moving on.
            justUpdated = if (last == -1L) info.lastUpdateTime > info.firstInstallTime else last != vc
            p.edit().putLong(KEY_LAST_VERSION, vc).apply()
        }

        var rel = loadRelease(p)
        if (rel != null && rel.build <= ownBuild) {
            // Installed (or older than this app): forget it and its download.
            clearRelease(p)
            rel = null
        }
        if (rel == null) Thread({ updateDir(app).deleteRecursively() }, "mydesk-update-clean").start()
        update {
            it.copy(available = rel, lastCheckedMs = p.getLong(KEY_LAST_CHECK, 0L), snoozed = isSnoozed(p, rel))
        }
    }

    /** True once per process when this launch is the first after an update (for the "stuck" control check). */
    fun consumeJustUpdated(): Boolean {
        val was = justUpdated
        justUpdated = false
        return was
    }

    // ---- checking --------------------------------------------------------------

    /** On launch / resume: at most every 12 h, only on a validated network, silent on any failure. */
    fun maybeAutoCheck(context: Context) {
        init(context)
        val s = _state.value
        if (!canCheck || s.checking || busy) return
        val now = System.currentTimeMillis()
        // A clock set backwards (last check "in the future") must not block checks forever.
        if (s.lastCheckedMs in (now - CHECK_EVERY_MS + 1)..now) return
        if (SystemClock.elapsedRealtime() - lastAutoFailAt < RETRY_AFTER_FAIL_MS) return
        // A phone hotspot without data is "connected" but not validated: no request at all then.
        if (!isOnline(app)) return
        runCheck(manual = false)
    }

    /** Settings > Check for updates: every outcome gets a clear message. */
    fun checkNow(context: Context) {
        init(context)
        if (!canCheck || _state.value.checking) return
        runCheck(manual = true)
    }

    private sealed interface CheckResult {
        data class Latest(val build: Int, val release: Release?) : CheckResult
        data class NoApk(val build: Int) : CheckResult
        data class BadTag(val tag: String) : CheckResult
        data object NotFound : CheckResult
        data object Limited : CheckResult
        data class HttpError(val code: Int) : CheckResult
        data object Unreachable : CheckResult
    }

    private fun runCheck(manual: Boolean) {
        update { it.copy(checking = true, note = if (manual) null else it.note) }
        Thread({
            val result = fetchLatest()
            main.post { onChecked(result, manual) }
        }, "mydesk-update-check").start()
    }

    private fun fetchLatest(): CheckResult {
        var c: HttpURLConnection? = null
        try {
            c = URL("https://api.github.com/repos/$repo/releases/latest").openConnection() as HttpURLConnection
            c.connectTimeout = 10_000
            c.readTimeout = 15_000
            c.setRequestProperty("Accept", "application/vnd.github+json")
            c.setRequestProperty("X-GitHub-Api-Version", "2022-11-28")
            c.setRequestProperty("User-Agent", userAgent())
            return when (val code = c.responseCode) {
                HttpURLConnection.HTTP_OK -> parseRelease(c.inputStream.bufferedReader().use { it.readText() })
                HttpURLConnection.HTTP_NOT_FOUND -> CheckResult.NotFound
                HttpURLConnection.HTTP_FORBIDDEN, 429 -> CheckResult.Limited
                else -> CheckResult.HttpError(code)
            }
        } catch (e: IOException) {
            Log.i(TAG, "update check failed: $e")
            return CheckResult.Unreachable
        } catch (e: JSONException) {
            Log.w(TAG, "bad release JSON", e)
            return CheckResult.HttpError(-1)
        } catch (e: RuntimeException) {
            // Never let a worker thread take the app down.
            Log.w(TAG, "update check failed", e)
            return CheckResult.HttpError(-1)
        } finally {
            c?.disconnect()
        }
    }

    private fun parseRelease(text: String): CheckResult {
        val o = JSONObject(text)
        val tag = o.optString("tag_name")
        val build = tag.removePrefix("build-").toIntOrNull()
        if (!tag.startsWith("build-") || build == null) return CheckResult.BadTag(tag)
        if (build <= ownBuild) return CheckResult.Latest(build, null)
        // optString turns a JSON null into "null"; an empty body is fine.
        val body = if (o.isNull("body")) "" else o.optString("body")
        val assets = o.optJSONArray("assets")
        var apkUrl: String? = null
        var apkSize = 0L
        if (assets != null) {
            for (i in 0 until assets.length()) {
                val a = assets.optJSONObject(i) ?: continue
                if (a.optString("name") == APK_ASSET) {
                    apkUrl = a.optString("browser_download_url").takeIf { it.startsWith("https://") }
                    apkSize = a.optLong("size", 0L)
                    break
                }
            }
        }
        if (apkUrl == null) return CheckResult.NoApk(build)
        val notes = body.replace("\r", "").lines().map { it.trimEnd() }
            .dropWhile { it.isBlank() }.take(NOTES_LINES).joinToString("\n").trimEnd()
        return CheckResult.Latest(build, Release(build, notes, o.optString("html_url"), apkUrl, apkSize))
    }

    private fun onChecked(r: CheckResult, manual: Boolean) {
        val p = prefs ?: return
        if (r == CheckResult.Unreachable) {
            if (!manual) lastAutoFailAt = SystemClock.elapsedRealtime()
            update {
                it.copy(
                    checking = false,
                    note = if (manual) UpdateNote("Can't reach GitHub. Check that this phone is online (a hotspot without mobile data has no internet).", true) else it.note,
                )
            }
            return
        }
        // GitHub answered: that counts as a check, whatever it said.
        val now = System.currentTimeMillis()
        p.edit().putLong(KEY_LAST_CHECK, now).apply()
        var available = _state.value.available
        val note: UpdateNote? = when (r) {
            is CheckResult.Latest -> {
                val rel = r.release
                if (rel != null) {
                    saveRelease(p, rel)
                    available = rel
                    UpdateNote("Build ${rel.build} is ready.", false)
                } else {
                    clearRelease(p)
                    available = null
                    UpdateNote("You have the latest build.", false)
                }
            }
            is CheckResult.NoApk -> UpdateNote("Build ${r.build} has no phone app (MyDesk.apk) yet. Try again when the build has finished.", true)
            is CheckResult.BadTag -> UpdateNote("The latest release (\"${r.tag}\") isn't a MyDesk build.", true)
            CheckResult.NotFound -> UpdateNote("No release found. If the GitHub repo is private, make it public or updates can't be downloaded.", true)
            CheckResult.Limited -> UpdateNote("GitHub is limiting update checks from this network. Try again in an hour.", true)
            is CheckResult.HttpError -> UpdateNote(
                if (r.code > 0) "GitHub answered with an error (HTTP ${r.code}). Try again later." else "GitHub sent an answer MyDesk couldn't read. Try again later.",
                true,
            )
            CheckResult.Unreachable -> null
        }
        update {
            it.copy(
                checking = false,
                available = available,
                lastCheckedMs = now,
                note = if (manual) note else it.note,
                snoozed = isSnoozed(p, available),
            )
        }
    }

    // ---- Later -----------------------------------------------------------------

    fun later() {
        val p = prefs ?: return
        val rel = _state.value.available ?: return
        p.edit().putInt(KEY_LATER_BUILD, rel.build).putLong(KEY_LATER_AT, System.currentTimeMillis()).apply()
        if (_state.value.phase == UpdatePhase.NeedsPermission) {
            p.edit().remove(KEY_AWAIT_INSTALLS).apply()
            update { it.copy(phase = UpdatePhase.Idle) }
        }
        update { it.copy(snoozed = true) }
    }

    private fun isSnoozed(p: SharedPreferences, rel: Release?): Boolean {
        if (rel == null || p.getInt(KEY_LATER_BUILD, 0) != rel.build) return false
        val at = p.getLong(KEY_LATER_AT, 0L)
        val now = System.currentTimeMillis()
        return at <= now && now - at < SNOOZE_MS
    }

    // ---- download --------------------------------------------------------------

    /** "Update": download (or reuse the download), check it, then install. Never during a live session. */
    fun startUpdate(context: Context) {
        init(context)
        val rel = _state.value.available ?: return
        when (_state.value.phase) {
            UpdatePhase.NeedsPermission -> {
                if (context is Activity) openInstallSettings(context)
                return
            }
            UpdatePhase.Idle -> Unit
            else -> return
        }
        if (busy) return
        if (isLive()) {
            MyDeskCore.say("Finish the session first, then update")
            return
        }
        busy = true
        cancelRequested = false
        update { it.copy(phase = UpdatePhase.Downloading(0L, rel.apkSize), note = null) }
        Thread({
            val result = try {
                val file = download(rel)
                checkApk(file, rel)
                Result.success(file)
            } catch (e: CancelledException) {
                Result.failure(e)
            } catch (e: IOException) {
                Log.w(TAG, "update download failed", e)
                Result.failure(e)
            } catch (e: RuntimeException) {
                Log.w(TAG, "update download failed", e)
                Result.failure(IOException(e))
            }
            main.post { afterDownload(rel, result) }
        }, "mydesk-update-download").start()
    }

    fun cancel() {
        when (_state.value.phase) {
            is UpdatePhase.Downloading -> cancelRequested = true
            // The escape hatch when Android's screen never answered.
            UpdatePhase.Installing, UpdatePhase.NeedsPermission -> {
                prefs?.edit()?.remove(KEY_AWAIT_INSTALLS)?.apply()
                confirmShown = false
                update { it.copy(phase = UpdatePhase.Idle) }
            }
            UpdatePhase.Idle -> Unit
        }
    }

    private class CancelledException : IOException("cancelled")

    /** Thrown with a message that is shown as it is. */
    private class UpdateException(msg: String) : IOException(msg)

    private fun updateDir(ctx: Context) = File(ctx.cacheDir, "update")

    private fun apkFile(rel: Release) = File(updateDir(app), "MyDesk-${rel.build}.apk")

    /** Worker thread. Reuses a complete earlier download of the same build. */
    private fun download(rel: Release): File {
        val dir = updateDir(app)
        val dest = apkFile(rel)
        if (rel.apkSize > 0 && dest.length() == rel.apkSize) return dest
        dir.mkdirs()
        // Older builds' downloads are dead weight now.
        dir.listFiles()?.forEach { if (it.name != dest.name) it.delete() }
        val part = File(dir, dest.name + ".part")
        part.delete()

        var url = URL(rel.apkUrl)
        var hops = 0
        while (true) {
            val c = url.openConnection() as HttpURLConnection
            try {
                // Redirects are followed by hand: github.com sends the asset from another host
                // (objects/release-assets.githubusercontent.com), and only HTTPS hops are allowed.
                c.instanceFollowRedirects = false
                c.connectTimeout = 15_000
                c.readTimeout = 30_000
                c.setRequestProperty("User-Agent", userAgent())
                c.setRequestProperty("Accept", "application/octet-stream")
                val code = c.responseCode
                if (code in 300..399 && code != HttpURLConnection.HTTP_NOT_MODIFIED) {
                    val location = c.getHeaderField("Location") ?: throw UpdateException("The download link didn't work. Try again later.")
                    val next = URL(url, location)
                    if (next.protocol != "https" || ++hops > 6) throw UpdateException("The download link didn't work. Try again later.")
                    url = next
                    continue
                }
                if (code != HttpURLConnection.HTTP_OK) throw UpdateException("The download failed (HTTP $code). Try again later.")
                val header = c.contentLengthLong
                val total = if (rel.apkSize > 0) rel.apkSize else header.coerceAtLeast(0L)
                if (rel.apkSize > 0 && header > 0 && header != rel.apkSize) {
                    throw UpdateException("The download doesn't match the release. Try again later.")
                }
                var done = 0L
                var lastPost = 0L
                c.inputStream.use { input ->
                    FileOutputStream(part).use { out ->
                        val buf = ByteArray(64 * 1024)
                        while (true) {
                            if (cancelRequested) throw CancelledException()
                            val n = input.read(buf)
                            if (n < 0) break
                            out.write(buf, 0, n)
                            done += n
                            val now = SystemClock.elapsedRealtime()
                            if (now - lastPost >= 150) {
                                lastPost = now
                                val d = done
                                main.post { onProgress(d, total) }
                            }
                        }
                        out.fd.sync()
                    }
                }
                if (total > 0 && done != total) throw UpdateException("The download was incomplete. Try again.")
                if (!part.renameTo(dest)) throw UpdateException("Couldn't save the download. Is the phone full?")
                return dest
            } catch (e: IOException) {
                part.delete()
                throw e
            } finally {
                c.disconnect()
            }
        }
    }

    private fun onProgress(done: Long, total: Long) {
        if (_state.value.phase is UpdatePhase.Downloading) update { it.copy(phase = UpdatePhase.Downloading(done, total)) }
    }

    /** Worker thread: the file must be MyDesk (same package) and newer than what is installed. */
    private fun checkApk(file: File, rel: Release) {
        val pm = app.packageManager
        @Suppress("DEPRECATION")
        val archive: PackageInfo? = pm.getPackageArchiveInfo(file.absolutePath, 0)
        val installed = packageInfo(app)
        val ok = archive != null && archive.packageName == app.packageName &&
            (installed == null || PackageInfoCompat.getLongVersionCode(archive) > PackageInfoCompat.getLongVersionCode(installed))
        if (!ok) {
            file.delete()
            throw UpdateException("The download of build ${rel.build} isn't a newer MyDesk. Try again later.")
        }
    }

    private fun afterDownload(rel: Release, result: Result<File>) {
        busy = false
        val e = result.exceptionOrNull()
        if (e != null) {
            update { it.copy(phase = UpdatePhase.Idle) }
            when (e) {
                is CancelledException -> MyDeskCore.say("Download cancelled")
                is UpdateException -> MyDeskCore.say(e.message ?: "The update failed")
                else -> MyDeskCore.say("The download stopped. Check that this phone is online, then try again.")
            }
            return
        }
        installWhenAllowed(rel)
    }

    // ---- install ---------------------------------------------------------------

    private fun installWhenAllowed(rel: Release) {
        if (isLive()) {
            // A session started during the download: the file waits in the cache.
            update { it.copy(phase = UpdatePhase.Idle) }
            MyDeskCore.say("Update downloaded. Finish the session, then tap Update")
            return
        }
        if (!app.packageManager.canRequestPackageInstalls()) {
            update { it.copy(phase = UpdatePhase.NeedsPermission) }
            return
        }
        install(rel)
    }

    /** "Install unknown apps" for MyDesk; [onResume] carries on when the user comes back. */
    fun openInstallSettings(activity: Activity) {
        init(activity)
        prefs?.edit()?.putBoolean(KEY_AWAIT_INSTALLS, true)?.apply()
        try {
            activity.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}")))
        } catch (e: ActivityNotFoundException) {
            try {
                activity.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES))
            } catch (e2: ActivityNotFoundException) {
                prefs?.edit()?.remove(KEY_AWAIT_INSTALLS)?.apply()
                MyDeskCore.say("Could not open Settings")
            }
        }
    }

    /** MainActivity.onResume: back from "Install unknown apps" or from Android's confirmation. */
    fun onResume(context: Context) {
        init(context)
        val p = prefs ?: return
        if (confirmShown && _state.value.phase == UpdatePhase.Installing) {
            // Installing kills this process; still being here means the screen was closed without an answer.
            confirmShown = false
            update { it.copy(phase = UpdatePhase.Idle) }
        }
        if (p.getBoolean(KEY_AWAIT_INSTALLS, false) && !busy) {
            // Granting this can restart the process, so the wish is kept in prefs, the APK in the cache.
            val rel = _state.value.available
            if (rel == null) {
                p.edit().remove(KEY_AWAIT_INSTALLS).apply()
                update { it.copy(phase = UpdatePhase.Idle) }
            } else if (app.packageManager.canRequestPackageInstalls()) {
                p.edit().remove(KEY_AWAIT_INSTALLS).apply()
                val f = apkFile(rel)
                if (rel.apkSize > 0 && f.length() == rel.apkSize) {
                    installWhenAllowed(rel)
                } else {
                    update { it.copy(phase = UpdatePhase.Idle) }
                    startUpdate(context)
                }
            } else {
                update { it.copy(phase = UpdatePhase.NeedsPermission) }
            }
        }
    }

    private fun install(rel: Release) {
        val file = apkFile(rel)
        busy = true
        confirmShown = false
        update { it.copy(phase = UpdatePhase.Installing) }
        Thread({
            val error = try {
                commitSession(file)
                null
            } catch (e: IOException) {
                Log.w(TAG, "install session failed", e)
                e
            } catch (e: RuntimeException) {
                // SecurityException, or IllegalState/Argument from PackageInstaller.
                Log.w(TAG, "install session refused", e)
                e
            }
            main.post {
                busy = false
                if (error != null) {
                    update { it.copy(phase = UpdatePhase.Idle) }
                    MyDeskCore.say("Android could not start the update. Try again.")
                }
            }
        }, "mydesk-update-install").start()
    }

    /** Worker thread: writes the APK into a PackageInstaller session and commits it. */
    private fun commitSession(file: File) {
        val installer = app.packageManager.packageInstaller
        // Drop sessions left by an earlier attempt that never finished.
        for (s in installer.mySessions) {
            try {
                installer.abandonSession(s.sessionId)
            } catch (e: RuntimeException) {
                // Not ours to abandon any more (already committed or gone).
            }
        }
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setAppPackageName(app.packageName)
        params.setSize(file.length())
        params.setInstallReason(PackageManager.INSTALL_REASON_USER)
        // Package source stays unspecified on purpose: "downloaded file" would make Android 13+
        // treat MyDesk as sideloaded again and restrict its Accessibility setting.
        val id = installer.createSession(params)
        try {
            installer.openSession(id).use { session ->
                session.openWrite(APK_ASSET, 0, file.length()).use { out ->
                    file.inputStream().use { it.copyTo(out, 64 * 1024) }
                    session.fsync(out)
                }
                val intent = Intent(app, InstallResultReceiver::class.java)
                    .setAction(ACTION_INSTALL_STATUS)
                    .setPackage(app.packageName)
                // The installer adds its status extras to this intent, so it must be mutable (API 31+).
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
                val pending = PendingIntent.getBroadcast(app, id, intent, flags)
                session.commit(pending.intentSender)
            }
        } catch (e: IOException) {
            abandonQuietly(installer, id)
            throw e
        } catch (e: RuntimeException) {
            abandonQuietly(installer, id)
            throw e
        }
    }

    private fun abandonQuietly(installer: PackageInstaller, id: Int) {
        try {
            installer.abandonSession(id)
        } catch (e: RuntimeException) {
            // Already gone.
        }
    }

    /** From [InstallResultReceiver] (main thread). */
    internal fun onInstallStatus(context: Context, intent: Intent) {
        init(context)
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        val detail = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
        if (status != PackageInstaller.STATUS_PENDING_USER_ACTION) Log.i(TAG, "install status $status: $detail")
        when (status) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java)
                if (confirm == null) {
                    failed("Android could not show the update screen. Try again.")
                    return
                }
                confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    context.startActivity(confirm)
                    confirmShown = true
                } catch (e: ActivityNotFoundException) {
                    failed("Android could not show the update screen. Try again.")
                }
            }
            // Usually never seen: the update replaces this process first.
            PackageInstaller.STATUS_SUCCESS -> {
                update { it.copy(phase = UpdatePhase.Idle) }
                MyDeskCore.say("MyDesk was updated")
            }
            PackageInstaller.STATUS_FAILURE_ABORTED -> failed("Update cancelled")
            PackageInstaller.STATUS_FAILURE_STORAGE -> failed("Not enough space to install the update. Free some space and try again.")
            PackageInstaller.STATUS_FAILURE_CONFLICT, PackageInstaller.STATUS_FAILURE_INCOMPATIBLE -> failed(
                "This update is signed differently from the MyDesk on this phone, so Android won't install it over it.",
            )
            PackageInstaller.STATUS_FAILURE_BLOCKED -> failed("This phone blocked the update.")
            else -> failed("Android could not install the update" + (if (detail.isNullOrBlank()) "." else ": $detail"))
        }
    }

    private fun failed(msg: String) {
        confirmShown = false
        update { it.copy(phase = UpdatePhase.Idle) }
        MyDeskCore.say(msg)
    }

    // ---- helpers ---------------------------------------------------------------

    /** A live session must never be cut by an update (installing restarts MyDesk). */
    private fun isLive(): Boolean = MyDeskCore.connection.value is Connection.Sharing

    private fun userAgent() = "MyDesk-Android/$ownBuild"

    private fun isOnline(ctx: Context): Boolean {
        val cm = ctx.getSystemService(ConnectivityManager::class.java) ?: return false
        val n = cm.activeNetwork ?: return false
        val caps = cm.getNetworkCapabilities(n) ?: return false
        return caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) &&
            caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
    }

    private fun packageInfo(ctx: Context): PackageInfo? = try {
        @Suppress("DEPRECATION")
        ctx.packageManager.getPackageInfo(ctx.packageName, 0)
    } catch (e: PackageManager.NameNotFoundException) {
        null
    }

    private fun loadRelease(p: SharedPreferences): Release? {
        val build = p.getInt(KEY_REL_BUILD, 0)
        val apk = p.getString(KEY_REL_APK, null)
        if (build <= 0 || apk.isNullOrEmpty()) return null
        return Release(build, p.getString(KEY_REL_NOTES, null).orEmpty(), p.getString(KEY_REL_PAGE, null).orEmpty(), apk, p.getLong(KEY_REL_SIZE, 0L))
    }

    private fun saveRelease(p: SharedPreferences, r: Release) {
        p.edit()
            .putInt(KEY_REL_BUILD, r.build)
            .putString(KEY_REL_NOTES, r.notes)
            .putString(KEY_REL_PAGE, r.pageUrl)
            .putString(KEY_REL_APK, r.apkUrl)
            .putLong(KEY_REL_SIZE, r.apkSize)
            .apply()
    }

    private fun clearRelease(p: SharedPreferences) {
        p.edit().remove(KEY_REL_BUILD).remove(KEY_REL_NOTES).remove(KEY_REL_PAGE).remove(KEY_REL_APK).remove(KEY_REL_SIZE).apply()
    }
}

/**
 * The PackageInstaller session's status (not exported: only the PendingIntent
 * that MyDesk itself handed to Android reaches it).
 */
class InstallResultReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Updater.onInstallStatus(context, intent)
    }
}
