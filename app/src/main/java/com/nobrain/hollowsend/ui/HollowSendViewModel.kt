package com.nobrain.hollowsend.ui

import android.content.ContentResolver
import android.net.Uri
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import com.nobrain.hollowsend.core.HollowSendBridge
import com.nobrain.hollowsend.core.SafStaging
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

data class AndroidPeerUi(
    val deviceId: String,
    val name: String,
    val platform: String,
    val addresses: List<String>,
    val source: String
) {
    val address: String get() = addresses.firstOrNull().orEmpty()
}

data class AndroidTrustedPeerUi(
    val deviceId: String,
    val name: String,
    val fingerprint: String
)

data class AndroidRemoteInviteUi(
    val code: String,
    val link: String,
    val qrModules: List<List<Boolean>>
)

data class AndroidIncomingPairUi(
    val requestId: String,
    val peerName: String,
    val platform: String,
    val peerAddr: String
)

data class AndroidIncomingOfferUi(
    val transferId: String,
    val peerName: String,
    val files: List<Pair<String, Long>>,
    val totalBytes: Long
)

data class AndroidTransferProgressUi(
    val transferId: String,
    val peerName: String,
    val direction: String,
    val bytesTransferred: Long,
    val totalBytes: Long,
    val bytesPerSec: Long,
    val state: String
)

enum class AndroidFileKind {
    Archive,
    Document,
    Pdf,
    Spreadsheet,
    Presentation,
    Image,
    Video,
    Audio,
    Apk,
    Code,
    Other
}

data class AndroidStagedFileUi(
    val uri: Uri,
    val name: String,
    val sizeBytes: Long?,
    val kind: AndroidFileKind
)

