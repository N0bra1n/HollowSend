package com.nobrain.hollowsend.core

/**
 * Thin JNI bridge to the shared Rust core (`libhollowsend_ffi.so`).
 * All networking, cryptography, discovery, and transfer logic lives in Rust.
 */
object HollowSendBridge {
    val isNativeLoaded: Boolean = try {
        System.loadLibrary("hollowsend_ffi")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    external fun nativeCoreVersion(): String
    external fun nativeStartNode(deviceName: String, downloadDir: String, listenPort: Int): Int
    external fun nativePollEventsJson(): String
    external fun nativeRespondToTransfer(transferId: String, accept: Boolean): Boolean
    external fun nativeSendFilesJson(peerAddr: String, peerName: String, filesJson: String): String?
    external fun nativeSendFilesCandidatesJson(
        peerAddrsJson: String,
        peerName: String,
        filesJson: String
    ): String?
    external fun nativeSendFilesWithRouteJson(
        peerAddrsJson: String,
        remoteRouteJson: String,
        peerName: String,
        filesJson: String
    ): String
    external fun nativeStopNode()
    external fun nativeGetLocalDeviceInfoJson(): String
    external fun nativeSetDeviceName(deviceName: String): Boolean
    external fun nativeGenerateRemoteInviteJson(): String
    external fun nativeGenerateRemoteInviteWithSignalingJson(signalingAddr: String): String
    external fun nativeListTrustedPeersJson(): String
    external fun nativeListRememberedRemotePeersJson(): String
    external fun nativeRevokeTrustedPeer(fingerprint: String): Boolean
    external fun nativeTrustPeerJson(deviceJson: String): Boolean
    external fun nativeParseRemoteTargetJson(input: String): String?
    external fun nativeConnectRemoteTargetJson(input: String, signalingAddr: String): String
    external fun nativeRequestPairJson(peerAddr: String): String?
    external fun nativeRequestPairCandidatesJson(peerAddrsJson: String): String?
    external fun nativeRespondToPair(requestId: String, accept: Boolean): Boolean
}
