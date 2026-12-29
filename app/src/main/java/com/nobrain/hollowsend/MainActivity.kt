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
        viewModel.stageIncomingUris(uris)
    }

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { /* Notification permission is optional; foreground service still runs */ }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        handleShareIntent(intent)
        requestNotificationPermissionIfNeeded()

        if (HollowSendBridge.isNativeLoaded) {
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

        setContent {
            HollowSendTheme {
                HollowSendScreen(
                    isNativeLoaded = HollowSendBridge.isNativeLoaded,
                    listenPort = viewModel.listenPort,
                    sharedUris = viewModel.stagedUris,
                    peers = viewModel.peers,
                    trustedPeers = viewModel.trustedPeers,
                    transfers = viewModel.transfers,
                    pendingPair = viewModel.pendingPair,
                    pendingOffer = viewModel.pendingOffer,
                    generatedInvite = viewModel.generatedInvite,
                    statusMessage = viewModel.statusMessage,
                    onPickFiles = { pickFilesLauncher.launch(arrayOf("*/*")) },
                    onAddManualPeer = { viewModel.addManualPeer(it) },
                    onRemovePeer = { id -> viewModel.removePeer(id) },
                    onSendToPeer = { peer ->
                        viewModel.sendStagedFilesToPeer(peer, contentResolver, cacheDir)
                    },
                    onRespondPair = { accept -> viewModel.respondToPair(accept) },
                    onRespondOffer = { accept -> viewModel.respondToOffer(accept) },
                    onGenerateInvite = { viewModel.generateRemoteInvite() },
                    onDismissInvite = { viewModel.dismissRemoteInvite() },
                    onRevokeTrustedPeer = { fp -> viewModel.revokeTrustedPeer(fp) }
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleShareIntent(intent)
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
                    viewModel.stageIncomingUris(listOf(uri))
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
                    viewModel.stageIncomingUris(uris)
                }
            }
        }
    }
}
