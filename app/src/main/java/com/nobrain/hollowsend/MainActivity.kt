package com.nobrain.hollowsend

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.core.content.ContextCompat
import com.nobrain.hollowsend.core.HollowSendBridge
import com.nobrain.hollowsend.service.HollowSendTransferService
import com.nobrain.hollowsend.ui.HollowSendScreen
import com.nobrain.hollowsend.ui.HollowSendViewModel
import com.nobrain.hollowsend.ui.theme.HollowSendTheme
import java.io.File

class MainActivity : ComponentActivity() {

    private val viewModel: HollowSendViewModel by viewModels()

    private val pickFilesLauncher = registerForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        viewModel.stageIncomingUris(uris, contentResolver)
    }

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { /* Notification permission is optional; foreground service still runs */ }

    private val localNetworkPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        if (granted) {
            startCoreAndService()
        } else {
            viewModel.reportStatus(
                "Local network access is required to find and connect to devices on your Wi-Fi. " +
                    "Allow Nearby devices for HollowSend in system settings."
            )
        }
    }

    private var coreStartRequested = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        viewModel.attachPreferences(getSharedPreferences("hollowsend_prefs", MODE_PRIVATE))
        handleShareIntent(intent)
        requestNotificationPermissionIfNeeded()
        ensureLocalNetworkAccessAndStart()

        setContent {
            HollowSendTheme {
                HollowSendScreen(
                    isNativeLoaded = HollowSendBridge.isNativeLoaded,
                    listenPort = viewModel.listenPort,
                    deviceName = viewModel.deviceName,
                    signalingAddr = viewModel.signalingAddr,
                    localFingerprint = viewModel.localFingerprint,
                    stagedFiles = viewModel.stagedFiles,
                    peers = viewModel.peers,
                    trustedPeers = viewModel.trustedPeers,
                    transfers = viewModel.transfers,
                    pendingPair = viewModel.pendingPair,
                    pendingOffer = viewModel.pendingOffer,
                    generatedInvite = viewModel.generatedInvite,
                    statusMessage = viewModel.statusMessage,
                    noticeMessage = viewModel.noticeMessage,
                    onPickFiles = { pickFilesLauncher.launch(arrayOf("*/*")) },
                    onRemoveStagedFile = { uri -> viewModel.removeStagedFile(uri) },
                    onAddManualPeer = { viewModel.addManualPeer(it) },
                    onConnectRemote = { viewModel.connectRemoteTarget(it) },
                    onRemovePeer = { id -> viewModel.removePeer(id) },
                    onSendToPeer = { peer ->
                        viewModel.sendStagedFilesToPeer(peer, contentResolver, cacheDir)
                    },
                    onRespondPair = { accept -> viewModel.respondToPair(accept) },
                    onRespondOffer = { accept -> viewModel.respondToOffer(accept) },
                    onGenerateInvite = { viewModel.generateRemoteInvite() },
                    onDismissInvite = { viewModel.dismissRemoteInvite() },
                    onRevokeTrustedPeer = { fp -> viewModel.revokeTrustedPeer(fp) },
                    onSaveDeviceName = { name -> viewModel.updateDeviceName(name) },
                    onSaveSignalingAddr = { addr -> viewModel.updateSignalingAddr(addr) },
                    onDismissStatus = { viewModel.clearStatusMessage() },
                    onDismissNotice = { viewModel.clearNoticeMessage() },
                    onReportError = { msg -> viewModel.reportStatus(msg) }
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        // Start once local network access is available, including after granting it in Settings.
        if (hasLocalNetworkPermission()) {
            startCoreAndService()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleShareIntent(intent)
    }

    private fun hasLocalNetworkPermission(): Boolean {
        if (Build.VERSION.SDK_INT < 37) return true
        return ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.ACCESS_LOCAL_NETWORK
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun ensureLocalNetworkAccessAndStart() {
        if (!HollowSendBridge.isNativeLoaded) return
        if (hasLocalNetworkPermission()) {
            startCoreAndService()
        } else if (Build.VERSION.SDK_INT >= 37) {
            localNetworkPermissionLauncher.launch(Manifest.permission.ACCESS_LOCAL_NETWORK)
        }
    }

    private fun startCoreAndService() {
        if (!HollowSendBridge.isNativeLoaded || coreStartRequested) return
        coreStartRequested = true
        val downloadDir = File(
            getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: filesDir,
            "HollowSend"
        )
        viewModel.startCoreIfAvailable(downloadDir)
        ContextCompat.startForegroundService(
            this,
            Intent(this, HollowSendTransferService::class.java)
        )
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
    }

    private fun handleShareIntent(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_VIEW -> {
                val link = intent.dataString
                if (!link.isNullOrBlank()) {
                    viewModel.addManualPeer(link)
                }
            }
            Intent.ACTION_SEND -> {
                val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (uri != null) {
                    viewModel.stageIncomingUris(listOf(uri), contentResolver)
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val uris = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
                if (!uris.isNullOrEmpty()) {
                    viewModel.stageIncomingUris(uris, contentResolver)
                }
            }
        }
    }
}
