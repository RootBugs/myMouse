package com.mymouse.android.data

/**
 * C2 no self-grant + A1 post-approval persistence.
 *
 * A local [TrustedDevice] is persisted ONLY after a host `PairApprove` has been
 * received over the already-authenticated pinned mutual-TLS connection (the
 * host ran `approvePairing`; host approval remains authoritative). NOTHING is
 * persisted before `PairApprove`, and `PairReject`, errors, timeouts, or any
 * pre-approval state never reach this code. There is no auto-approve and no
 * self-grant: this object never creates trust on its own, it only maps a
 * verified approval into a [TrustedDevice] and hands it to a [TrustedDeviceSink]
 * (e.g. [TrustedDeviceStore.upsert]).
 */
object PairingApproval {

    /**
     * Capabilities assigned to a newly approved pairing.
     *
     * This is an explicit full grant for the pairing path. Parsing a stored
     * device still defaults to deny-all ([Capabilities] defaults), so a missing
     * or malformed capability field never widens access.
     */
    fun currentCapabilities(): Capabilities = Capabilities.all()

    /**
     * Map a verified host approval into a [TrustedDevice].
     *
     * @param peerId verified host peer id (from the host `Hello` / pinned session).
     * @param peerName host device name if available; falls back to [peerId].
     * @param pinnedFingerprint SHA-256 (lowercase hex) of the pinned server
     *   certificate verified on this connection.
     * @param capabilities per-device capabilities; defaults to current local defaults.
     * @param nowUnixMs pairing timestamp.
     */
    fun trustedDeviceFromApproval(
        peerId: String,
        peerName: String?,
        pinnedFingerprint: String,
        capabilities: Capabilities = currentCapabilities(),
        nowUnixMs: Long = System.currentTimeMillis(),
    ): TrustedDevice {
        val verifiedPeerId = peerId.trim()
        require(verifiedPeerId.isNotEmpty()) { "verified host peer id is required" }
        val fingerprint = pinnedFingerprint.trim()
        require(fingerprint.isNotEmpty()) { "pinned SHA-256 server-certificate fingerprint is required" }
        val name = peerName?.trim()?.takeIf { it.isNotEmpty() } ?: verifiedPeerId
        return TrustedDevice(
            deviceId = verifiedPeerId,
            name = name,
            capabilities = capabilities,
            fingerprint = fingerprint,
            pairedAtUnixMs = nowUnixMs,
        )
    }

    /**
     * Persist exactly once, ONLY after `PairApprove`. Call this solely on the
     * success path of a completed pairing; never on reject/error/timeout.
     * Returns the persisted [TrustedDevice].
     */
    fun persistApprovedPairing(
        sink: TrustedDeviceSink,
        peerId: String,
        peerName: String?,
        pinnedFingerprint: String,
        capabilities: Capabilities = currentCapabilities(),
        nowUnixMs: Long = System.currentTimeMillis(),
    ): TrustedDevice {
        val device = trustedDeviceFromApproval(
            peerId = peerId,
            peerName = peerName,
            pinnedFingerprint = pinnedFingerprint,
            capabilities = capabilities,
            nowUnixMs = nowUnixMs,
        )
        sink.upsert(device)
        return device
    }
}

/** Persistence sink for a trusted device; [TrustedDeviceStore] implements it. */
fun interface TrustedDeviceSink {
    /** Add or replace the trusted-device entry keyed by `device.deviceId`. */
    fun upsert(device: TrustedDevice)
}
