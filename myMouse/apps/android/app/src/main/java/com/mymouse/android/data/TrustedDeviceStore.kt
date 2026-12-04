package com.mymouse.android.data

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

/**
 * Local trusted device storage. Uses SharedPreferences + JSON.
 *
 * Persistence is fail-closed:
 *  - a corrupt document yields an empty list instead of throwing,
 *  - one malformed entry is skipped without discarding the other devices,
 *  - a missing/non-boolean capability is never treated as granted,
 *  - writes are committed synchronously (atomic) and a failed commit is raised.
 */
class TrustedDeviceStore(context: Context) : TrustedDeviceSink {
    private val prefs = context.getSharedPreferences("mymouse_trust_store", Context.MODE_PRIVATE)

    fun list(): List<TrustedDevice> {
        val raw = prefs.getString(KEY_DEVICES, "[]") ?: "[]"
        return TrustStoreCodec.decode(raw)
    }

    /**
     * Add or replace the trusted-device entry keyed by `device.deviceId`.
     *
     * Called ONLY after a host `PairApprove` on the pinned mutual-TLS session
     * (see [PairingApproval]); never before approval, never on reject/error.
     * Revocation uses [revoke].
     */
    override fun upsert(device: TrustedDevice) {
        val devices = list().filterNot { it.deviceId == device.deviceId } + device
        save(devices)
    }

    fun revoke(deviceId: String) {
        save(list().filterNot { it.deviceId == deviceId })
    }

    fun get(deviceId: String): TrustedDevice? = list().firstOrNull { it.deviceId == deviceId }

    private fun save(devices: List<TrustedDevice>) {
        val committed = prefs.edit()
            .putString(KEY_DEVICES, TrustStoreCodec.encode(devices))
            .commit()
        check(committed) { "failed to persist trusted device store" }
    }

    companion object {
        private const val KEY_DEVICES = "trusted_devices"
    }
}

/**
 * Pure JSON codec, kept separate from [TrustedDeviceStore] so the fail-closed
 * rules are unit-testable without an Android device.
 */
internal object TrustStoreCodec {

    /** Mirrors the backend trust model: exact ids only, no sanitisation. */
    fun isValidDeviceId(id: String): Boolean =
        id.isNotEmpty() &&
            id.length <= 128 &&
            id.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '_' || it == '-' }

    /**
     * Decode a stored document. A corrupt top-level document yields an empty
     * list. Entries are decoded one by one; only malformed entries are dropped.
     */
    fun decode(raw: String): List<TrustedDevice> {
        val arr = runCatching { JSONArray(raw) }.getOrNull() ?: return emptyList()
        return (0 until arr.length())
            .mapNotNull { idx -> runCatching { fromJson(arr.getJSONObject(idx)) }.getOrNull() }
            .sortedBy { it.name }
    }

    fun encode(devices: List<TrustedDevice>): String {
        val arr = JSONArray()
        devices.forEach { arr.put(toJson(it)) }
        return arr.toString()
    }

    fun fromJson(o: JSONObject): TrustedDevice {
        val id = o.opt("deviceId") as? String ?: throw IllegalArgumentException("deviceId must be a string")
        require(isValidDeviceId(id)) { "invalid device id" }
        val caps = when (val value = o.opt("capabilities")) {
            null -> JSONObject()
            is JSONObject -> value
            else -> throw IllegalArgumentException("capabilities must be an object")
        }
        val fingerprint = if (o.has("fingerprint") && !o.isNull("fingerprint")) {
            val raw = o.opt("fingerprint") as? String
                ?: throw IllegalArgumentException("fingerprint must be a string")
            raw.trim().takeIf { it.isNotEmpty() }
        } else {
            null
        }
        return TrustedDevice(
            deviceId = id,
            name = o.optString("name", "").trim().takeIf { it.isNotEmpty() } ?: id,
            fingerprint = fingerprint,
            pairedAtUnixMs = o.optLong("pairedAtUnixMs", 0L),
            capabilities = Capabilities(
                input = caps.strictBoolean("input"),
                clipboard = caps.strictBoolean("clipboard"),
                files = caps.strictBoolean("files"),
                screen = caps.strictBoolean("screen"),
            ),
        )
    }

    fun toJson(d: TrustedDevice): JSONObject = JSONObject().apply {
        put("deviceId", d.deviceId)
        put("name", d.name)
        put("fingerprint", d.fingerprint)
        put("pairedAtUnixMs", d.pairedAtUnixMs)
        put("capabilities", JSONObject().apply {
            put("input", d.capabilities.input)
            put("clipboard", d.capabilities.clipboard)
            put("files", d.capabilities.files)
            put("screen", d.capabilities.screen)
        })
    }

    /** Only a real JSON boolean `true` counts as granted. */
    private fun JSONObject.strictBoolean(key: String): Boolean = opt(key) == true
}
