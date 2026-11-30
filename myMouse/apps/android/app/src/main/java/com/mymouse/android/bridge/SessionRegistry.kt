package com.mymouse.android.bridge

import com.mymouse.android.service.InputRouter

/** The one live pinned session; UI reads it instead of pretending to be connected. */
object SessionRegistry {
    @Volatile
    var current: BridgeSession? = null
        private set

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
