package app.mydesk.files

import android.Manifest
import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.database.Cursor
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Point
import android.media.ExifInterface
import android.media.MediaMetadataRetriever
import android.media.ThumbnailUtils
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.util.Log
import android.util.Size
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import app.mydesk.AppSettings
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.nio.file.LinkOption
import java.nio.file.attribute.BasicFileAttributes

/** The four tabs of the PC's browser (docs/BROWSE.md); [key] is the wire name. */
enum class BrowseCategory(val key: String, val noun: String) {
    Photos("photos", "photos"),
    Videos("videos", "videos"),
    Music("music", "music"),
    Files("files", "files"),
    ;

    companion object {
        fun of(key: String): BrowseCategory? = entries.firstOrNull { it.key == key }
    }
}

/** How much of a category this app may read: everything, only what the user picked (Android 14+), or nothing. */
enum class MediaAccess { Full, Limited, None }

/** A request that can't be answered; [code] is the wire error (denied, permission, nofolders, notfound, failed). */
class BrowseException(val code: String, message: String) : Exception(message)

/** A fetched item opened for sending: a detached descriptor the core takes over. */
class FetchedFile(val id: String, val fd: Int, val name: String, val size: Long, val mime: String)

/**
 * What the PC may browse on this phone: MediaStore images, videos and music,
 * all of internal storage and SD cards once the user allowed "all files"
 * (Settings > Browsing), and the folders the user shared (SAF trees). Item
 * ids are stable strings: "img:<id>", "vid:<id>", "aud:<id>" (MediaStore
 * ids), "fs:<base64url(absolute path)>" and
 * "doc:<base64url(treeUri|documentId)>". Everything here blocks: call it on
 * a background thread (except [allFilesAccess] and [hasFiles]).
 */
object MediaLibrary {
    private const val TAG = "MediaLibrary"

    const val ERR_DENIED = "denied"
    const val ERR_PERMISSION = "permission"
    const val ERR_NO_FOLDERS = "nofolders"
    const val ERR_NOT_FOUND = "notfound"
    const val ERR_FAILED = "failed"

    private const val PAGE_MAX = 500
    private const val THUMB_MIN = 32
    private const val THUMB_MAX = 320
    private const val JPEG_QUALITY = 80

    /** A Files folder listing is read whole (SAF can't page): kept this long for the next pages. */
    private const val CHILDREN_CACHE_MS = 15_000L

    private const val P_IMG = "img:"
    private const val P_VID = "vid:"
    private const val P_AUD = "aud:"
    private const val P_DOC = "doc:"
    private const val P_FS = "fs:"

    /** Storage volumes change rarely; a page of thumbnails resolves its ids against them many times. */
    private const val ROOTS_CACHE_MS = 10_000L

    // MediaStore column names. They never changed, but several constants moved
    // between interfaces in Android 10, so the names are spelled out once here.
    private const val C_ID = "_id"
    private const val C_NAME = "_display_name"
    private const val C_SIZE = "_size"
    private const val C_MIME = "mime_type"
    private const val C_TAKEN = "datetaken"
    private const val C_ADDED = "date_added"
    private const val C_MODIFIED = "date_modified"
    private const val C_WIDTH = "width"
    private const val C_HEIGHT = "height"
    private const val C_ORIENTATION = "orientation"
    private const val C_BUCKET = "bucket_id"
    private const val C_BUCKET_NAME = "bucket_display_name"
    private const val C_DURATION = "duration"
    private const val C_TITLE = "title"
    private const val C_ARTIST = "artist"
    private const val C_ALBUM = "album"
    private const val C_ALBUM_ID = "album_id"
    private const val C_IS_MUSIC = "is_music"

    private const val VISUAL_SORT = "$C_TAKEN DESC, $C_ID DESC"
    private const val AUDIO_SORT = "$C_ADDED DESC, $C_ID DESC"
    private const val MUSIC_ONLY = "$C_IS_MUSIC != 0"

    private val imagesUri: Uri get() = MediaStore.Images.Media.EXTERNAL_CONTENT_URI
    private val videosUri: Uri get() = MediaStore.Video.Media.EXTERNAL_CONTENT_URI
    private val audioUri: Uri get() = MediaStore.Audio.Media.EXTERNAL_CONTENT_URI

    // ---- permissions ---------------------------------------------------------

