package dev.mhdibrahimcn.torust.service

import android.content.ContentValues
import android.content.Context
import android.os.Build
import android.os.Environment
import android.os.StatFs
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Why Open won't hand [fileName] to another app, or null when it may. An .apk opened from here
 * goes to the package installer, which refuses apps without REQUEST_INSTALL_PACKAGES (not
 * declared: Play reviews it) and offers no "allow from this source" toggle: Export + Files works.
 */
fun openRefusal(fileName: String): String? = when (fileName.substringAfterLast('.', "").lowercase()) {
    "apk", "apks", "xapk", "apkm" -> "Android installs apps only from Files: Export it, then open it in Files"
    else -> null
}

/**
 * Downloads land in the app's external files dir (no storage permission). Finished items can be
 * copied into the public Downloads collection through MediaStore (API 29+) without
 * MANAGE_EXTERNAL_STORAGE; API 26-28 use the legacy public dir (WRITE_EXTERNAL_STORAGE, maxSdk 28).
 */
object Exporter {
    /** API 26-28 write the public dir directly and need WRITE_EXTERNAL_STORAGE at runtime. */
    val needsStoragePermission: Boolean get() = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q

    fun defaultDownloadDir(context: Context): File =
        File(context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: context.filesDir, "torust")

    fun freeBytes(path: String): Long = runCatching {
        val f = File(path).let { if (it.exists()) it else it.parentFile ?: it }
        StatFs(f.absolutePath).availableBytes
    }.getOrDefault(0L)

    /** FileProvider authority (see AndroidManifest.xml / res/xml/file_paths.xml). */
    fun authority(context: Context) = "${context.packageName}.files"

    /**
     * Opens a finished file in whatever app handles its type, through a content:// uri.
     * Returns an error message for the snackbar, or null when an app was started.
     */
    fun open(context: Context, file: File): String? {
        if (!file.isFile) return "Nothing on disk for ${file.name}"
        openRefusal(file.name)?.let { return it }
        val uri = runCatching { androidx.core.content.FileProvider.getUriForFile(context, authority(context), file) }
            .getOrElse { return "Can't share ${file.name} from here" }
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()) ?: "application/octet-stream"
        val view = android.content.Intent(android.content.Intent.ACTION_VIEW)
            .setDataAndType(uri, mime)
            .addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION or android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
        return runCatching {
            context.startActivity(android.content.Intent.createChooser(view, "Open ${file.name}").addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
            null
        }.getOrElse { "No app opens ${file.name}" }
    }

    /** Copies [name] (file or folder) from [dir] into Downloads/torust. Returns the number of files copied. */
    suspend fun exportToDownloads(context: Context, dir: String, name: String): Int = withContext(Dispatchers.IO) {
        val src = File(dir, name)
        require(src.exists()) { "Nothing on disk for $name yet" }
        val files = if (src.isDirectory) src.walkTopDown().filter { it.isFile }.toList() else listOf(src)
        files.forEach { f ->
            val rel = f.relativeTo(src.parentFile!!).parent
            copyOne(context, f, listOfNotNull("torust", rel).joinToString("/"))
        }
        files.size
    }

    private fun copyOne(context: Context, f: File, subdir: String) {
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(f.extension.lowercase()) ?: "application/octet-stream"
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val resolver = context.contentResolver
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, f.name)
                put(MediaStore.Downloads.MIME_TYPE, mime)
                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/$subdir")
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: error("MediaStore refused ${f.name}")
            try {
                (resolver.openOutputStream(uri) ?: error("Can't write ${f.name}")).use { out -> f.inputStream().use { it.copyTo(out) } }
                values.clear()
                values.put(MediaStore.Downloads.IS_PENDING, 0)
                resolver.update(uri, values, null, null)
            } catch (e: Throwable) {
                // Don't leave a half-written IS_PENDING row behind.
                runCatching { resolver.delete(uri, null, null) }
                throw e
            }
        } else {
            @Suppress("DEPRECATION")
            val target = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), subdir)
            target.mkdirs()
            f.copyTo(File(target, f.name), overwrite = true)
        }
    }
}
