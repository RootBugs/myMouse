package com.mymouse.android.bridge

import com.mymouse.android.service.InputRouter

/** The one live pinned session; UI reads it instead of pretending to be connected. */
object SessionRegistry {
    @Volatile
    var current: BridgeSession? = null
        private set

    /**
     * P2-16 (protocol v3): strictly increasing sequence for every InputEvent
     * sent from this process. Lives here, not in an Activity, because the
     * session (and the receiver's per-connection high-water mark) survives
     * activity recreation — a counter reset to 1 would be rejected as a
     * replay. Process restart is safe: the TCP connection also dies, the
     * receiver drops its window, and a fresh connection accepts any start.
     */
    private val inputSeq = java.util.concurrent.atomic.AtomicLong(0)

    /** Next anti-replay sequence for an outbound input frame (first is 1). */
    fun nextInputSeq(): Long = inputSeq.incrementAndGet()

    fun install(session: BridgeSession) {
        current?.close()
        current = session
        session.addCloseListener {
            if (current === session) {
                current = null
                InputRouter.revoke(session.peerId)
            }
        }
        InputRouter.authorize(session.peerId, session.fingerprint)
    }

    /**
     * C4: revoking trust must not leave a live session or cached authorization.
     * Close the pinned session for [deviceId] (and any current session), clear
     * `current`, revoke cached InputRouter authorization, and cancel any
     * in-flight gesture. Idempotent.
     */
    fun revoke(deviceId: String) {
        val session = current
        // Clear `current` first so the close listener cannot re-authorize.
        current = null
        // Close the pinned session for the revoked peer.
        if (session != null && session.peerId == deviceId) {
            session.close()
        }
        InputRouter.revoke(deviceId)
    }

    fun clear() {
        current?.close()
        current = null
        InputRouter.revoke()
    }
}
