package com.nobrain.hollowsend.core

import android.content.ContentResolver
import android.net.Uri
import android.provider.OpenableColumns
import java.io.File
import java.io.FileOutputStream

data class StagedFile(
    val relativePath: String,
    val stagedFile: File
)

/**
 * Streams Android Storage Access Framework URIs into a bounded-memory staging
 * directory using a fixed 64 KiB copy buffer.
 */
object SafStaging {
    private const val BUFFER_SIZE = 64 * 1024

    fun stageUris(
        contentResolver: ContentResolver,
        cacheDir: File,
        uris: List<Uri>
    ): List<StagedFile> {
        val stagingRoot = File(cacheDir, "hs_outgoing").apply { mkdirs() }
        val buffer = ByteArray(BUFFER_SIZE)
        val result = mutableListOf<StagedFile>()

        uris.forEachIndexed { index, uri ->
            val safeName = resolveSafeFileName(contentResolver, uri, index)
            val target = File(stagingRoot, "${System.currentTimeMillis()}_${index}_$safeName")
            contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(target).use { output ->
                    while (true) {
                        val read = input.read(buffer)
                        if (read <= 0) break
                        output.write(buffer, 0, read)
                    }
                }
                result.add(StagedFile(relativePath = safeName, stagedFile = target))
            }
        }
        return result
    }

    private fun resolveSafeFileName(
        contentResolver: ContentResolver,
        uri: Uri,
        index: Int
    ): String {
        var rawName: String? = null
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val col = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (col >= 0) {
                        rawName = cursor.getString(col)
                    }
                }
            }
        val candidate = (rawName ?: "shared_file_$index")
            .replace('/', '_')
            .replace('\\', '_')
            .replace("..", "_")
            .trim()
        return candidate.ifEmpty { "shared_file_$index" }
    }
}
