package com.nobrain.hollowsend.ui

import android.content.ContentResolver
import android.content.SharedPreferences
import android.net.Uri
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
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
    val source: String,
    val remoteRouteJson: String? = null
) {
    val address: String get() = addresses.firstOrNull().orEmpty()
    val hasReachableRoute: Boolean get() = addresses.isNotEmpty() || !remoteRouteJson.isNullOrBlank()
}

data class AndroidTrustedPeerUi(
    val deviceId: String,
    val name: String,
    val fingerprint: String
)

data class AndroidRemoteInviteUi(
    val code: String,
    val link: String,
    val signalingAddr: String? = null,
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
    private var prefs: SharedPreferences? = null

    var isCoreRunning by mutableStateOf(false)
        private set
    var listenPort by mutableStateOf<Int?>(null)
        private set
    var deviceName by mutableStateOf(defaultDeviceName())
        private set
    var signalingAddr by mutableStateOf("")
        private set
    var localFingerprint by mutableStateOf<String?>(null)
        private set
    var statusMessage by mutableStateOf<String?>(null)
        private set
    var noticeMessage by mutableStateOf<String?>(null)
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

    fun attachPreferences(sharedPreferences: SharedPreferences) {
        prefs = sharedPreferences
        val savedName = sharedPreferences.getString(KEY_DEVICE_NAME, null)?.trim()
        if (!savedName.isNullOrEmpty()) {
            deviceName = savedName
        }
        val savedSig = sharedPreferences.getString(KEY_SIGNALING_ADDR, null)?.trim()
        if (!savedSig.isNullOrEmpty()) {
            signalingAddr = savedSig
        }
    }

    fun updateDeviceName(rawName: String) {
        val trimmed = rawName.trim()
        if (trimmed.isEmpty()) {
            statusMessage = "Device name cannot be empty"
            return
        }
        deviceName = trimmed
        prefs?.edit { putString(KEY_DEVICE_NAME, trimmed) }
        statusMessage = null
        if (isCoreRunning && HollowSendBridge.isNativeLoaded) {
            scope.launch {
                val ok = withContext(Dispatchers.IO) {
                    HollowSendBridge.nativeSetDeviceName(trimmed)
                }
                if (ok) {
                    noticeMessage = "Device name updated to \"$trimmed\""
                } else {
                    statusMessage = "Failed to update device name in core"
                }
            }
        } else {
            noticeMessage = "Device name saved as \"$trimmed\""
        }
    }

    fun updateSignalingAddr(rawAddr: String) {
        val trimmed = rawAddr.trim()
        signalingAddr = trimmed
        prefs?.edit {
            if (trimmed.isEmpty()) remove(KEY_SIGNALING_ADDR) else putString(KEY_SIGNALING_ADDR, trimmed)
        }
        statusMessage = null
        noticeMessage = if (trimmed.isEmpty()) {
            "Signaling server cleared"
        } else {
            "Signaling server saved: $trimmed"
        }
    }

    fun clearNoticeMessage() {
        noticeMessage = null
    }

    fun startCoreIfAvailable(downloadDir: File) {
        if (isCoreRunning || !HollowSendBridge.isNativeLoaded) return
        val initialName = deviceName
        scope.launch {
            val port = withContext(Dispatchers.IO) {
                downloadDir.mkdirs()
                HollowSendBridge.nativeStartNode(
                    deviceName = initialName,
                    downloadDir = downloadDir.absolutePath,
                    listenPort = 48722
                )
            }
            if (port > 0) {
                listenPort = port
                isCoreRunning = true
                refreshLocalDeviceInfo()
                refreshTrustedPeers()
                refreshRememberedRemotePeers()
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

    private fun refreshLocalDeviceInfo() {
        if (!HollowSendBridge.isNativeLoaded) return
        scope.launch {
            val raw = withContext(Dispatchers.IO) {
                HollowSendBridge.nativeGetLocalDeviceInfoJson()
            }
            if (raw.isNotBlank()) {
                val obj = JSONObject(raw)
                val fp = obj.optString("fingerprint")
                if (fp.isNotBlank()) {
                    localFingerprint = fp
                }
                val name = obj.optString("name")
                if (name.isNotBlank()) {
                    deviceName = name
                }
            }
        }
    }

    private fun refreshRememberedRemotePeers() {
        if (!HollowSendBridge.isNativeLoaded) return
        scope.launch {
            val raw = withContext(Dispatchers.IO) {
                HollowSendBridge.nativeListRememberedRemotePeersJson()
            }
            if (raw.isNotBlank() && raw != "[]") {
                val arr = JSONArray(raw)
                for (i in 0 until arr.length()) {
                    upsertPeerFromJson(arr.getJSONObject(i))
                }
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
            if (!isCoreRunning) {
                pendingAutoConnectTarget = trimmed
                statusMessage = "Starting HollowSend core before connecting..."
                return
            }
            connectRemoteTarget(trimmed)
            return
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

    fun connectRemoteTarget(input: String) {
        val trimmed = input.trim()
        if (trimmed.isEmpty()) return
        if (!HollowSendBridge.isNativeLoaded) {
            addManualPeer(trimmed)
            return
        }
        if (!isCoreRunning) {
            pendingAutoConnectTarget = trimmed
            statusMessage = "Starting HollowSend core before connecting..."
            return
        }
        scope.launch {
            statusMessage = null
            noticeMessage = "Connecting..."
            val sig = signalingAddr.trim()
            val respRaw = withContext(Dispatchers.IO) {
                HollowSendBridge.nativeConnectRemoteTargetJson(trimmed, sig)
            }
            val resp = JSONObject(respRaw)
            if (resp.optBoolean("ok")) {
                val peerObj = resp.optJSONObject("peer")
                if (peerObj != null) {
                    val peer = upsertPeerFromJson(peerObj)
                    noticeMessage = "Connected to ${peer.name}"
                } else {
                    noticeMessage = "Connected"
                }
                refreshTrustedPeers()
            } else {
                noticeMessage = null
                statusMessage = resp.optString("error", "Connection failed")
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
            statusMessage = null
            val sig = signalingAddr.trim()
            val raw = withContext(Dispatchers.IO) {
                HollowSendBridge.nativeGenerateRemoteInviteWithSignalingJson(sig)
            }
            if (raw.isNotBlank()) {
                val wrapper = JSONObject(raw)
                if (!wrapper.optBoolean("ok")) {
                    statusMessage = wrapper.optString("error", "Failed to generate invitation")
                    return@launch
                }
                val obj = wrapper.getJSONObject("invite")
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
                    signalingAddr = obj.optString("signaling_addr").takeIf { it.isNotBlank() },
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
            statusMessage = null
            val resultJson = try {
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
                        HollowSendBridge.nativeSendFilesWithRouteJson(
                            peerAddrsJson = addressesJson.toString(),
                            remoteRouteJson = peer.remoteRouteJson ?: "",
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
            val resp = JSONObject(resultJson)
            if (resp.optBoolean("ok")) {
                stagedFiles.clear()
            } else {
                statusMessage = resp.optString("error", "Transfer to ${peer.name} failed or was declined")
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

    private fun upsertPeerFromJson(obj: JSONObject): AndroidPeerUi {
        val dev = obj.getJSONObject("device")
        val addrs = obj.optJSONArray("addresses")
        val addresses = linkedSetOf<String>()
        if (addrs != null) {
            for (a in 0 until addrs.length()) {
                val addr = addrs.optString(a)
                if (addr.isNotBlank()) addresses.add(addr)
            }
        }
        val routeJson = obj.optJSONObject("remote_route")?.toString()
        val item = AndroidPeerUi(
            deviceId = dev.getString("device_id"),
            name = dev.getString("name"),
            platform = dev.optString("platform", "unknown"),
            addresses = addresses.toList(),
            source = obj.optString("source", "lan"),
            remoteRouteJson = routeJson
        )
        val idx = peers.indexOfFirst { it.deviceId == item.deviceId }
        if (idx >= 0) {
            val mergedRoute = item.remoteRouteJson ?: peers[idx].remoteRouteJson
            val mergedAddrs = (peers[idx].addresses + item.addresses).distinct()
            peers[idx] = item.copy(addresses = mergedAddrs, remoteRouteJson = mergedRoute)
        } else {
            peers.add(item)
        }
        return item
    }

    private fun processEventsJson(raw: String) {
        val arr = JSONArray(raw)
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            when (obj.optString("type")) {
                "peer_discovered" -> {
                    upsertPeerFromJson(obj)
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
                    noticeMessage = null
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

    companion object {
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_SIGNALING_ADDR = "signaling_addr"

        private fun defaultDeviceName(): String {
            return Build.MODEL?.takeIf { it.isNotBlank() } ?: "Android Device"
        }
    }
}
