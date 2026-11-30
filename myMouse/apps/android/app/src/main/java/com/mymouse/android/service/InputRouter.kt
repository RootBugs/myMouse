package com.mymouse.android.service

import android.content.Context
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import com.mymouse.android.bridge.InputEventCodec
import com.mymouse.android.bridge.InputEventDecodeException
import com.mymouse.android.bridge.WireProtocol
import com.mymouse.android.data.TrustedDevice

/**
 * Security gate in front of accessibility injection. No input is injected
 * unless it arrives from the currently authorized pinned session, that peer is
 * still trusted, the fingerprint matches the stored pin, the per-device
 * capability is enabled, the live global toggle is on, `target` equals this
 * device's local id, the user has enabled the accessibility service, a rate
 * limiter permits it, and panic is not active. Panic disable is sticky and
 * requires an explicit user action to clear.
 *
 * C4: authorization is never trusted from cache. `isAuthorized` re-checks
 * trust (device still in the trust store), fingerprint (session pin == stored
 * pin == authorized pin), and per-device capabilities on every call, and
 * revocation clears cached authorization and cancels in-flight gestures.
 */
object InputRouter {
    private const val TAG = "MyMouseInput"
    private const val MAX_PER_SECOND = 60
    private const val BURST = 8
    private const val SETTINGS_PREFS = "mymouse_settings"

    /** Per-device capability rechecked by [isAuthorized]; maps to a trusted flag + live global toggle. */
    enum class Capability(val prefKey: String) {
        INPUT("cap_input"),
        CLIPBOARD("cap_clipboard"),
        FILES("cap_files"),
        SCREEN("cap_screen"),
    }

    /** Supplies the current trusted-device record; null when not trusted. Wired by MyMouseApp. */
    fun interface TrustSource {
        fun device(peerId: String): TrustedDevice?
    }

    @Volatile
    var trustSource: TrustSource? = null

    /** Android local device id; when null it is read from ANDROID_ID, falling back to "android-device". */
    @Volatile
    var localDeviceId: String? = null

    /** Application context for reading live global toggles when no service is bound. Wired by MyMouseApp. */
    @Volatile
    var preferencesContext: Context? = null

    @Volatile
    private var authorizedPeer: String? = null

    @Volatile
    private var authorizedFingerprint: String? = null

    @Volatile
    private var panicDisabled = false

    @Volatile
    private var panicReason = ""

    @Volatile
    var boundService: MyMouseAccessibilityService? = null

    private val rateLock = Any()
    private var tokens = BURST.toDouble()
    private var lastRefillMs = SystemClock.elapsedRealtime()

    val isPanicDisabled: Boolean get() = panicDisabled
    val panicReasonText: String get() = panicReason

    fun authorize(peerId: String, fingerprint: String) {
        synchronized(this) {
            authorizedPeer = peerId
            authorizedFingerprint = fingerprint
        }
        Log.i(TAG, "Input authorized for pinned peer $peerId")
    }

    fun revoke(peerId: String? = null) {
        synchronized(this) {
            if (peerId == null || peerId == authorizedPeer) {
                authorizedPeer = null
                authorizedFingerprint = null
            }
        }
        // C4: a revoked peer must not keep an in-flight gesture alive.
        boundService?.cancelPendingGesture()
    }

    /** Panic path: immediately stop accepting input; clearing needs explicit user action. */
    fun panicDisable(reason: String) {
        panicReason = reason
        panicDisabled = true
        revoke()
        boundService?.cancelPendingGesture()
        Log.w(TAG, "PANIC disable: $reason")
    }

    fun clearPanic() {
        panicDisabled = false
        panicReason = ""
        Log.i(TAG, "Panic cleared by explicit user action")
    }

    /**
     * Called when a live capability toggle changes (Settings, per-device caps).
     * Authorization is re-read on every event; this additionally drops any
     * in-flight gesture when input is no longer allowed for the current peer.
     */
    fun onCapabilitiesChanged() {
        val peer = authorizedPeer
        val fingerprint = authorizedFingerprint
        if (peer == null || fingerprint == null || !isAuthorized(peer, fingerprint)) {
            boundService?.cancelPendingGesture()
        }
    }

