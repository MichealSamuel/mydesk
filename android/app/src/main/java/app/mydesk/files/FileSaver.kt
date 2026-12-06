package app.mydesk.files

import android.Manifest
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import java.io.File
import java.io.IOException

object FileSaver {
    private const val SUBDIR = "MyDesk"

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
            out.use { o -> src.inputStream().use { it.copyTo(o) } }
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
        src.inputStream().use { i -> dest.outputStream().use { i.copyTo(it) } }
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
            try {
                val name = sanitize(displayName(ctx, uri) ?: "shared-file")
                val dir = File(root, System.nanoTime().toString()).apply { mkdirs() }
                val dest = File(dir, name)
                val input = ctx.contentResolver.openInputStream(uri) ?: return@mapNotNull null
                input.use { i -> dest.outputStream().use { i.copyTo(it) } }
                dest.absolutePath
            } catch (e: Exception) {
                null
            }
        }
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
