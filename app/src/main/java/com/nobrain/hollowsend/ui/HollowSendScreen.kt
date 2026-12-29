package com.nobrain.hollowsend.ui

import android.Manifest
import android.content.pm.PackageManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.InsertDriveFile
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.rounded.Android
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.FolderZip
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.Movie
import androidx.compose.material.icons.rounded.MusicNote
import androidx.compose.material.icons.rounded.PictureAsPdf
import androidx.compose.material.icons.rounded.QrCode2
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Slideshow
import androidx.compose.material.icons.rounded.TableChart
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat

@Composable
fun HollowSendScreen(
    isNativeLoaded: Boolean,
    listenPort: Int?,
    deviceName: String,
    signalingAddr: String,
    localFingerprint: String?,
    stagedFiles: List<AndroidStagedFileUi>,
    peers: List<AndroidPeerUi>,
    trustedPeers: List<AndroidTrustedPeerUi>,
    transfers: List<AndroidTransferProgressUi>,
    pendingPair: AndroidIncomingPairUi?,
    pendingOffer: AndroidIncomingOfferUi?,
    generatedInvite: AndroidRemoteInviteUi?,
    statusMessage: String?,
    noticeMessage: String?,
    onPickFiles: () -> Unit,
    onRemoveStagedFile: (Uri) -> Unit,
    onAddManualPeer: (String) -> Unit,
    onConnectRemote: (String) -> Unit,
    onRemovePeer: (String) -> Unit,
    onSendToPeer: (AndroidPeerUi) -> Unit,
    onRespondPair: (Boolean) -> Unit,
    onRespondOffer: (Boolean) -> Unit,
    onGenerateInvite: () -> Unit,
    onDismissInvite: () -> Unit,
    onRevokeTrustedPeer: (String) -> Unit,
    onSaveDeviceName: (String) -> Unit,
    onSaveSignalingAddr: (String) -> Unit,
    onDismissStatus: () -> Unit,
    onDismissNotice: () -> Unit,
    onReportError: (String) -> Unit,
    modifier: Modifier = Modifier
) {
    val context = LocalContext.current
    var showSettings by rememberSaveable { mutableStateOf(false) }
    var showQrScanner by rememberSaveable { mutableStateOf(false) }
    var inviteCode by rememberSaveable { mutableStateOf("") }
    var manualAddress by rememberSaveable { mutableStateOf("") }
    var deviceNameDraft by rememberSaveable { mutableStateOf(deviceName) }
    var signalingDraft by rememberSaveable { mutableStateOf(signalingAddr) }

    LaunchedEffect(deviceName) {
        deviceNameDraft = deviceName
    }
    LaunchedEffect(signalingAddr) {
        signalingDraft = signalingAddr
    }

    val cameraPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        if (granted) {
            showQrScanner = true
        } else {
            onReportError("Camera permission is needed to scan QR codes.")
        }
    }

    if (showQrScanner) {
        QrScannerDialog(
            onQrScanned = { scanned ->
                showQrScanner = false
                onConnectRemote(scanned)
            },
            onDismiss = { showQrScanner = false }
        )
    }

    if (pendingPair != null) {
        AlertDialog(
            onDismissRequest = { onRespondPair(false) },
            title = { Text("Connection Request") },
            text = {
                Text(
                    "${pendingPair.peerName} (${pendingPair.platform}) at ${pendingPair.peerAddr} wants to connect.",
                    style = MaterialTheme.typography.bodyMedium
                )
            },
            confirmButton = {
                Button(onClick = { onRespondPair(true) }) {
                    Text("Accept")
                }
            },
            dismissButton = {
                TextButton(onClick = { onRespondPair(false) }) {
                    Text("Decline")
                }
            }
        )
    }

    if (pendingOffer != null) {
        AlertDialog(
            onDismissRequest = { onRespondOffer(false) },
            title = { Text("Incoming Transfer from ${pendingOffer.peerName}") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        "${pendingOffer.files.size} file(s) · ${formatBytes(pendingOffer.totalBytes)}",
                        style = MaterialTheme.typography.bodyMedium
                    )
                    pendingOffer.files.take(5).forEach { (name, size) ->
                        Text(
                            "$name (${formatBytes(size)})",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            },
            confirmButton = {
                Button(onClick = { onRespondOffer(true) }) {
                    Text("Accept")
                }
            },
            dismissButton = {
                TextButton(onClick = { onRespondOffer(false) }) {
                    Text("Decline")
                }
            }
        )
    }

    if (generatedInvite != null) {
        @Suppress("DEPRECATION")
        val clipboard = LocalClipboardManager.current
        AlertDialog(
            onDismissRequest = onDismissInvite,
            title = { Text("Remote Invitation") },
            text = {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    if (generatedInvite.qrModules.isNotEmpty()) {
                        QrCodeBox(
                            modules = generatedInvite.qrModules,
                            modifier = Modifier.size(168.dp)
                        )
                    }
                    Text(
                        text = generatedInvite.code,
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Bold
                    )
                    Text(
                        text = generatedInvite.link,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Text(
                        text = if (generatedInvite.signalingAddr != null) {
                            "LAN + Remote Relay (${generatedInvite.signalingAddr}) active."
                        } else {
                            "LAN only. Configure a signaling server in Settings for remote internet connections."
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.primary
                    )
                    Text(
                        text = "Share this with the other device. When it connects, approve the pairing request here.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
            },
            confirmButton = {
                Button(onClick = onDismissInvite) {
                    Text("Done")
                }
            },
            dismissButton = {
                TextButton(
                    onClick = { clipboard.setText(AnnotatedString(generatedInvite.link)) }
                ) {
                    Icon(
                        Icons.Rounded.ContentCopy,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp)
                    )
                    Spacer(modifier = Modifier.size(6.dp))
                    Text("Copy Link")
                }
            }
        )
    }

    Scaffold(
        modifier = modifier.fillMaxSize(),
        topBar = {
            ExpressivePillTopBar(
                title = if (showSettings) "Settings" else "HollowSend",
                subtitle = when {
                    showSettings -> null
                    !isNativeLoaded -> "Core offline"
                    listenPort != null -> "LAN :$listenPort"
                    else -> "Starting..."
                },
                showBack = showSettings,
                onBackClick = { showSettings = false },
                onInviteClick = onGenerateInvite,
                onSettingsClick = { showSettings = !showSettings }
            )
        }
    ) { innerPadding ->
        if (!showSettings) {
            LazyColumn(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                if (statusMessage != null) {
                    item {
                        Surface(
                            shape = RoundedCornerShape(20.dp),
                            color = MaterialTheme.colorScheme.errorContainer,
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    text = statusMessage,
                                    color = MaterialTheme.colorScheme.onErrorContainer,
                                    style = MaterialTheme.typography.bodyMedium,
                                    modifier = Modifier.weight(1f)
                                )
                                TextButton(onClick = onDismissStatus) {
                                    Text("Dismiss")
                                }
                            }
                        }
                    }
                }

                if (noticeMessage != null) {
                    item {
                        Surface(
                            shape = RoundedCornerShape(20.dp),
                            color = MaterialTheme.colorScheme.secondaryContainer,
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    text = noticeMessage,
                                    color = MaterialTheme.colorScheme.onSecondaryContainer,
                                    style = MaterialTheme.typography.bodyMedium,
                                    modifier = Modifier.weight(1f)
                                )
                                TextButton(onClick = onDismissNotice) {
                                    Text("OK")
                                }
                            }
                        }
                    }
                }

                item {
                    Card(
                        shape = RoundedCornerShape(24.dp),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Column(modifier = Modifier.padding(16.dp)) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Devices,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.primary
                                )
                                Text("Nearby Devices", style = MaterialTheme.typography.titleMedium)
                            }
                            Spacer(modifier = Modifier.height(6.dp))
                            if (peers.isEmpty()) {
                                Text(
                                    text = if (isNativeLoaded) {
                                        "Searching local network via mDNS and UDP..."
                                    } else {
                                        "LAN discovery requires libhollowsend_ffi.so (built with Android NDK)."
                                    },
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            } else {
                                peers.forEach { peer ->
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(vertical = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.SpaceBetween
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(peer.name, style = MaterialTheme.typography.bodyLarge)
                                            val routeLabel = peer.address.ifBlank {
                                                if (peer.remoteRouteJson != null) "Remote relay" else "no address"
                                            }
                                            Text(
                                                "${peer.platform} · $routeLabel",
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant
                                            )
                                        }
                                        Row(verticalAlignment = Alignment.CenterVertically) {
                                            Button(
                                                onClick = { onSendToPeer(peer) },
                                                enabled = peer.hasReachableRoute
                                            ) {
                                                Icon(
                                                    Icons.AutoMirrored.Rounded.Send,
                                                    contentDescription = null,
                                                    modifier = Modifier.size(16.dp)
                                                )
                                                Spacer(modifier = Modifier.size(6.dp))
                                                Text("Send")
                                            }
                                            IconButton(onClick = { onRemovePeer(peer.deviceId) }) {
                                                Icon(
                                                    Icons.Rounded.Close,
                                                    contentDescription = "Remove device"
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                            Spacer(modifier = Modifier.height(12.dp))
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                OutlinedTextField(
                                    value = manualAddress,
                                    onValueChange = { manualAddress = it },
                                    label = { Text("Manual IP:port") },
                                    singleLine = true,
                                    modifier = Modifier.weight(1f)
                                )
                                OutlinedButton(
                                    onClick = {
                                        onAddManualPeer(manualAddress)
                                        manualAddress = ""
                                    },
                                    enabled = manualAddress.isNotBlank()
                                ) {
                                    Text("Add")
                                }
                            }
                        }
                    }
                }

                item {
                    Card(
                        shape = RoundedCornerShape(24.dp),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Column(modifier = Modifier.padding(16.dp)) {
                            Text("Remote Connection", style = MaterialTheme.typography.titleMedium)
                            Spacer(modifier = Modifier.height(8.dp))
                            OutlinedTextField(
                                value = inviteCode,
                                onValueChange = { inviteCode = it },
                                label = { Text("Link, code (XXXX-YYYY), or IP:port") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth()
                            )
                            Spacer(modifier = Modifier.height(10.dp))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Button(
                                    onClick = {
                                        onConnectRemote(inviteCode)
                                        inviteCode = ""
                                    },
                                    enabled = inviteCode.isNotBlank(),
                                    modifier = Modifier.weight(1f)
                                ) {
                                    Text("Connect")
                                }
                                OutlinedButton(
                                    onClick = {
                                        val granted = ContextCompat.checkSelfPermission(
                                            context,
                                            Manifest.permission.CAMERA
                                        ) == PackageManager.PERMISSION_GRANTED
                                        if (granted) {
                                            showQrScanner = true
                                        } else {
                                            cameraPermissionLauncher.launch(Manifest.permission.CAMERA)
                                        }
                                    },
                                    modifier = Modifier.weight(1f)
                                ) {
                                    Icon(
                                        Icons.Rounded.QrCodeScanner,
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp)
                                    )
                                    Spacer(modifier = Modifier.size(6.dp))
                                    Text("Scan QR")
                                }
                            }
                            Spacer(modifier = Modifier.height(6.dp))
                            Text(
                                text = if (signalingAddr.isNotBlank()) {
                                    "Signaling relay: $signalingAddr"
                                } else {
                                    "Tip: configure a signaling server in Settings for short codes and internet relay."
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                    }
                }

                item {
                    Card(
                        shape = RoundedCornerShape(24.dp),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Column(modifier = Modifier.padding(16.dp)) {
                            Text("Transfer Actions", style = MaterialTheme.typography.titleMedium)
                            Spacer(modifier = Modifier.height(8.dp))
                            Button(
                                onClick = onPickFiles,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Icon(
                                    Icons.Rounded.FolderOpen,
                                    contentDescription = null,
                                    modifier = Modifier.size(18.dp)
                                )
                                Spacer(modifier = Modifier.size(8.dp))
                                Text("Select Files to Send")
                            }
                        }
                    }
                }

                if (stagedFiles.isNotEmpty()) {
                    item {
                        Card(
                            shape = RoundedCornerShape(24.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(modifier = Modifier.padding(vertical = 8.dp)) {
                                stagedFiles.forEach { file ->
                                    StagedFileRow(
                                        file = file,
                                        onRemove = { onRemoveStagedFile(file.uri) }
                                    )
                                }
                            }
                        }
                    }
                }

                if (trustedPeers.isNotEmpty()) {
                    item {
                        Card(
                            shape = RoundedCornerShape(24.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(modifier = Modifier.padding(16.dp)) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Icon(
                                        Icons.Rounded.VerifiedUser,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.primary
                                    )
                                    Text("Trusted Devices", style = MaterialTheme.typography.titleMedium)
                                }
                                Spacer(modifier = Modifier.height(8.dp))
                                trustedPeers.forEach { tp ->
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(vertical = 4.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.SpaceBetween
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(tp.name, style = MaterialTheme.typography.bodyLarge)
                                            Text(
                                                tp.fingerprint.take(16) + "...",
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant
                                            )
                                        }
                                        TextButton(onClick = { onRevokeTrustedPeer(tp.fingerprint) }) {
                                            Text("Revoke")
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if (transfers.isNotEmpty()) {
                    item {
                        Text(
                            "Transfer Activity",
                            style = MaterialTheme.typography.titleMedium,
                            modifier = Modifier.padding(top = 4.dp)
                        )
                    }
                    items(transfers, key = { it.transferId }) { transfer ->
                        val progress = if (transfer.totalBytes > 0) {
                            (transfer.bytesTransferred.toFloat() / transfer.totalBytes.toFloat())
                                .coerceIn(0f, 1f)
                        } else {
                            1f
                        }
                        Card(
                            shape = RoundedCornerShape(20.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(modifier = Modifier.padding(14.dp)) {
                                Text(
                                    "${transfer.direction}: ${transfer.peerName}",
                                    style = MaterialTheme.typography.bodyLarge
                                )
                                Text(
                                    "${transfer.state} · ${formatBytes(transfer.bytesPerSec)}/s",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                                Spacer(modifier = Modifier.height(6.dp))
                                LinearProgressIndicator(
                                    progress = { progress },
                                    modifier = Modifier.fillMaxWidth()
                                )
                            }
                        }
                    }
                }
            }
        } else {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding)
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                if (statusMessage != null) {
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.errorContainer,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = statusMessage,
                                color = MaterialTheme.colorScheme.onErrorContainer,
                                style = MaterialTheme.typography.bodyMedium,
                                modifier = Modifier.weight(1f)
                            )
                            TextButton(onClick = onDismissStatus) {
                                Text("Dismiss")
                            }
                        }
                    }
                }

                if (noticeMessage != null) {
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = noticeMessage,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                                style = MaterialTheme.typography.bodyMedium,
                                modifier = Modifier.weight(1f)
                            )
                            TextButton(onClick = onDismissNotice) {
                                Text("OK")
                            }
                        }
                    }
                }

                Card(
                    shape = RoundedCornerShape(24.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        Text("Device Identity", style = MaterialTheme.typography.titleMedium)
                        Spacer(modifier = Modifier.height(4.dp))
                        Text(
                            text = "This name is shown on other devices when pairing or transferring files.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        Spacer(modifier = Modifier.height(10.dp))
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            OutlinedTextField(
                                value = deviceNameDraft,
                                onValueChange = { deviceNameDraft = it },
                                label = { Text("Device name") },
                                singleLine = true,
                                modifier = Modifier.weight(1f)
                            )
                            Button(
                                onClick = { onSaveDeviceName(deviceNameDraft) },
                                enabled = deviceNameDraft.isNotBlank()
                            ) {
                                Text("Save")
                            }
                        }
                    }
                }

                Card(
                    shape = RoundedCornerShape(24.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        Text("Remote Signaling / Relay", style = MaterialTheme.typography.titleMedium)
                        Spacer(modifier = Modifier.height(4.dp))
                        Text(
                            text = "Optional self-hosted signaling server (host:48730) for remote QR/link connections across networks.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        Spacer(modifier = Modifier.height(10.dp))
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            OutlinedTextField(
                                value = signalingDraft,
                                onValueChange = { signalingDraft = it },
                                label = { Text("Signaling server (host:48730)") },
                                singleLine = true,
                                modifier = Modifier.weight(1f)
                            )
                            Button(onClick = { onSaveSignalingAddr(signalingDraft) }) {
                                Text("Save")
                            }
                        }
                    }
                }

                Card(
                    shape = RoundedCornerShape(24.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        Text("Core & Security", style = MaterialTheme.typography.titleMedium)
                        Spacer(modifier = Modifier.height(8.dp))
                        Text(
                            text = "Device name: $deviceName",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        Text(
                            text = "Native FFI library loaded: $isNativeLoaded",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        if (listenPort != null) {
                            Text(
                                text = "Listening port: $listenPort",
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                        if (localFingerprint != null) {
                            Spacer(modifier = Modifier.height(4.dp))
                            Text(
                                text = "Fingerprint: $localFingerprint",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun StagedFileRow(
    file: AndroidStagedFileUi,
    onRemove: () -> Unit
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        Box(
            modifier = Modifier
                .size(48.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerHigh),
            contentAlignment = Alignment.Center
        ) {
            Icon(
                imageVector = file.kind.icon(),
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(26.dp)
            )
        }
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = file.name,
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
            Text(
                text = file.sizeBytes?.let(::formatBytes) ?: "File",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
        IconButton(onClick = onRemove) {
            Icon(
                imageVector = Icons.Rounded.Close,
                contentDescription = "Remove ${file.name}"
            )
        }
    }
}

private fun AndroidFileKind.icon(): ImageVector = when (this) {
    AndroidFileKind.Archive -> Icons.Rounded.FolderZip
    AndroidFileKind.Document -> Icons.Rounded.Description
    AndroidFileKind.Pdf -> Icons.Rounded.PictureAsPdf
    AndroidFileKind.Spreadsheet -> Icons.Rounded.TableChart
    AndroidFileKind.Presentation -> Icons.Rounded.Slideshow
    AndroidFileKind.Image -> Icons.Rounded.Image
    AndroidFileKind.Video -> Icons.Rounded.Movie
    AndroidFileKind.Audio -> Icons.Rounded.MusicNote
    AndroidFileKind.Apk -> Icons.Rounded.Android
    AndroidFileKind.Code -> Icons.Rounded.Code
    AndroidFileKind.Other -> Icons.AutoMirrored.Rounded.InsertDriveFile
}

@Composable
private fun ExpressivePillTopBar(
    title: String,
    subtitle: String?,
    showBack: Boolean,
    onBackClick: () -> Unit,
    onInviteClick: () -> Unit,
    onSettingsClick: () -> Unit
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .statusBarsPadding()
            .padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        if (showBack) {
            ExpressiveCircleButton(
                icon = Icons.AutoMirrored.Rounded.ArrowBack,
                contentDescription = "Back",
                onClick = onBackClick
            )
        }

        Surface(
            shape = CircleShape,
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            modifier = Modifier
                .weight(1f)
                .height(52.dp)
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.padding(horizontal = 20.dp)
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f)
                )
                if (subtitle != null) {
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
            }
        }

        ExpressiveCircleButton(
            icon = Icons.Rounded.QrCode2,
            contentDescription = "Generate Invitation",
            onClick = onInviteClick
        )

        ExpressiveCircleButton(
            icon = Icons.Rounded.Settings,
            contentDescription = "Settings",
            selected = showBack,
            onClick = onSettingsClick
        )
    }
}

@Composable
fun ExpressiveCircleButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    selected: Boolean = false
) {
    Surface(
        shape = CircleShape,
        color = if (selected) {
            MaterialTheme.colorScheme.primaryContainer
        } else {
            MaterialTheme.colorScheme.surfaceContainerHigh
        },
        modifier = modifier.size(52.dp)
    ) {
        IconButton(onClick = onClick) {
            Icon(
                imageVector = icon,
                contentDescription = contentDescription
            )
        }
    }
}

@Composable
private fun QrCodeBox(
    modules: List<List<Boolean>>,
    modifier: Modifier = Modifier
) {
    val sizeCount = modules.size
    Box(
        modifier = modifier
            .clip(RoundedCornerShape(16.dp))
            .background(Color.White)
            .padding(10.dp)
    ) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            if (sizeCount == 0) return@Canvas
            val cell = size.width / sizeCount
            for (y in 0 until sizeCount) {
                val row = modules[y]
                for (x in row.indices) {
                    if (row[x]) {
                        drawRect(
                            color = Color(0xFF111318),
                            topLeft = Offset(x * cell, y * cell),
                            size = Size(cell + 0.5f, cell + 0.5f)
                        )
                    }
                }
            }
        }
    }
}

private fun formatBytes(bytes: Long): String {
    if (bytes < 1024) return "$bytes B"
    if (bytes < 1024 * 1024) return "${bytes / 1024} KB"
    return String.format("%.1f MB", bytes / (1024.0 * 1024.0))
}
