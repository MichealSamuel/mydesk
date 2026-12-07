package app.mydesk.files

import android.Manifest
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.StatFs
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import app.mydesk.core.MyDeskCore
import java.io.File
import java.io.IOException

object FileSaver {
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

    /** True for copies [importUris] made (safe to delete once sent). */
    fun isCacheCopy(ctx: Context, path: String): Boolean = isUnder(File(path), File(ctx.cacheDir, "outgoing"))

    /** Deletes copies made by [importUris] and their folders. Background thread. */
    fun deleteCopies(ctx: Context, paths: List<String>) {
        paths.filter { isCacheCopy(ctx, it) }.forEach { p ->
            val f = File(p)
            f.delete()
            f.parentFile?.delete()
        }
    }

    /** At process start nothing is in flight: clear what a killed process left. Background thread. */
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
     * Copies content URIs (share sheet, document picker) into the cache so the
     * core can read them by path. Returns absolute paths. Background thread.
     */
    fun importUris(ctx: Context, uris: List<Uri>): List<String> {
        val root = File(ctx.cacheDir, "outgoing").apply { mkdirs() }
        return uris.mapNotNull { uri ->
            val name = sanitize(displayName(ctx, uri) ?: "shared-file")
            val size = sizeOf(ctx, uri)
            if (size != null && size + SPACE_MARGIN > freeBytes(root)) {
                MyDeskCore.say("Not enough free space to prepare $name for sending")
                return@mapNotNull null
            }
            val dir = File(root, System.nanoTime().toString())
            try {
                dir.mkdirs()
                val dest = File(dir, name)
                val input = ctx.contentResolver.openInputStream(uri) ?: return@mapNotNull null
                input.use { i -> dest.outputStream().use { i.copyTo(it, COPY_BUFFER) } }
                dest.absolutePath
            } catch (e: Exception) {
                // No half-copied file left behind (a full disk, a revoked URI).
                dir.deleteRecursively()
                MyDeskCore.say("Could not read $name")
                null
            }
        }
    }

    /** The size of a content URI (OpenableColumns.SIZE), or null. */
    private fun sizeOf(ctx: Context, uri: Uri): Long? = try {
        ctx.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst() && !c.isNull(0)) c.getLong(0) else null
        }
    } catch (e: Exception) {
        null
    }

    /** Shared plain text (no stream) becomes a small .txt file. */
    fun importText(ctx: Context, text: String): String {
        val dir = File(File(ctx.cacheDir, "outgoing"), System.nanoTime().toString()).apply { mkdirs() }
        val f = File(dir, "shared-text.txt")
        f.writeText(text)
        return f.absolutePath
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