    /**
     * What [category] may read right now. Files is always Full here: without
     * all-files access it serves only the folders the user picked, and with
     * neither it answers nofolders (BrowseServer points the user at Settings).
     */
    fun access(ctx: Context, category: BrowseCategory): MediaAccess {
        fun granted(p: String) = ContextCompat.checkSelfPermission(ctx, p) == PackageManager.PERMISSION_GRANTED
        if (category == BrowseCategory.Files) return MediaAccess.Full
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return if (granted(Manifest.permission.READ_EXTERNAL_STORAGE)) MediaAccess.Full else MediaAccess.None
        }
        val full = when (category) {
            BrowseCategory.Photos -> Manifest.permission.READ_MEDIA_IMAGES
            BrowseCategory.Videos -> Manifest.permission.READ_MEDIA_VIDEO
            BrowseCategory.Music -> Manifest.permission.READ_MEDIA_AUDIO
            BrowseCategory.Files -> return MediaAccess.Full
        }
        if (granted(full)) return MediaAccess.Full
        // "Select photos and videos" (Android 14+): MediaStore then returns only the picked ones.
        if (category != BrowseCategory.Music &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE &&
            granted(Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED)
        ) {
            return MediaAccess.Limited
        }
        return MediaAccess.None
    }

    /**
     * The runtime permissions to ask for, all at once. On Android 14+ the
     * partial-access one must be asked together with images and video, or
     * the system offers no "Select photos" choice.
     */
    fun permissionsToRequest(): Array<String> = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE -> arrayOf(
            Manifest.permission.READ_MEDIA_IMAGES,
            Manifest.permission.READ_MEDIA_VIDEO,
            Manifest.permission.READ_MEDIA_AUDIO,
            Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED,
        )
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU -> arrayOf(
            Manifest.permission.READ_MEDIA_IMAGES,
            Manifest.permission.READ_MEDIA_VIDEO,
            Manifest.permission.READ_MEDIA_AUDIO,
        )
        else -> arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
    }

    /**
     * "Let other devices browse all files" (Settings > Browsing): All files
     * access on Android 11+, the storage permission on 8-10 (10 with
     * requestLegacyExternalStorage). Cheap: fine on the main thread.
     */
    fun allFilesAccess(ctx: Context): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Environment.isExternalStorageManager()
        } else {
            ContextCompat.checkSelfPermission(ctx, Manifest.permission.READ_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
        }

    /** True when the Files tab has something to show: all files, or at least one shared folder. Main thread OK. */
    fun hasFiles(ctx: Context): Boolean = AppSettings.sharedFolders.value.isNotEmpty() || allFilesAccess(ctx)

    /** The category an item id belongs to, or null for an id this phone never hands out. */
    fun categoryOf(id: String): BrowseCategory? = when {
        id.startsWith(P_IMG) -> BrowseCategory.Photos
        id.startsWith(P_VID) -> BrowseCategory.Videos
        id.startsWith(P_AUD) -> BrowseCategory.Music
        id.startsWith(P_DOC) -> BrowseCategory.Files
        id.startsWith(P_FS) -> BrowseCategory.Files
        else -> null
    }

    // ---- ids -------------------------------------------------------------------

    private class DocRef(val tree: Uri, val docId: String) {
        val uri: Uri get() = DocumentsContract.buildDocumentUriUsingTree(tree, docId)
    }

    private fun docItemId(tree: Uri, docId: String): String =
        P_DOC + java.util.Base64.getUrlEncoder().withoutPadding().encodeToString("$tree|$docId".toByteArray(Charsets.UTF_8))

    /** Tree URIs are percent-encoded, so the first '|' ends the tree; a document id may hold more. */
    private fun parseDoc(id: String): DocRef? {
        if (!id.startsWith(P_DOC)) return null
        val raw = try {
            String(java.util.Base64.getUrlDecoder().decode(id.substring(P_DOC.length)), Charsets.UTF_8)
        } catch (e: IllegalArgumentException) {
            return null
        }
        val bar = raw.indexOf('|')
        if (bar <= 0 || bar == raw.length - 1) return null
        return DocRef(Uri.parse(raw.substring(0, bar)), raw.substring(bar + 1))
    }

    /** "img:42" -> (images uri, 42). */
    private fun parseMedia(id: String): Pair<Uri, Long>? {
        val base = when {
            id.startsWith(P_IMG) -> imagesUri
            id.startsWith(P_VID) -> videosUri
            id.startsWith(P_AUD) -> audioUri
            else -> return null
        }
        val n = id.substring(4).toLongOrNull() ?: return null
        return base to n
    }

    private fun fsItemId(path: String): String =
        P_FS + java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(path.toByteArray(Charsets.UTF_8))

    /** A storage volume the PC may browse with all-files access; [dir] is canonical. */
    private class FsRoot(val dir: File, val name: String)

    @Volatile
    private var rootsCache: Pair<Long, List<FsRoot>>? = null

    /**
     * Internal storage, then mounted removable volumes (SD card, USB), or
     * nothing without all-files access. Checked on every call so a revoked
     * grant ends browsing at once; only the volume list is cached.
     */
    @Suppress("DEPRECATION") // getExternalStorageDirectory: File access is the point of all-files access.
    private fun fsRoots(ctx: Context): List<FsRoot> {
        if (!allFilesAccess(ctx)) return emptyList()
        val now = SystemClock.elapsedRealtime()
        rootsCache?.let { (at, roots) -> if (now - at < ROOTS_CACHE_MS) return roots }
        val found = LinkedHashMap<String, FsRoot>()
        fun add(dir: File?, name: String) {
            if (dir == null) return
            val state = try {
                Environment.getExternalStorageState(dir)
            } catch (e: Exception) {
                return
            }
            if (state != Environment.MEDIA_MOUNTED && state != Environment.MEDIA_MOUNTED_READ_ONLY) return
            val canon = try {
                dir.canonicalFile
            } catch (e: IOException) {
                return
            }
            if (canon.isDirectory && canon.path !in found) found[canon.path] = FsRoot(canon, name)
        }
        add(Environment.getExternalStorageDirectory(), "Internal storage")
        val sm = ctx.getSystemService(StorageManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            sm?.storageVolumes?.forEach { v ->
                if (!v.isPrimary) add(v.directory, v.getDescription(ctx) ?: "SD card")
            }
        } else {
            // No StorageVolume.directory before Android 11: each volume's app folder
            // is <volume>/Android/data/<package>/files, so the volume is above it.
            ctx.getExternalFilesDirs(null).drop(1).forEach { appDir ->
                if (appDir == null) return@forEach
                val path = appDir.path
                val cut = path.indexOf("/Android/data/")
                if (cut <= 0) return@forEach
                val vol = File(path.substring(0, cut))
                add(vol, sm?.getStorageVolume(vol)?.getDescription(ctx) ?: "SD card")
            }
        }
        val roots = found.values.toList()
        rootsCache = now to roots
        return roots
    }

    /** [f] (canonical) is [root] or inside it. */
    private fun isUnder(f: File, root: File): Boolean = f.path == root.path || f.path.startsWith(root.path + "/")

    /** Android/data and Android/obb: Android refuses them to every other app, so they'd only list empty. */
    private fun isAppData(f: File, root: File): Boolean {
        val rel = f.path.removePrefix(root.path).lowercase()
        return rel == "/android/data" || rel.startsWith("/android/data/") || rel == "/android/obb" || rel.startsWith("/android/obb/")
    }

    /**
     * An "fs:" id to its canonical file and root, or notfound: the path must
     * resolve (symlinks followed) inside a current root, so a crafted id or
     * a link pointing elsewhere reaches nothing.
     */
    private fun resolveFs(ctx: Context, id: String): Pair<File, FsRoot> {
        val raw = try {
            String(java.util.Base64.getUrlDecoder().decode(id.substring(P_FS.length)), Charsets.UTF_8)
        } catch (e: IllegalArgumentException) {
            throw BrowseException(ERR_NOT_FOUND, "No such file")
        }
        val f = File(raw)
        if (!f.isAbsolute) throw BrowseException(ERR_NOT_FOUND, "No such file")
        val canon = try {
            f.canonicalFile
        } catch (e: IOException) {
            throw BrowseException(ERR_NOT_FOUND, "No such file")
        }
        val roots = fsRoots(ctx)
        if (roots.isEmpty()) throw BrowseException(ERR_NOT_FOUND, "MyDesk may no longer browse all files: allow it again in Settings")
        val root = roots.firstOrNull { isUnder(canon, it.dir) } ?: throw BrowseException(ERR_NOT_FOUND, "No such file")
        if (isAppData(canon, root.dir) || !canon.exists()) throw BrowseException(ERR_NOT_FOUND, "No such file")
        return canon to root
    }

    /**
     * A document is served only if its tree is one the user shares now and
     * the read grant is still held. (The provider itself refuses documents
     * outside the tree.)
     */
    private fun checkShared(ctx: Context, ref: DocRef) {
        val tree = ref.tree.toString()
        if (tree !in AppSettings.sharedFolders.value) throw BrowseException(ERR_NOT_FOUND, "That folder is not shared any more")
        val held = ctx.contentResolver.persistedUriPermissions.any { it.isReadPermission && it.uri.toString() == tree }
        if (!held) throw BrowseException(ERR_NOT_FOUND, "Android no longer lets MyDesk read that folder: add it again in Settings")
    }

    // ---- listing -------------------------------------------------------------

    /**
     * A page of [category] (newest first), in [folder] (a bucket or album id,
     * or a Files folder id) or everywhere. JSON `{"items":[...],"next":Int?,"total":Int?}`
     * plus `"limited":true` when only user-picked photos are visible.
     */
    fun list(ctx: Context, category: BrowseCategory, folder: String?, offset: Int, limit: Int, limited: Boolean): JSONObject {
        val from = offset.coerceAtLeast(0)
        val count = limit.coerceIn(1, PAGE_MAX)
        val page = when (category) {
            BrowseCategory.Photos -> listVisual(ctx, imagesUri, P_IMG, video = false, folder, from, count)
            BrowseCategory.Videos -> listVisual(ctx, videosUri, P_VID, video = true, folder, from, count)
            BrowseCategory.Music -> listMusic(ctx, folder, from, count)
            BrowseCategory.Files -> listFiles(ctx, folder, from, count)
        }
        if (limited) page.put("limited", true)
        return page
    }

    /** Albums (buckets) of photos or videos, albums of music, or the shared roots: `{"folders":[...]}`. */
    fun folders(ctx: Context, category: BrowseCategory): JSONObject {
        val arr = when (category) {
            BrowseCategory.Photos -> groupFolders(ctx, imagesUri, P_IMG, C_BUCKET, C_BUCKET_NAME, null, VISUAL_SORT)
            BrowseCategory.Videos -> groupFolders(ctx, videosUri, P_VID, C_BUCKET, C_BUCKET_NAME, null, VISUAL_SORT)
            BrowseCategory.Music -> groupFolders(ctx, audioUri, P_AUD, C_ALBUM_ID, C_ALBUM, MUSIC_ONLY, AUDIO_SORT)
            BrowseCategory.Files -> JSONArray().apply {
                // Storage volumes first (all-files access), then the folders shared
                // one by one. The PC opens the Files tab with this call: say "nothing
                // shared" so it can show how to share, not an empty list.
                val volumes = fsRoots(ctx)
                val roots = sharedRoots(ctx)
                if (volumes.isEmpty() && roots.isEmpty()) throw BrowseException(ERR_NO_FOLDERS, NO_FILES)
                volumes.forEach { v ->
                    put(folderJson(fsItemId(v.dir.path), v.name, visibleCount(v.dir), null))
                }
                roots.forEach { r ->
                    put(folderJson(docItemId(r.tree, r.docId), r.name, r.count, null))
                }
            }
        }
        return JSONObject().put("folders", arr)
    }

    private const val NO_FILES = "Nothing to browse: allow all files or share a folder in MyDesk Settings > Browsing"

    private class Page(val cursor: Cursor, val skip: Int)

    /**
     * One page straight from the provider: Bundle limit/offset on Android 11+
     * (where SQL in the sort order is refused), LIMIT/OFFSET in the sort order
     * before. If an old provider refuses that, the whole result is read and
     * skipped through.
     */
    private fun queryPage(
        cr: ContentResolver,
        uri: Uri,
        projection: Array<String>,
        selection: String?,
        args: Array<String>?,
        sort: String,
        offset: Int,
        limit: Int,
    ): Page? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val q = Bundle().apply {
                if (selection != null) putString(ContentResolver.QUERY_ARG_SQL_SELECTION, selection)
                if (args != null) putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, args)
                putString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER, sort)
                putInt(ContentResolver.QUERY_ARG_LIMIT, limit)
                putInt(ContentResolver.QUERY_ARG_OFFSET, offset)
            }
            return cr.query(uri, projection, q, null)?.let { Page(it, 0) }
        }
        return try {
            cr.query(uri, projection, selection, args, "$sort LIMIT $limit OFFSET $offset")?.let { Page(it, 0) }
        } catch (e: IllegalArgumentException) {
            cr.query(uri, projection, selection, args, sort)?.let { Page(it, offset) }
        }
    }

    /** Rows matching [selection], for "total" on the first page. Null if the provider won't say. */
    private fun countRows(cr: ContentResolver, uri: Uri, selection: String?, args: Array<String>?): Int? = try {
        cr.query(uri, arrayOf(C_ID), selection, args, null)?.use { it.count }
    } catch (e: RuntimeException) {
        null
    }

    /** Reads up to [limit] rows of [page] into items, then builds the reply with next and total. */
    private inline fun readPage(page: Page?, offset: Int, limit: Int, total: () -> Int?, row: (Cursor) -> JSONObject): JSONObject {
        val items = JSONArray()
        val skip = page?.skip ?: 0
        page?.cursor?.use { c ->
            if (skip == 0 || c.moveToPosition(skip - 1)) {
                while (items.length() < limit && c.moveToNext()) items.put(row(c))
            }
        }
        val n = items.length()
        return JSONObject()
            .put("items", items)
            .put("next", if (n >= limit) offset + n else JSONObject.NULL)
            // Counting costs a second query: only the first page carries it.
            .put("total", if (offset == 0) (if (n < limit) n else total() ?: JSONObject.NULL) else JSONObject.NULL)
    }

    private fun listVisual(ctx: Context, uri: Uri, prefix: String, video: Boolean, folder: String?, offset: Int, limit: Int): JSONObject {
        val cr = ctx.contentResolver
        val bucket = folder?.let { it.toLongOrNull() ?: throw BrowseException(ERR_NOT_FOUND, "No such album") }
        val selection = bucket?.let { "$C_BUCKET = ?" }
        val args = bucket?.let { arrayOf(it.toString()) }
        val cols = arrayListOf(C_ID, C_NAME, C_SIZE, C_MIME, C_TAKEN, C_ADDED, C_MODIFIED, C_WIDTH, C_HEIGHT, C_BUCKET_NAME)
        if (video) cols += C_DURATION
        // Videos have an orientation column only from Android 10.
        if (!video || Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) cols += C_ORIENTATION
        val page = queryPage(cr, uri, cols.toTypedArray(), selection, args, VISUAL_SORT, offset, limit)
        var idx: IntArray? = null
        return readPage(page, offset, limit, { countRows(cr, uri, selection, args) }) { c ->
            val i = idx ?: intArrayOf(
                c.getColumnIndex(C_ID), c.getColumnIndex(C_NAME), c.getColumnIndex(C_SIZE), c.getColumnIndex(C_MIME),
                c.getColumnIndex(C_TAKEN), c.getColumnIndex(C_ADDED), c.getColumnIndex(C_MODIFIED), c.getColumnIndex(C_WIDTH),
                c.getColumnIndex(C_HEIGHT), c.getColumnIndex(C_BUCKET_NAME), c.getColumnIndex(C_DURATION), c.getColumnIndex(C_ORIENTATION),
            ).also { idx = it }
            val id = c.long(i[0])
            val name = c.str(i[1]).ifBlank { "${prefix.dropLast(1)}-$id" }
            var w = c.long(i[7]).toInt()
            var h = c.long(i[8]).toInt()
            val rot = c.long(i[11]).toInt()
            if (rot == 90 || rot == 270) {
                val tmp = w
                w = h
                h = tmp
            }
            itemJson(
                id = prefix + id,
                name = name,
                size = c.long(i[2]),
                mime = c.str(i[3]).ifBlank { FileSaver.mimeFor(name) },
                dateMs = dateMs(c.long(i[4]), c.long(i[6]), c.long(i[5])),
                width = w,
                height = h,
                durationMs = c.long(i[10]),
                folder = c.str(i[9]),
            )
        }
    }

    private fun listMusic(ctx: Context, folder: String?, offset: Int, limit: Int): JSONObject {
        val cr = ctx.contentResolver
        val album = folder?.let { it.toLongOrNull() ?: throw BrowseException(ERR_NOT_FOUND, "No such album") }
        val selection = if (album != null) "$MUSIC_ONLY AND $C_ALBUM_ID = ?" else MUSIC_ONLY
        val args = album?.let { arrayOf(it.toString()) }
        val cols = arrayListOf(C_ID, C_NAME, C_SIZE, C_MIME, C_ADDED, C_MODIFIED, C_TITLE, C_ARTIST, C_ALBUM, C_DURATION)
        // The audio table exposes bucket names only from Android 10.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) cols += C_BUCKET_NAME
        val page = queryPage(cr, audioUri, cols.toTypedArray(), selection, args, AUDIO_SORT, offset, limit)
        var idx: IntArray? = null
        return readPage(page, offset, limit, { countRows(cr, audioUri, selection, args) }) { c ->
            val i = idx ?: intArrayOf(
                c.getColumnIndex(C_ID), c.getColumnIndex(C_NAME), c.getColumnIndex(C_SIZE), c.getColumnIndex(C_MIME),
                c.getColumnIndex(C_ADDED), c.getColumnIndex(C_MODIFIED), c.getColumnIndex(C_TITLE), c.getColumnIndex(C_ARTIST),
                c.getColumnIndex(C_ALBUM), c.getColumnIndex(C_DURATION), c.getColumnIndex(C_BUCKET_NAME),
            ).also { idx = it }
            val id = c.long(i[0])
            val name = c.str(i[1]).ifBlank { "aud-$id" }
            itemJson(
                id = P_AUD + id,
                name = name,
                size = c.long(i[2]),
                mime = c.str(i[3]).ifBlank { FileSaver.mimeFor(name) },
                dateMs = dateMs(0L, c.long(i[5]), c.long(i[4])),
                durationMs = c.long(i[9]),
                title = c.str(i[6]).ifBlank { name.substringBeforeLast('.') },
                artist = known(c.str(i[7])),
                album = known(c.str(i[8])),
                folder = c.str(i[10]),
            )
        }
    }

    /**
     * Buckets or albums, most recent first, each with its count and newest
     * item as cover. MediaStore has no GROUP BY for apps since Android 10, so
     * the rows are grouped here (a few columns per row: fast even for
     * tens of thousands of photos).
     */
    private fun groupFolders(
        ctx: Context,
        uri: Uri,
        prefix: String,
        keyCol: String,
        nameCol: String,
        selection: String?,
        sort: String,
    ): JSONArray {
        class Group(val name: String, val cover: Long) {
            var count = 0
        }
        val groups = LinkedHashMap<Long, Group>()
        ctx.contentResolver.query(uri, arrayOf(C_ID, keyCol, nameCol), selection, null, sort)?.use { c ->
            val iId = c.getColumnIndex(C_ID)
            val iKey = c.getColumnIndex(keyCol)
            val iName = c.getColumnIndex(nameCol)
            while (c.moveToNext()) {
                if (iKey < 0 || c.isNull(iKey)) continue
                val key = c.getLong(iKey)
                val g = groups.getOrPut(key) { Group(known(c.str(iName)).ifBlank { "Unnamed" }, c.long(iId)) }
                g.count++
            }
        }
        val arr = JSONArray()
        groups.forEach { (key, g) -> arr.put(folderJson(key.toString(), g.name, g.count, prefix + g.cover)) }
        return arr
    }

    private class Root(val tree: Uri, val docId: String, val name: String, val count: Int)

    /** The shared folders the grant still covers (a folder whose grant is gone is skipped). */
    private fun sharedRoots(ctx: Context): List<Root> {
        val cr = ctx.contentResolver
        val held = cr.persistedUriPermissions.filter { it.isReadPermission }.map { it.uri.toString() }.toSet()
        return AppSettings.sharedFolders.value.filter { it in held }.mapNotNull { s ->
            try {
                val tree = Uri.parse(s)
                val docId = DocumentsContract.getTreeDocumentId(tree)
                val name = docName(ctx, DocumentsContract.buildDocumentUriUsingTree(tree, docId)) ?: "Shared folder"
                val count = cr.query(
                    DocumentsContract.buildChildDocumentsUriUsingTree(tree, docId),
                    arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
                    null,
                    null,
                    null,
                )?.use { it.count } ?: 0
                Root(tree, docId, name, count)
            } catch (e: Exception) {
                // Removed SD card, uninstalled provider, revoked grant.
                Log.w(TAG, "shared folder $s unavailable", e)
                null
            }
        }
    }

    /** One folder's children, folders first then by name; cached briefly for the next pages. */
    @Volatile
    private var childCache: Triple<String, Long, List<JSONObject>>? = null

    private fun listFiles(ctx: Context, folder: String?, offset: Int, limit: Int): JSONObject {
        val all: List<JSONObject> = if (folder == null) {
            val volumes = fsRoots(ctx)
            val roots = sharedRoots(ctx)
            if (volumes.isEmpty() && roots.isEmpty()) throw BrowseException(ERR_NO_FOLDERS, NO_FILES)
            volumes.map { v ->
                itemJson(
                    id = fsItemId(v.dir.path),
                    name = v.name,
                    size = 0L,
                    mime = DocumentsContract.Document.MIME_TYPE_DIR,
                    dateMs = 0L,
                    isDir = true,
                )
            } + roots.map { r ->
                itemJson(
                    id = docItemId(r.tree, r.docId),
                    name = r.name,
                    size = 0L,
                    mime = DocumentsContract.Document.MIME_TYPE_DIR,
                    dateMs = 0L,
                    isDir = true,
                )
            }
        } else if (folder.startsWith(P_FS)) {
            // Checked on every page (the grant may be gone), then served from the brief cache.
            val (dir, root) = resolveFs(ctx, folder)
            if (!dir.isDirectory) throw BrowseException(ERR_NOT_FOUND, "No such folder")
            val now = SystemClock.elapsedRealtime()
            val cached = childCache
            if (offset > 0 && cached != null && cached.first == folder && now - cached.second < CHILDREN_CACHE_MS) {
                cached.third
            } else {
                fsChildren(dir, root).also { childCache = Triple(folder, now, it) }
            }
        } else {
            val ref = parseDoc(folder) ?: throw BrowseException(ERR_NOT_FOUND, "No such folder")
            checkShared(ctx, ref)
            val now = SystemClock.elapsedRealtime()
            val cached = childCache
            if (offset > 0 && cached != null && cached.first == folder && now - cached.second < CHILDREN_CACHE_MS) {
                cached.third
            } else {
                children(ctx, ref).also { childCache = Triple(folder, now, it) }
            }
        }
        val end = (offset + limit).coerceAtMost(all.size)
        val items = JSONArray()
        if (offset < end) for (i in offset until end) items.put(all[i])
        return JSONObject()
            .put("items", items)
            .put("next", if (end < all.size) end else JSONObject.NULL)
            .put("total", all.size)
    }

    private fun children(ctx: Context, ref: DocRef): List<JSONObject> {
        val cols = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        )
        val uri = DocumentsContract.buildChildDocumentsUriUsingTree(ref.tree, ref.docId)
        val folderName = docName(ctx, ref.uri).orEmpty()
        class Row(val dir: Boolean, val name: String, val json: JSONObject)
        val rows = ArrayList<Row>()
        val c = try {
            ctx.contentResolver.query(uri, cols, null, null, null)
        } catch (e: SecurityException) {
            throw BrowseException(ERR_NOT_FOUND, "Android no longer lets MyDesk read that folder")
        } catch (e: IllegalArgumentException) {
            throw BrowseException(ERR_NOT_FOUND, "No such folder")
        }
        c?.use {
            while (it.moveToNext()) {
                val docId = it.str(0)
                if (docId.isEmpty()) continue
                val name = it.str(1).ifBlank { "Untitled" }
                // Hidden files (".nomedia", ".thumbnails") are clutter on a PC grid.
                if (name.startsWith(".")) continue
                val mime = it.str(2)
                val dir = mime == DocumentsContract.Document.MIME_TYPE_DIR
                val json = itemJson(
                    id = docItemId(ref.tree, docId),
                    name = name,
                    size = if (dir) 0L else it.long(3),
                    mime = if (dir) mime else mime.ifBlank { FileSaver.mimeFor(name) },
                    dateMs = it.long(4),
                    folder = folderName,
                    isDir = dir,
                )
                rows += Row(dir, name, json)
            }
        }
        return rows.sortedWith(compareBy<Row>({ !it.dir }, { it.name.lowercase() })).map { it.json }
    }

    /** Entries a folder shows (hidden ones left out), for the roots' counts. */
    private fun visibleCount(dir: File): Int = dir.list()?.count { !it.startsWith(".") } ?: 0

    /** A storage folder's children, like [children]: folders first, then by name. */
    private fun fsChildren(dir: File, root: FsRoot): List<JSONObject> {
        val entries = dir.listFiles() ?: throw BrowseException(ERR_NOT_FOUND, "MyDesk can't read that folder")
        val folderName = if (dir.path == root.dir.path) root.name else dir.name
        class Row(val dir: Boolean, val name: String, val json: JSONObject)
        val rows = ArrayList<Row>(entries.size)
        for (f in entries) {
            val name = f.name
            // Hidden files (".nomedia", ".thumbnails") are clutter on a PC grid.
            if (name.startsWith(".")) continue
            if (isAppData(f, root.dir)) continue
            // One lstat per entry (isDirectory + length + lastModified would be three
            // over FUSE): a camera folder of thousands of files still lists quickly.
            val attrs = try {
                java.nio.file.Files.readAttributes(f.toPath(), BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
            } catch (e: Exception) {
                continue
            }
            var isDir = attrs.isDirectory
            var size = attrs.size()
            var modified = attrs.lastModifiedTime().toMillis()
            if (attrs.isSymbolicLink) {
                // A link that leads out of the volume is not listed (resolveFs refuses it too).
                val target = try {
                    f.canonicalFile
                } catch (e: IOException) {
                    continue
                }
                if (!isUnder(target, root.dir) || isAppData(target, root.dir) || !target.exists()) continue
                isDir = target.isDirectory
                size = target.length()
                modified = target.lastModified()
            }
            rows += Row(
                isDir,
                name,
                itemJson(
                    id = fsItemId(f.path),
                    name = name,
                    size = if (isDir) 0L else size,
                    mime = if (isDir) DocumentsContract.Document.MIME_TYPE_DIR else FileSaver.mimeFor(name),
                    dateMs = modified,
                    folder = folderName,
                    isDir = isDir,
                ),
            )
        }
        return rows.sortedWith(compareBy<Row>({ !it.dir }, { it.name.lowercase() })).map { it.json }
    }

    /** A document's display name, or null. */
    private fun docName(ctx: Context, docUri: Uri): String? = try {
        ctx.contentResolver.query(docUri, arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.str(0).ifBlank { null } else null
        }
    } catch (e: Exception) {
        null
    }

    /** For Settings: the name of a shared tree, or its last path segment. Background thread. */
    fun folderName(ctx: Context, treeUri: String): String {
        val tree = Uri.parse(treeUri)
        val docId = try {
            DocumentsContract.getTreeDocumentId(tree)
        } catch (e: IllegalArgumentException) {
            return tree.lastPathSegment ?: treeUri
        }
        // "primary:Download/MyDesk" -> "Download/MyDesk" if the provider can't name it.
        return docName(ctx, DocumentsContract.buildDocumentUriUsingTree(tree, docId)) ?: docId.substringAfter(':')
    }

    // ---- thumbnails ------------------------------------------------------------

    /**
     * A JPEG (quality 80) of item [id], at most [px] (32..320) on its long
     * side, or null: no picture (a song without art, a document that is not
     * an image) or not readable.
     */
    fun thumbnail(ctx: Context, id: String, px: Int): ByteArray? {
        val max = px.coerceIn(THUMB_MIN, THUMB_MAX)
        val bmp: Bitmap? = try {
            val media = parseMedia(id)
            val doc = if (media == null) parseDoc(id) else null
            when {
                media != null -> mediaThumb(ctx, id, media.first, media.second, max)
                doc != null -> docThumb(ctx, doc, max)
                id.startsWith(P_FS) -> fsThumb(ctx, id, max)
                else -> null
            }
        } catch (e: Exception) {
            // No thumbnail (IOException), gone, or no permission any more.
            null
        } catch (e: OutOfMemoryError) {
            Log.w(TAG, "out of memory making a thumbnail for $id")
            null
        }
        if (bmp == null) return null
        return try {
            encode(bmp, max)
        } finally {
            bmp.recycle()
        }
    }

    @Suppress("DEPRECATION") // MediaStore thumbnails: only used before Android 10.
    private fun mediaThumb(ctx: Context, id: String, base: Uri, n: Long, max: Int): Bitmap? {
        val cr = ctx.contentResolver
        val uri = ContentUris.withAppendedId(base, n)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) return loadThumbnail(cr, uri, max)
        return when {
            id.startsWith(P_IMG) -> {
                val b = MediaStore.Images.Thumbnails.getThumbnail(cr, n, MediaStore.Images.Thumbnails.MINI_KIND, null)
                // Old thumbnails are stored unrotated.
                b?.let { rotate(it, orientationOf(cr, uri)) }
            }
            id.startsWith(P_VID) -> MediaStore.Video.Thumbnails.getThumbnail(cr, n, MediaStore.Video.Thumbnails.MINI_KIND, null)
            else -> embeddedArt(ctx, uri, max)
        }
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    private fun loadThumbnail(cr: ContentResolver, uri: Uri, max: Int): Bitmap = cr.loadThumbnail(uri, Size(max, max), null)

    private fun orientationOf(cr: ContentResolver, uri: Uri): Int = try {
        cr.query(uri, arrayOf(C_ORIENTATION), null, null, null)?.use { c -> if (c.moveToFirst()) c.long(0).toInt() else 0 } ?: 0
    } catch (e: RuntimeException) {
        0
    }

    /** A song's embedded cover (Android 8-9; 10+ uses loadThumbnail). */
    private fun embeddedArt(ctx: Context, uri: Uri, max: Int): Bitmap? {
        val r = MediaMetadataRetriever()
        return try {
            r.setDataSource(ctx, uri)
            val bytes = r.embeddedPicture ?: return null
            decodeSampled(max) { o -> BitmapFactory.decodeByteArray(bytes, 0, bytes.size, o) }
        } finally {
            try {
                r.release()
            } catch (e: Exception) {
                // release() declares IOException from Android 10; nothing to do.
            }
        }
    }

    /** Images only (the doc says so): the provider's thumbnail, else a sampled decode. */
    private fun docThumb(ctx: Context, ref: DocRef, max: Int): Bitmap? {
        checkShared(ctx, ref)
        val cr = ctx.contentResolver
        val uri = ref.uri
        val mime = cr.query(uri, arrayOf(DocumentsContract.Document.COLUMN_MIME_TYPE), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.str(0) else ""
        }.orEmpty()
        if (!mime.startsWith("image/")) return null
        val provided = try {
            DocumentsContract.getDocumentThumbnail(cr, uri, Point(max, max), null)
        } catch (e: Exception) {
            null
        }
        if (provided != null) return provided
        val b = decodeSampled(max) { o -> cr.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, o) } } ?: return null
        val degrees = try {
            cr.openInputStream(uri)?.use { s -> exifDegrees(ExifInterface(s)) } ?: 0
        } catch (e: Exception) {
            0
        }
        return rotate(b, degrees)
    }

    private fun exifDegrees(exif: ExifInterface): Int =
        when (exif.getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)) {
            ExifInterface.ORIENTATION_ROTATE_90 -> 90
            ExifInterface.ORIENTATION_ROTATE_180 -> 180
            ExifInterface.ORIENTATION_ROTATE_270 -> 270
            else -> 0
        }

    /** Images (sampled decode, EXIF rotation, as for documents) and a frame of videos; null for the rest. */
    private fun fsThumb(ctx: Context, id: String, max: Int): Bitmap? {
        val (f, _) = resolveFs(ctx, id)
        if (!f.isFile) return null
        val mime = FileSaver.mimeFor(f.name)
        return when {
            mime.startsWith("image/") -> {
                val b = decodeSampled(max) { o -> BitmapFactory.decodeFile(f.path, o) } ?: return null
                val degrees = try {
                    exifDegrees(ExifInterface(f.path))
                } catch (e: Exception) {
                    0
                }
                rotate(b, degrees)
            }
            mime.startsWith("video/") -> videoFrame(f, max)
            else -> null
        }
    }

    /** A video's representative frame, decoded near [max] where the platform can (encode scales the rest). */
    private fun videoFrame(f: File, max: Int): Bitmap? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) return videoThumbQ(f, max)
        val r = MediaMetadataRetriever()
        return try {
            r.setDataSource(f.path)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
                r.getScaledFrameAtTime(-1L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, max, max)
            } else {
                r.getFrameAtTime(-1L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
            }
        } finally {
            try {
                r.release()
            } catch (e: Exception) {
                // release() declares IOException from Android 10; nothing to do.
            }
        }
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    private fun videoThumbQ(f: File, max: Int): Bitmap = ThumbnailUtils.createVideoThumbnail(f, Size(max, max), null)

    /** Decodes twice: bounds first, then at the largest power-of-two step still >= [max]. */
    private inline fun decodeSampled(max: Int, decode: (BitmapFactory.Options) -> Bitmap?): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        decode(bounds)
        val long = maxOf(bounds.outWidth, bounds.outHeight)
        if (long <= 0) return null
        var sample = 1
        while (long / (sample * 2) >= max) sample *= 2
        return decode(BitmapFactory.Options().apply { inSampleSize = sample })
    }

    private fun rotate(b: Bitmap, degrees: Int): Bitmap {
        if (degrees % 360 == 0) return b
        val m = Matrix().apply { postRotate(degrees.toFloat()) }
        val r = Bitmap.createBitmap(b, 0, 0, b.width, b.height, m, true)
        if (r !== b) b.recycle()
        return r
    }

    /** Scales to fit [max], flattens transparency onto white (JPEG has none) and compresses. */
    private fun encode(original: Bitmap, max: Int): ByteArray? {
        // A hardware bitmap can't be drawn on a software canvas: work on a copy.
        val src = if (original.config == Bitmap.Config.HARDWARE) original.copy(Bitmap.Config.ARGB_8888, false) ?: return null else original
        if (src !== original) {
            return try {
                encode(src, max)
            } finally {
                src.recycle()
            }
        }
        val long = maxOf(src.width, src.height)
        if (long <= 0) return null
        val scaled = if (long > max) {
            val f = max.toFloat() / long
            Bitmap.createScaledBitmap(src, (src.width * f).toInt().coerceAtLeast(1), (src.height * f).toInt().coerceAtLeast(1), true)
        } else {
            src
        }
        val opaque = if (scaled.hasAlpha()) {
            Bitmap.createBitmap(scaled.width, scaled.height, Bitmap.Config.RGB_565).also { out ->
                val canvas = Canvas(out)
                canvas.drawColor(Color.WHITE)
                canvas.drawBitmap(scaled, 0f, 0f, null)
            }
        } else {
            scaled
        }
        return try {
            val out = ByteArrayOutputStream(16 * 1024)
            if (opaque.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, out)) out.toByteArray() else null
        } finally {
            if (opaque !== src) opaque.recycle()
            if (scaled !== src && scaled !== opaque) scaled.recycle()
        }
    }

    // ---- fetch -------------------------------------------------------------------

    /**
     * Opens item [id] for sending, like FileSaver.openForSending: a detached
     * descriptor (the core takes it over), its name, size and type. Null if
     * the item is gone, not shared, a folder or unreadable.
     */
    fun openForFetch(ctx: Context, id: String): FetchedFile? {
        if (id.startsWith(P_FS)) return openFsForFetch(ctx, id)
        val cr = ctx.contentResolver
        val target: Pair<Uri, Meta> = try {
            val media = parseMedia(id)
            val doc = if (media == null) parseDoc(id) else null
            when {
                media != null -> {
                    val uri = ContentUris.withAppendedId(media.first, media.second)
                    uri to (meta(cr, uri, C_NAME, C_SIZE, C_MIME) ?: return null)
                }
                doc != null -> {
                    checkShared(ctx, doc)
                    val uri = doc.uri
                    val m = meta(
                        cr,
                        uri,
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_SIZE,
                        DocumentsContract.Document.COLUMN_MIME_TYPE,
                    ) ?: return null
                    // Folders are browsed, not fetched.
                    if (m.mime == DocumentsContract.Document.MIME_TYPE_DIR) return null
                    uri to m
                }
                else -> return null
            }
        } catch (e: Exception) {
            Log.w(TAG, "cannot look up $id", e)
            return null
        }
        val (uri, m) = target
        val safe = FileSaver.sanitize(m.name.ifBlank { id.substringAfter(':') })
        val pfd: ParcelFileDescriptor = try {
            cr.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            Log.w(TAG, "cannot open $id", e)
            null
        } ?: return null
        val size = m.size.takeIf { it >= 0 } ?: pfd.statSize.takeIf { it >= 0 } ?: -1L
        return FetchedFile(id, pfd.detachFd(), safe, size, m.mime.ifBlank { FileSaver.mimeFor(safe) })
    }

    /** A storage file, opened read-only; folders and files outside the roots are null. */
    private fun openFsForFetch(ctx: Context, id: String): FetchedFile? {
        val f = try {
            resolveFs(ctx, id).first
        } catch (e: BrowseException) {
            Log.w(TAG, "cannot fetch $id: ${e.message}")
            return null
        }
        if (!f.isFile) return null
        val pfd = try {
            ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY)
        } catch (e: Exception) {
            // FileNotFoundException (gone, or Android refused it), SecurityException.
            Log.w(TAG, "cannot open $id", e)
            return null
        }
        val safe = FileSaver.sanitize(f.name)
        val size = pfd.statSize.takeIf { it >= 0 } ?: f.length()
        return FetchedFile(id, pfd.detachFd(), safe, size, FileSaver.mimeFor(f.name))
    }

    private class Meta(val name: String, val size: Long, val mime: String)

    /** Name, size (-1 unknown) and type of one row, by the given columns; null if there is no row. */
    private fun meta(cr: ContentResolver, uri: Uri, nameCol: String, sizeCol: String, mimeCol: String): Meta? =
        cr.query(uri, arrayOf(nameCol, sizeCol, mimeCol), null, null, null)?.use { c ->
            if (c.moveToFirst()) Meta(c.str(0), if (c.isNull(1)) -1L else c.getLong(1), c.str(2)) else null
        }

    // ---- JSON ----------------------------------------------------------------------

    /** MediaItem, camelCase keys per docs/BROWSE.md; unsigned fields are never negative. */
    private fun itemJson(
        id: String,
        name: String,
        size: Long,
        mime: String,
        dateMs: Long,
        width: Int = 0,
        height: Int = 0,
        durationMs: Long = 0L,
        title: String = "",
        artist: String = "",
        album: String = "",
        folder: String = "",
        isDir: Boolean = false,
    ): JSONObject = JSONObject()
        .put("id", id)
        .put("name", name)
        .put("size", size.coerceAtLeast(0L))
        .put("mime", mime)
        .put("dateMs", dateMs)
        .put("width", width.coerceAtLeast(0))
        .put("height", height.coerceAtLeast(0))
        .put("durationMs", durationMs.coerceAtLeast(0L))
        .put("title", title)
        .put("artist", artist)
        .put("album", album)
        .put("folder", folder)
        .put("isDir", isDir)

    private fun folderJson(id: String, name: String, count: Int, coverId: String?): JSONObject = JSONObject()
        .put("id", id)
        .put("name", name)
        .put("count", count.coerceAtLeast(0))
        .put("coverId", coverId ?: JSONObject.NULL)

    fun errorJson(code: String, message: String): String =
        JSONObject().put("error", code).put("message", message).toString()

    /** Date taken (ms), else modified, else added (both seconds). */
    private fun dateMs(takenMs: Long, modifiedS: Long, addedS: Long): Long = when {
        takenMs > 0 -> takenMs
        modifiedS > 0 -> modifiedS * 1000
        else -> addedS * 1000
    }

    /** MediaStore writes "<unknown>" for a missing artist or album. */
    private fun known(s: String): String = if (s == MediaStore.UNKNOWN_STRING) "" else s

    private fun Cursor.str(i: Int): String = if (i < 0 || isNull(i)) "" else getString(i) ?: ""

    private fun Cursor.long(i: Int): Long = if (i < 0 || isNull(i)) 0L else getLong(i)
}
