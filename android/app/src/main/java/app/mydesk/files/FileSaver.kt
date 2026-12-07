package app.mydesk.files

import android.Manifest
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.StatFs
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import android.webkit.MimeTypeMap
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import java.io.File
import java.io.IOException

/** A file opened for sending: a detached descriptor the core takes over, its name and size (-1 = unknown). */
class OpenedFile(val fd: Int, val name: String, val size: Long)

object FileSaver {
    private const val TAG = "FileSaver"
    private const val SUBDIR = "MyDesk"
    private const val COPY_BUFFER = 1 shl 20

    /** Free space kept on top of a file's size before accepting or copying it. */
    const val SPACE_MARGIN = 64L shl 20

    /** Where the core writes an incoming file; [direct] means no copy afterwards. */
    data class ReceiveDir(val dir: File, val direct: Boolean)

    /**
     * Downloads/MyDesk itself when this app may create files there by path
     * (Android 11+ allows any file type in Download/ without a permission;
     * Android 8-9 with WRITE_EXTERNAL_STORAGE), checked with a test file.
     * Otherwise app storage (8-9 without the permission) or, on Android 10,
     * the cache, which [finishIncoming] then copies through MediaStore.
     * Writing in place avoids a second copy of a multi-GB file and needing
     * twice its size free. Main or background thread.
     */
    fun receiveDir(ctx: Context): ReceiveDir {
        publicDir(ctx)?.let { return ReceiveDir(it, direct = true) }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            val own = ctx.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)?.let { File(it, SUBDIR) }
            if (own != null && (own.isDirectory || own.mkdirs())) return ReceiveDir(own, direct = true)
        }
        return ReceiveDir(File(ctx.cacheDir, "incoming").apply { mkdirs() }, direct = false)
    }

    private fun publicDir(ctx: Context): File? {
        val allowed = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R ||
            (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q && !needsLegacyPermission(ctx))
        if (!allowed) return null
        return try {
            @Suppress("DEPRECATION")
            val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), SUBDIR)
            if (!dir.isDirectory && !dir.mkdirs()) return null
            val probe = File(dir, ".mydesk-write-test-${System.nanoTime()}.tmp")
            if (!probe.createNewFile()) return null
            probe.delete()
            dir
        } catch (e: Exception) {
            null
        }
    }

    /** Bytes free for this app on the volume holding [dir]. */
    fun freeBytes(dir: File): Long = try {
        StatFs(dir.absolutePath).availableBytes
    } catch (e: IllegalArgumentException) {
        Long.MAX_VALUE
    }

    /**
     * A received file is complete: index it in place, or copy it from the
     * cache to Downloads/MyDesk. Returns where it is, for the user. Background thread.
     */
    fun finishIncoming(ctx: Context, file: File, name: String): String {
        if (!isUnder(file, File(ctx.cacheDir, "incoming"))) {
            MediaScannerConnection.scanFile(ctx, arrayOf(file.absolutePath), arrayOf(mimeFor(file.name)), null)
            val parent = file.parentFile
            @Suppress("DEPRECATION")
            val downloads = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
            return if (parent != null && isUnder(parent, downloads)) "Downloads/$SUBDIR" else parent?.absolutePath ?: file.absolutePath
        }
        return saveToDownloads(ctx, file, name)
    }

    private fun isUnder(file: File, dir: File): Boolean {
        val f = file.absoluteFile.normalize().path
        val d = dir.absoluteFile.normalize().path
        return f == d || f.startsWith(d + File.separator)
    }

    /**
     * At process start nothing is in flight: clear what a killed process left
     * ("outgoing" holds copies made by versions before fd sending). Background thread.
     */
    fun clearCacheLeftovers(ctx: Context) {
        File(ctx.cacheDir, "outgoing").deleteRecursively()
        File(ctx.cacheDir, "incoming").deleteRecursively()
    }

    /** Legacy (API 26-28) path needs WRITE_EXTERNAL_STORAGE; MediaStore (29+) needs nothing. */
    fun needsLegacyPermission(ctx: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.Q &&
            ContextCompat.checkSelfPermission(ctx, Manifest.permission.WRITE_EXTERNAL_STORAGE) != PackageManager.PERMISSION_GRANTED

    /**
     * Moves a received file from the app cache to Downloads/MyDesk and returns a
     * human-readable location. Runs on a background thread.
     */
    fun saveToDownloads(ctx: Context, src: File, name: String): String {
        val safeName = sanitize(name)
        try {
            return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                saveMediaStore(ctx, src, safeName)
            } else {
                saveLegacy(ctx, src, safeName)
            }
        } finally {
            src.delete()
        }
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    private fun saveMediaStore(ctx: Context, src: File, name: String): String {
        val resolver = ctx.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, mimeFor(name))
            put(MediaStore.MediaColumns.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/$SUBDIR")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
            ?: throw IOException("MediaStore refused the file")
        try {
            val out = resolver.openOutputStream(uri) ?: throw IOException("cannot open $uri")
            out.use { o -> src.inputStream().use { it.copyTo(o, COPY_BUFFER) } }
            val done = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
            resolver.update(uri, done, null, null)
        } catch (e: IOException) {
            resolver.delete(uri, null, null)
            throw e
        }
        return "Downloads/$SUBDIR"
    }

    private fun saveLegacy(ctx: Context, src: File, name: String): String {
        val dir = if (needsLegacyPermission(ctx)) {
            // No permission: app-specific external storage (visible over USB, removed on uninstall).
            File(ctx.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), SUBDIR)
        } else {
            @Suppress("DEPRECATION")
            File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), SUBDIR)
        }
        if (!dir.isDirectory && !dir.mkdirs()) throw IOException("cannot create $dir")
        val dest = uniqueFile(dir, name)
        src.inputStream().use { i -> dest.outputStream().use { i.copyTo(it, COPY_BUFFER) } }
        MediaScannerConnection.scanFile(ctx, arrayOf(dest.absolutePath), null, null)
        return dir.absolutePath
    }

    private fun uniqueFile(dir: File, name: String): File {
        var f = File(dir, name)
        if (!f.exists()) return f
        val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
        val base = name.substring(0, dot)
        val ext = name.substring(dot)
        var n = 1
        while (f.exists()) f = File(dir, "$base (${n++})$ext")
        return f
    }

    fun mimeFor(name: String): String {
        val ext = name.substringAfterLast('.', "").lowercase()
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    fun sanitize(name: String): String {
        val cleaned = name.replace(Regex("[\\\\/:*?\"<>|\\x00-\\x1f]"), "_").trim().trimStart('.')
        return cleaned.ifEmpty { "file" }.take(120)
    }

    /**
     * Opens a content URI (share sheet, document picker) for sending, without
     * copying it: the descriptor is detached and handed to the core, which
     * reads it and closes it. Name and size come from OpenableColumns (size
     * -1 when unknown). Null if it can't be opened. Background thread: a
     * provider may block (a cloud file being fetched).
     */
    fun openForSending(ctx: Context, uri: Uri): OpenedFile? {
        val name = sanitize(displayName(ctx, uri) ?: "shared-file")
        val pfd: ParcelFileDescriptor = try {
            ctx.contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            // FileNotFoundException, SecurityException (grant gone), provider crash.
            Log.w(TAG, "cannot open $uri", e)
            null
        } ?: return null
        val size = sizeOf(ctx, uri) ?: pfd.statSize.takeIf { it >= 0 } ?: -1L
        return OpenedFile(pfd.detachFd(), name, size)
    }

    /**
     * Shared plain text (no stream) becomes a small .txt file: written to the
     * cache, opened, then deleted at once (the open descriptor still reads
     * it), so nothing is left to clean up. Background thread.
     */
    fun openText(ctx: Context, text: String): OpenedFile? {
        var f: File? = null
        return try {
            val tmp = File.createTempFile("shared-text", ".txt", ctx.cacheDir)
            f = tmp
            tmp.writeText(text)
            val size = tmp.length()
            val pfd = ParcelFileDescriptor.open(tmp, ParcelFileDescriptor.MODE_READ_ONLY)
            OpenedFile(pfd.detachFd(), "shared-text.txt", size)
        } catch (e: IOException) {
            Log.w(TAG, "cannot prepare shared text", e)
            null
        } finally {
            f?.delete()
        }
    }

    /** Closes a detached descriptor that was never handed to the core. */
    fun closeFd(fd: Int) {
        try {
            ParcelFileDescriptor.adoptFd(fd).close()
        } catch (e: IOException) {
            Log.w(TAG, "close fd failed", e)
        }
    }

    /** The size of a content URI (OpenableColumns.SIZE), or null. */
    fun sizeOf(ctx: Context, uri: Uri): Long? = try {
        ctx.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst() && !c.isNull(0)) c.getLong(0).takeIf { it >= 0 } else null
        }
    } catch (e: Exception) {
        null
    }

    /** The name of a content URI (OpenableColumns.DISPLAY_NAME), or null. */
    fun displayName(ctx: Context, uri: Uri): String? {
        if (uri.scheme == "file") return uri.lastPathSegment
        return try {
            ctx.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        } catch (e: Exception) {
            null
        }
    }
}
