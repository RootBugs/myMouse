package com.mymouse.android.ui

import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.appcompat.app.AppCompatActivity
import androidx.lifecycle.lifecycleScope
import com.mymouse.android.MyMouseApp
import com.mymouse.android.data.PairingApproval
import com.google.zxing.integration.android.IntentIntegrator
import com.mymouse.android.bridge.BridgeConnectRequest
import com.mymouse.android.bridge.BridgeProvider
import com.mymouse.android.bridge.DEFAULT_MYMOUSE_PORT
import com.mymouse.android.bridge.PinnedTlsBridge
import com.mymouse.android.bridge.SessionRegistry
import com.mymouse.android.databinding.ActivityPairingBinding
import kotlinx.coroutines.launch

class PairingActivity : AppCompatActivity() {
    private lateinit var binding: ActivityPairingBinding
    private val bridge = BridgeProvider.get()
    private var pendingCode: String? = null
    private var pendingHostId: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        binding = ActivityPairingBinding.inflate(layoutInflater)
        setContentView(binding.root)

        if (bridge.implementationName().startsWith("STUB")) {
            binding.pairingResult.text =
                "Network pairing is unavailable: ${bridge.implementationName()}. No trust entry was created."
        }

        binding.btnScanQr.setOnClickListener {
            IntentIntegrator(this)
                .setDesiredBarcodeFormats(IntentIntegrator.QR_CODE)
                .setPrompt("Scan myMouse pairing QR")
                .setBeepEnabled(false)
                .initiateScan()
        }

        binding.btnSubmitCode.setOnClickListener {
            val code = binding.codeInput.text?.toString()?.trim().orEmpty()
            val hostId = binding.hostIdInput.text?.toString()?.trim().orEmpty()
            if (!validCode(code) || hostId.isBlank()) {
                binding.pairingResult.text = "Enter a 6-digit code and host device id."
                return@setOnClickListener
            }
            pendingCode = code
            pendingHostId = hostId
            binding.pairingResult.text =
                "Code captured. Enter the host address, port and certificate SHA-256 fingerprint, then connect to pair."
        }

        binding.btnApprove.setOnClickListener { startPairing() }