    /**
     * H1/C4: re-check live authorization. Fails closed.
     *  - panic not active
     *  - [peerId] == the currently authorized peer
     *  - [fingerprint] matches the authorized pin (constant time)
     *  - peer is still trusted in the trust store
     *  - stored fingerprint matches [fingerprint] (constant time) and the authorized pin
     *  - per-device [capability] is enabled AND the live global toggle is on
     */
    fun isAuthorized(
        peerId: String,
        fingerprint: String,
        capability: Capability = Capability.INPUT,
    ): Boolean {
        if (panicDisabled) return false
        if (peerId.isBlank() || fingerprint.isBlank()) return false
        // Fields are @Volatile; reads are atomic. Revocation also re-checks trust below.
        val expectedPeer = authorizedPeer ?: return false
        val expectedFingerprint = authorizedFingerprint ?: return false
        if (peerId != expectedPeer) return false
        if (!WireProtocol.constantTimeEquals(fingerprint, expectedFingerprint)) return false

        // Recheck trust + stored pin + per-device capability live (never trust cache alone).
        val pinned = trustSource?.device(peerId)?.fingerprint ?: return false
        if (!WireProtocol.constantTimeEquals(pinned, expectedFingerprint)) return false
        return isCapabilityAllowed(peerId, fingerprint, capability)
    }

    /**
     * H1: effective per-device capability, re-read live. Trusted device must
     * still exist, pin must match, per-device capability must be on, AND the
     * live global toggle must be on. Fails closed. Independent of injection
     * panic/authorized-session state (used by input, file and screen paths).
     */
    fun isCapabilityAllowed(peerId: String, fingerprint: String, capability: Capability): Boolean {
        if (peerId.isBlank() || fingerprint.isBlank()) return false
        val device = trustSource?.device(peerId) ?: return false
        val pinned = device.fingerprint ?: return false
        if (!WireProtocol.constantTimeEquals(fingerprint, pinned)) return false
        if (!deviceCapability(device, capability)) return false
        if (!globalCapability(capability.prefKey, default = true)) return false
        return true
    }

    private fun deviceCapability(device: TrustedDevice, capability: Capability): Boolean = when (capability) {
        Capability.INPUT -> device.capabilities.input
        Capability.CLIPBOARD -> device.capabilities.clipboard
        Capability.FILES -> device.capabilities.files
        Capability.SCREEN -> device.capabilities.screen
    }

    /** Read a live global toggle; default when no context is available. */
    fun globalCapability(key: String, default: Boolean): Boolean {
        val context = preferencesContext ?: boundService ?: return default
        return context.getSharedPreferences(SETTINGS_PREFS, Context.MODE_PRIVATE).getBoolean(key, default)
    }

    private fun tryAcquire(): Boolean = synchronized(rateLock) {
        val now = SystemClock.elapsedRealtime()
        val elapsed = (now - lastRefillMs).coerceAtLeast(0)
        lastRefillMs = now
        tokens = (tokens + elapsed * MAX_PER_SECOND / 1000.0).coerceAtMost(BURST.toDouble())
        if (tokens >= 1.0) {
            tokens -= 1.0
            true
        } else {
            false
        }
    }

    /** Called from the TLS reader; performs decode and every safety check. */
    fun onHostInput(target: String, payload: ByteArray, fingerprint: String) {
        if (panicDisabled) {
            Log.w(TAG, "Panic active ($panicReason); discarding input for $target")
            return
        }
        // C3: backend only injects when target == local device id; honor it here too.
        if (target.isBlank() || target != effectiveLocalDeviceId()) {
            Log.w(TAG, "Input target '$target' is not this device; discarding")
            return
        }
        val peer = authorizedPeer
        if (peer == null) {
            Log.w(TAG, "No authorized pinned session; discarding input")
            return
        }
        // C4: recheck trust + fingerprint + per-device capability + live toggles.
        if (!isAuthorized(peer, fingerprint, Capability.INPUT)) {
            Log.w(TAG, "Input not authorized (trust/fingerprint/capability); discarding")
            return
        }
        val event = try {
            InputEventCodec.decode(payload)
        } catch (e: InputEventDecodeException) {
            Log.w(TAG, "Rejected malformed input: ${e.message}")
            return
        }
        if (!tryAcquire()) {
            Log.w(TAG, "Input rate limit exceeded; discarding")
            return
        }
        val service = boundService
        if (service == null) {
            Log.w(TAG, "Accessibility service not enabled; discarding input")
            return
        }
        service.injectAuthorized(event)
    }

    /** This device's local id: explicit override, else ANDROID_ID, else "android-device". */
    fun effectiveLocalDeviceId(): String {
        localDeviceId?.takeIf { it.isNotBlank() }?.let { return it }
        val fromService = boundService?.let { service ->
            runCatching { Settings.Secure.getString(service.contentResolver, Settings.Secure.ANDROID_ID) }.getOrNull()
        }?.takeIf { it.isNotBlank() }
        return fromService ?: "android-device"
    }
}
