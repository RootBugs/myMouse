package com.mymouse.android.data

/**
 * Per-device capability grants.
 *
 * The default is deny-all: a capability missing from a stored entry (or from a
 * malformed entry) must never be inferred as granted. A new pairing that wants
 * the full set must ask for [all] explicitly.
 */
data class Capabilities(
    val input: Boolean = false,
    val clipboard: Boolean = false,
    val files: Boolean = false,
    val screen: Boolean = false,
) {
    companion object {
        /** Explicit full grant for a newly approved pairing; never a parse fallback. */
        fun all(): Capabilities = Capabilities(
            input = true,
            clipboard = true,
            files = true,
            screen = true,
        )
    }
}

data class TrustedDevice(
    val deviceId: String,
    val name: String,
    val capabilities: Capabilities = Capabilities(),
    val fingerprint: String? = null,
    val pairedAtUnixMs: Long = System.currentTimeMillis(),
)

data class PairingSessionUiState(
    val hostDeviceId: String = "",
    val code: String = "",
    val approved: Boolean = false,
    val message: String = "",
)
