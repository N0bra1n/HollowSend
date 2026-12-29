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

data class UriMetadata(
    val displayName: String,
    val sizeBytes: Long?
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

    fun readMetadata(
        contentResolver: ContentResolver,
        uri: Uri,
        fallbackIndex: Int
    ): UriMetadata {
        var rawName: String? = null
        var size: Long? = null
        try {
            contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameCol = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameCol >= 0 && !cursor.isNull(nameCol)) {
                        rawName = cursor.getString(nameCol)
                    }
                    val sizeCol = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (sizeCol >= 0 && !cursor.isNull(sizeCol)) {
                        size = cursor.getLong(sizeCol)
                    }
                }
            }
        } catch (_: Exception) {
            // Metadata is best-effort; sending reports the actual read error later.
        }
        val candidate = rawName
            ?.replace('/', '_')
            ?.replace('\\', '_')
            ?.replace("..", "_")
            ?.trim()
        return UriMetadata(
            displayName = candidate?.ifEmpty { null } ?: "shared_file_$fallbackIndex",
            sizeBytes = size
        )
    }

    private fun resolveSafeFileName(
        contentResolver: ContentResolver,
        uri: Uri,
        index: Int
    ): String {
        return readMetadata(contentResolver, uri, index).displayName
    }
}