        intent.getStringExtra(EXTRA_PAIRING_URI)?.let { handleUri(it) }
    }

    private fun startPairing() {
        val code = pendingCode ?: binding.codeInput.text?.toString()?.trim().orEmpty()
        val hostId = pendingHostId ?: binding.hostIdInput.text?.toString()?.trim().orEmpty()
        val address = binding.hostAddressInput.text?.toString()?.trim().orEmpty()
        val port = binding.hostPortInput.text?.toString()?.trim()?.toIntOrNull() ?: DEFAULT_MYMOUSE_PORT
        val rawFingerprint = binding.fingerprintInput.text?.toString()?.trim().orEmpty()
        val fingerprint = bridge.normalizeFingerprint(rawFingerprint)

        if (!validCode(code) || hostId.isBlank() || address.isBlank()) {
            binding.pairingResult.text = "Fill in code, host id and host address before pairing."
            return
        }
        if (fingerprint == null) {
            binding.pairingResult.text =
                "A valid 64-hex SHA-256 certificate fingerprint is required. No connection was attempted."
            return
        }
        pendingCode = code
        pendingHostId = hostId
        val localId = Settings.Secure.getString(contentResolver, Settings.Secure.ANDROID_ID)
            ?.takeIf { it.isNotBlank() } ?: "android-device"
        val localName = Build.MODEL.takeIf { it.isNotBlank() } ?: "Android"

        // C1: this device's persisted client-cert SHA-256 DER fingerprint.
        // It is what the host must bind + pin in its pairing session.
        val deviceFingerprint = (bridge as? PinnedTlsBridge)?.deviceClientCertFingerprint()

        // C2 no self-grant: pairing code MUST come from host `pairingUri`, and
        // host `approvePairing(code, peerId=localId, fingerprint=deviceFingerprint, verified=true)`
        // must run before we can receive `PairApprove`. We do NOT self-verify or
        // self-approve; nothing is persisted before `PairApprove`; a local
        // trusted entry is written only after `PairApprove`, and host approval
        // remains authoritative (no self-grant).
        //   host pairingUri(peerId=localId, fingerprint=deviceFingerprint)
        //     -> mymouse://pair?code=<code>&id=<hostId>
        //   host approvePairing(code, localId, deviceFingerprint, verified=true)
        // Drive those host calls (out-of-band full-fingerprint verification) before connecting.
        binding.pairingResult.text = buildString {
            append("Connecting to $address:$port over pinned mutual TLS... ")
            append("This device id=$localId; client-cert SHA-256=${deviceFingerprint ?: "unavailable"}. ")
            append("Host must register + approve THIS device's fingerprint (pairingUri + approvePairing).")
        }

        lifecycleScope.launch {
            try {
                val session = bridge.connectAndPair(
                    BridgeConnectRequest(
                        host = address,
                        port = port,
                        peerId = hostId,
                        peerName = "Paired host ($hostId)",
                        pinnedFingerprint = fingerprint,
                        pairingCode = code,
                        deviceId = localId,
                        deviceName = localName,
                    )
                )
                // A1 + C2 no self-grant: host approval is authoritative. Only NOW —
                // after `PairApprove` received on the already-authenticated pinned
                // mutual-TLS session (host ran `approvePairing`) — persist a local
                // trusted-device entry. Nothing is persisted before `PairApprove`;
                // `PairReject`/errors/timeouts never reach here; no auto-approve.
                val trustedDevice = PairingApproval.persistApprovedPairing(
                    sink = (application as MyMouseApp).trustStore,
                    peerId = session.peerId,
                    peerName = session.peerName,
                    pinnedFingerprint = session.fingerprint,
                )
                // Install the live session only after trusted entry is stored.
                SessionRegistry.install(session)
                binding.pairingResult.text =
                    "Paired with ${trustedDevice.name} (${trustedDevice.deviceId}) over pinned mutual TLS (${bridge.implementationName()}). " +
                        "Host approved (pairingUri + approvePairing); local trusted device saved. " +
                        "Pinned server SHA-256 ${trustedDevice.fingerprint}. This device client-cert SHA-256=${deviceFingerprint ?: "unavailable"}."
            } catch (e: Exception) {
                SessionRegistry.clear()
                binding.pairingResult.text =
                    "Pairing failed (no trust entry stored; no self-grant): ${e.javaClass.simpleName}: ${e.message}"
            }
        }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: android.content.Intent?) {
        val result = IntentIntegrator.parseActivityResult(requestCode, resultCode, data)
        if (result != null) {
            val contents = result.contents ?: return
            handleUri(contents)
            return
        }
        super.onActivityResult(requestCode, resultCode, data)
    }

    private fun handleUri(raw: String) {
        val parsed = bridge.parsePairingUri(raw)
        if (parsed == null) {
            binding.pairingResult.text = "Unsupported QR payload: $raw"
            return
        }
        val (code, id) = parsed
        binding.codeInput.setText(code)
        binding.hostIdInput.setText(id)
        pendingCode = code
        pendingHostId = id

        // Android-side deep-link hints; ignored by the Rust pairing_uri() parser.
        val uri = Uri.parse(raw)
        if (uri.scheme != "mymouse" || uri.host != "pair") {
            binding.pairingResult.text = "QR payload is not a myMouse pairing URI."
            return
        }
        uri.getQueryParameter("addr")?.let { binding.hostAddressInput.setText(it) }
        uri.getQueryParameter("port")?.toIntOrNull()?.let { binding.hostPortInput.setText(it.toString()) }
        uri.getQueryParameter("fp")?.let { binding.fingerprintInput.setText(it) }
        binding.pairingResult.text =
            "QR parsed for host $id. Verify the fingerprint on the host, then connect to pair."
    }

    private fun validCode(code: String): Boolean =
        code.length == 6 && code.all { it in '0'..'9' }

    companion object {
        const val EXTRA_PAIRING_URI = "pairing_uri"
    }
}