class HollowSendViewModel : ViewModel() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var pollJob: Job? = null
    private var pendingAutoConnectTarget: String? = null
    private var stagingRequestId = 0

    var isCoreRunning by mutableStateOf(false)
        private set
    var listenPort by mutableStateOf<Int?>(null)
        private set
    var statusMessage by mutableStateOf<String?>(null)
        private set
    var pendingPair by mutableStateOf<AndroidIncomingPairUi?>(null)
        private set
    var pendingOffer by mutableStateOf<AndroidIncomingOfferUi?>(null)
        private set
    var generatedInvite by mutableStateOf<AndroidRemoteInviteUi?>(null)
        private set

    val peers = mutableStateListOf<AndroidPeerUi>()
    val trustedPeers = mutableStateListOf<AndroidTrustedPeerUi>()
    val transfers = mutableStateListOf<AndroidTransferProgressUi>()
    val stagedFiles = mutableStateListOf<AndroidStagedFileUi>()

    fun startCoreIfAvailable(downloadDir: File) {
        if (isCoreRunning || !HollowSendBridge.isNativeLoaded) return
        scope.launch {
            val port = withContext(Dispatchers.IO) {
                downloadDir.mkdirs()
                HollowSendBridge.nativeStartNode(
                    deviceName = Build.MODEL ?: "Android Device",
                    downloadDir = downloadDir.absolutePath,
                    listenPort = 48722
                )
            }
            if (port > 0) {
                listenPort = port
                isCoreRunning = true
                refreshTrustedPeers()
                startEventPolling()
                pendingAutoConnectTarget?.let { target ->
                    pendingAutoConnectTarget = null
                    addManualPeer(target)
                }
            } else {
                statusMessage = "Failed to start HollowSend core listener"
            }
        }
    }

    fun stageIncomingUris(uris: List<Uri>, contentResolver: ContentResolver) {
        if (uris.isEmpty()) return
        val requestId = ++stagingRequestId
        val snapshot = uris.toList()
        scope.launch {
            val items = withContext(Dispatchers.IO) {
                snapshot.mapIndexed { index, uri ->
                    val metadata = SafStaging.readMetadata(contentResolver, uri, index)
                    AndroidStagedFileUi(
                        uri = uri,
                        name = metadata.displayName,
                        sizeBytes = metadata.sizeBytes,
                        kind = classifyFileKind(
                            metadata.displayName,
                            runCatching { contentResolver.getType(uri) }.getOrNull()
                        )
                    )
                }
            }
            if (requestId != stagingRequestId) return@launch
            stagedFiles.clear()
            stagedFiles.addAll(items)
        }
    }

    fun removeStagedFile(uri: Uri) {
        stagedFiles.removeAll { it.uri == uri }
    }

    private fun classifyFileKind(name: String, mimeType: String?): AndroidFileKind {
        val ext = name.substringAfterLast('.', "").lowercase()
        val mime = mimeType.orEmpty().lowercase()
        return when {
            mime.startsWith("image/") || ext in setOf("jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "svg", "tif", "tiff") ->
                AndroidFileKind.Image
            mime.startsWith("video/") || ext in setOf("mp4", "mkv", "mov", "avi", "webm", "m4v", "3gp", "ts") ->
                AndroidFileKind.Video
            mime.startsWith("audio/") || ext in setOf("mp3", "flac", "wav", "ogg", "m4a", "aac", "opus", "amr") ->
                AndroidFileKind.Audio
            mime == "application/pdf" || ext == "pdf" -> AndroidFileKind.Pdf
            mime in setOf(
                "application/zip", "application/x-zip-compressed", "application/x-rar-compressed",
                "application/vnd.rar", "application/x-7z-compressed", "application/x-tar",
                "application/gzip", "application/x-gzip", "application/x-bzip2",
                "application/x-xz", "application/zstd", "application/x-zstd"
            ) || ext in setOf("zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "iso") ->
                AndroidFileKind.Archive
            mime in setOf(
                "application/msword",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                "application/vnd.oasis.opendocument.text",
                "application/rtf", "text/plain", "text/markdown"
            ) || ext in setOf("doc", "docx", "odt", "rtf", "txt", "md", "pages") ->
                AndroidFileKind.Document
            mime in setOf(
                "application/vnd.ms-excel",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "application/vnd.oasis.opendocument.spreadsheet",
                "text/csv"
            ) || ext in setOf("xls", "xlsx", "ods", "csv", "numbers") ->
                AndroidFileKind.Spreadsheet
            mime in setOf(
                "application/vnd.ms-powerpoint",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                "application/vnd.oasis.opendocument.presentation"
            ) || ext in setOf("ppt", "pptx", "odp", "key") ->
                AndroidFileKind.Presentation
            mime == "application/vnd.android.package-archive" || ext == "apk" ->
                AndroidFileKind.Apk
            mime.startsWith("text/") || ext in setOf(
                "kt", "kts", "java", "py", "js", "jsx", "ts", "tsx", "rs", "c", "h", "cpp",
                "hpp", "cs", "go", "rb", "php", "html", "css", "scss", "json", "xml", "yaml",
                "yml", "toml", "sh", "bash", "sql", "gradle"
            ) -> AndroidFileKind.Code
            else -> AndroidFileKind.Other
        }
    }

    fun clearStatusMessage() {
        statusMessage = null
    }

    fun reportStatus(message: String) {
        statusMessage = message
    }

    fun addManualPeer(address: String) {
        val trimmed = address.trim()
        if (trimmed.isEmpty()) return
        if (HollowSendBridge.isNativeLoaded) {
            val parsed = HollowSendBridge.nativeParseRemoteTargetJson(trimmed)
            if (parsed != null) {
                val obj = JSONObject(parsed)
                when (obj.optString("type")) {
                    "direct" -> {
                        connectToAddresses(listOf(obj.getString("address")), trimmed)
                        return
                    }
                    "direct_candidates" -> {
                        val addresses = obj.getJSONArray("addresses")
                        val candidates = List(addresses.length()) { addresses.getString(it) }
                        connectToAddresses(candidates, trimmed)
                        return
                    }
                    "invite_code" -> {
                        statusMessage = "Short code ${obj.getString("code")} needs a relay server. Scan the QR code or paste the hollowsend:// link instead."
                        return
                    }
                    "error" -> {
                        statusMessage = obj.optString("message", "Invalid target")
                        return
                    }
                }
            }
        }
        peers.add(
            AndroidPeerUi(
                deviceId = "manual-$trimmed",
                name = "Manual ($trimmed)",
                platform = "unknown",
                addresses = listOf(trimmed),
                source = "manual"
            )
        )
    }

    private fun connectToAddresses(addresses: List<String>, pendingTarget: String) {
        if (addresses.isEmpty()) {
            statusMessage = "The invitation does not contain a usable network address"
            return
        }
        if (!isCoreRunning) {
            pendingAutoConnectTarget = pendingTarget
            statusMessage = "Starting HollowSend core before connecting..."
            return
        }
        scope.launch {
            statusMessage = "Trying ${addresses.size} connection address(es)..."
            val addressesJson = JSONArray().apply {
                addresses.forEach { put(it) }
            }
            val respRaw = withContext(Dispatchers.IO) {
                HollowSendBridge.nativeRequestPairCandidatesJson(addressesJson.toString())
            }
            if (respRaw != null) {
                val resp = JSONObject(respRaw)
                if (resp.optBoolean("ok")) {
                    statusMessage = null
                    refreshTrustedPeers()
                } else {
                    statusMessage = resp.optString("error", "Connection declined")
                }
            } else {
                statusMessage = "Failed to send connection request"
            }
        }
    }

    fun removePeer(deviceId: String) {
        peers.removeAll { it.deviceId == deviceId }
    }

    fun generateRemoteInvite() {
        if (!HollowSendBridge.isNativeLoaded) {
            statusMessage = "Native core library (libhollowsend_ffi.so) is not bundled"
            return
        }
        scope.launch {
            val raw = withContext(Dispatchers.IO) {
                HollowSendBridge.nativeGenerateRemoteInviteJson()
            }
            if (raw.isNotBlank()) {
                val obj = JSONObject(raw)
                val qrJson = obj.optJSONArray("qr_modules")
                val modules = mutableListOf<List<Boolean>>()
                if (qrJson != null) {
                    for (r in 0 until qrJson.length()) {
                        val rowArr = qrJson.getJSONArray(r)
                        val row = MutableList(rowArr.length()) { c -> rowArr.getBoolean(c) }
                        modules.add(row)
                    }
                }
                generatedInvite = AndroidRemoteInviteUi(
                    code = obj.optString("code"),
                    link = obj.optString("link"),
                    qrModules = modules
                )
            }
        }
    }

    fun dismissRemoteInvite() {
        generatedInvite = null
    }

    fun revokeTrustedPeer(fingerprint: String) {
        if (!HollowSendBridge.isNativeLoaded) return
        scope.launch(Dispatchers.IO) {
            HollowSendBridge.nativeRevokeTrustedPeer(fingerprint)
            withContext(Dispatchers.Main) { refreshTrustedPeers() }
        }
    }

    private fun refreshTrustedPeers() {
        if (!HollowSendBridge.isNativeLoaded) return
        scope.launch {
            val raw = withContext(Dispatchers.IO) {
                HollowSendBridge.nativeListTrustedPeersJson()
            }
            val arr = JSONArray(raw)
            trustedPeers.clear()
            for (i in 0 until arr.length()) {
                val obj = arr.getJSONObject(i)
                trustedPeers.add(
                    AndroidTrustedPeerUi(
                        deviceId = obj.getString("device_id"),
                        name = obj.getString("name"),
                        fingerprint = obj.getString("fingerprint")
                    )
                )
            }
        }
    }

    fun sendStagedFilesToPeer(
        peer: AndroidPeerUi,
        contentResolver: ContentResolver,
        cacheDir: File
    ) {
        if (!HollowSendBridge.isNativeLoaded) {
            statusMessage = "Native core library (libhollowsend_ffi.so) is not bundled"
            return
        }
        if (stagedFiles.isEmpty()) {
            statusMessage = "Select files first before sending"
            return
        }
        val urisToSend = stagedFiles.map { it.uri }
        scope.launch {
            val resultId = try {
                withContext(Dispatchers.IO) {
                    val staged = SafStaging.stageUris(contentResolver, cacheDir, urisToSend)
                    try {
                        val jsonArr = JSONArray()
                        for (item in staged) {
                            jsonArr.put(
                                JSONObject().apply {
                                    put("relative_path", item.relativePath)
                                    put("source_path", item.stagedFile.absolutePath)
                                }
                            )
                        }
                        val addressesJson = JSONArray().apply {
                            peer.addresses.forEach { put(it) }
                        }
                        HollowSendBridge.nativeSendFilesCandidatesJson(
                            peerAddrsJson = addressesJson.toString(),
                            peerName = peer.name,
                            filesJson = jsonArr.toString()
                        )
                    } finally {
                        staged.forEach { it.stagedFile.delete() }
                    }
                }
            } catch (e: Exception) {
                statusMessage = "Could not read selected file: ${e.message ?: "unknown error"}"
                return@launch
            }
            if (resultId == null) {
                statusMessage = "Transfer to ${peer.name} failed or was declined"
            } else {
                stagedFiles.clear()
            }
        }
    }

    fun respondToPair(accept: Boolean) {
        val pair = pendingPair ?: return
        pendingPair = null
        if (!HollowSendBridge.isNativeLoaded) return
        scope.launch(Dispatchers.IO) {
            HollowSendBridge.nativeRespondToPair(pair.requestId, accept)
            if (accept) {
                withContext(Dispatchers.Main) { refreshTrustedPeers() }
            }
        }
    }

    fun respondToOffer(accept: Boolean) {
        val offer = pendingOffer ?: return
        pendingOffer = null
        if (!HollowSendBridge.isNativeLoaded) return
        scope.launch(Dispatchers.IO) {
            HollowSendBridge.nativeRespondToTransfer(offer.transferId, accept)
        }
    }

    private fun startEventPolling() {
        pollJob?.cancel()
        pollJob = scope.launch {
            while (isActive) {
                val raw = withContext(Dispatchers.IO) {
                    HollowSendBridge.nativePollEventsJson()
                }
                if (raw.isNotBlank() && raw != "[]") {
                    processEventsJson(raw)
                }
                delay(250)
            }
        }
    }

    private fun processEventsJson(raw: String) {
        val arr = JSONArray(raw)
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            when (obj.optString("type")) {
                "peer_discovered" -> {
                    val dev = obj.getJSONObject("device")
                    val addrs = obj.getJSONArray("addresses")
                    val addresses = linkedSetOf<String>()
                    for (a in 0 until addrs.length()) {
                        val addr = addrs.optString(a)
                        if (addr.isNotBlank()) addresses.add(addr)
                    }
                    val item = AndroidPeerUi(
                        deviceId = dev.getString("device_id"),
                        name = dev.getString("name"),
                        platform = dev.optString("platform", "unknown"),
                        addresses = addresses.toList(),
                        source = obj.optString("source", "lan")
                    )
                    val idx = peers.indexOfFirst { it.deviceId == item.deviceId }
                    if (idx >= 0) peers[idx] = item else peers.add(item)
                }
                "peer_removed" -> {
                    val id = obj.getString("device_id")
                    peers.removeAll { it.deviceId == id }
                }
                "incoming_pair_request" -> {
                    val dev = obj.getJSONObject("peer")
                    pendingPair = AndroidIncomingPairUi(
                        requestId = obj.getString("request_id"),
                        peerName = dev.getString("name"),
                        platform = dev.optString("platform", "unknown"),
                        peerAddr = obj.optString("peer_addr", "")
                    )
                }
                "incoming_transfer_request" -> {
                    val dev = obj.getJSONObject("peer")
                    val filesJson = obj.getJSONArray("files")
                    val files = mutableListOf<Pair<String, Long>>()
                    for (j in 0 until filesJson.length()) {
                        val f = filesJson.getJSONObject(j)
                        files.add(f.getString("relative_path") to f.getLong("size_bytes"))
                    }
                    pendingOffer = AndroidIncomingOfferUi(
                        transferId = obj.getString("transfer_id"),
                        peerName = dev.getString("name"),
                        files = files,
                        totalBytes = obj.getLong("total_bytes")
                    )
                }
                "transfer_progress" -> {
                    val item = AndroidTransferProgressUi(
                        transferId = obj.getString("transfer_id"),
                        peerName = obj.getString("peer_name"),
                        direction = obj.getString("direction"),
                        bytesTransferred = obj.getLong("bytes_transferred"),
                        totalBytes = obj.getLong("total_bytes"),
                        bytesPerSec = obj.getLong("bytes_per_sec"),
                        state = obj.getString("state")
                    )
                    val idx = transfers.indexOfFirst { it.transferId == item.transferId }
                    if (idx >= 0) transfers[idx] = item else transfers.add(item)
                }
                "transfer_failed" -> {
                    statusMessage = obj.optString("error", "Transfer failed")
                }
            }
        }
    }

    override fun onCleared() {
        pollJob?.cancel()
        if (HollowSendBridge.isNativeLoaded) {
            HollowSendBridge.nativeStopNode()
        }
        scope.cancel()
        super.onCleared()
    }
}
