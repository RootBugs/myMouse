package com.mymouse.android.bridge

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.conscrypt.Conscrypt
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.net.Socket
import java.net.SocketException
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.Principal
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.Security
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import java.util.concurrent.CopyOnWriteArrayList
import javax.net.ssl.KeyManager
import javax.net.ssl.SNIHostName
import javax.net.ssl.SNIServerName
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.TrustManager
import javax.net.ssl.X509KeyManager
import javax.net.ssl.X509TrustManager
import javax.security.auth.x500.X500Principal

/** Fingerprint rules shared with `shared/android-bridge/src/transport.rs`. */
object Fingerprints {
    /** Accepts colon/space/hyphen separated uppercase hex; emits 64 lowercase hex chars. */
    fun normalize(value: String): String? {
        val digits = value.filterNot { c -> c == ':' || c == ' ' || c == '-' || c.isWhitespace() }
        if (digits.length != FINGERPRINT_HEX_LENGTH) return null
        if (digits.any { c -> !c.isAsciiHexDigit() }) return null
        return digits.lowercase()
    }

    /** SHA-256 over the DER end-entity certificate, lowercase hex (backend parity). */
    fun sha256Hex(der: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(der)
        return digest.joinToString("") { "%02x".format(it) }
    }

    private fun Char.isAsciiHexDigit(): Boolean =
        this in '0'..'9' || this in 'a'..'f' || this in 'A'..'F'
}

/**
 * The host listener accepts TLS 1.3 only. Android's platform stack exposes
 * TLS 1.3 from API 29, so API 26-28 must use Conscrypt instead.
 */
internal object TlsProviderChoice {
    fun needsConscrypt(sdkInt: Int): Boolean = sdkInt < 29

    fun newContext(): SSLContext {
        if (!needsConscrypt(Build.VERSION.SDK_INT)) return SSLContext.getInstance("TLS")
        val provider = Security.getProvider("Conscrypt")
            ?: Conscrypt.newProvider().also { Security.insertProviderAt(it, 1) }
        return SSLContext.getInstance("TLS", provider)
    }
}

/**
 * Real Kotlin bridge: **mutual** TLS with an explicit end-entity SHA-256 pin
 * on the SERVER plus a persisted per-device CLIENT keypair, using the project's
 * exact v2 wire framing. Hostname is deliberately NOT trusted as an alternative
 * identity: the backend also pins only the certificate digest.
 *
 * C1: this device owns a persisted keypair (Android Keystore alias
 * [DEVICE_KEY_ALIAS]); a [X509KeyManager] presents its certificate so the
 * backend's pinned mutual-TLS listener accepts us, and the device's SHA-256
 * DER client-certificate fingerprint is registered with the host through the
 * host pairing flow (`pairingUri` + `approvePairing`, see [PAIRING_CONTRACT]).
 *
 * C2: on every connection a trusted myMouse **v2 `Hello` is sent FIRST** (see
 * `shared/android-bridge/src/transport.rs::hello_message`), then any
 * `PairCode`. C2 no self-grant: nothing here grants trust or self-persists
 * trust; trust is granted on the host only by `approvePairing`, `PairApprove`
 * must be received over the pinned mutual-TLS socket, and a caller persists a
 * local trusted-device entry ONLY after `PairApprove` (never on reject/error).
 */
class PinnedTlsBridge(private val context: Context? = null) : MyMouseBridge {
    private val secureRandom = SecureRandom()

    @Volatile
    private var cachedDeviceFingerprint: String? = null

    override fun protocolVersion(): Int = WireProtocol.PROTOCOL_VERSION
    override fun implementationName(): String =
        "Kotlin javax.net.ssl + mutual TLS + pinned SHA-256 (v3 Hello-first framing)"

    /**
     * SHA-256 over the DER certificate of THIS device's persisted client
     * keypair (lowercase hex, backend `certificate_fingerprint` parity).
     * The keypair is generated once and persisted in Android Keystore; the
     * fingerprint is also cached and (when a [context] is provided) persisted
     * in SharedPreferences. Register THIS value with the host pairing flow.
     */
    fun deviceClientCertFingerprint(): String {
        cachedDeviceFingerprint?.let { return it }
        val keyStore = loadDeviceKeyStore()
        val certificate = keyStore.getCertificate(DEVICE_KEY_ALIAS) as? X509Certificate
            ?: throw BridgeException("Device keypair has no X.509 certificate")
        val fingerprint = Fingerprints.sha256Hex(certificate.encoded)
        cachedDeviceFingerprint = fingerprint
        context?.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            ?.edit()?.putString(PREF_DEVICE_FINGERPRINT, fingerprint)?.apply()
        return fingerprint
    }

    override fun generatePairingCode(): String =
        secureRandom.nextInt(1_000_000).toString().padStart(6, '0')

    override fun buildPairingUri(code: String, peerId: String): String =
        "mymouse://pair?code=$code&id=$peerId"

    override fun parsePairingUri(uri: String): Pair<String, String>? {
        val rest = uri.removePrefix("mymouse://pair?")
        if (rest == uri) return null
        var code: String? = null
        var id: String? = null
        for (part in rest.split('&')) {
            val pieces = part.split('=', limit = 2)
            if (pieces.size != 2) return null
            when (pieces[0]) {
                "code" -> code = pieces[1]
                "id" -> id = pieces[1]
                else -> Unit // Rust parser also ignores unknown keys.
            }
        }
        val foundCode = code ?: return null
        val foundId = id ?: return null
        return foundCode to foundId
    }

    override fun verifyCode(expected: String, entered: String): Boolean =
        expected.length == 6 &&
            expected.all { it in '0'..'9' } &&
            WireProtocol.constantTimeEquals(expected, entered)

    override fun normalizeFingerprint(value: String): String? = Fingerprints.normalize(value)

    override suspend fun connect(request: BridgeConnectRequest): BridgeSession =
        withContext(Dispatchers.IO) {
            val pin = normalizeFingerprint(request.pinnedFingerprint)
                ?: throw BridgeException("A valid 64-hex SHA-256 certificate fingerprint is required")
            if (request.host.isBlank()) throw BridgeException("Host address is required")
            if (request.port !in 1..65535) throw BridgeException("Invalid host port")
            if (request.deviceId.isBlank()) throw BridgeException("A non-blank local device id is required")

            // C1: MUTUAL TLS. Wire our persisted device keypair as an
            // X509KeyManager; never `SSLContext.init(null, ...)`. The server is
            // pinned by SHA-256 DER fingerprint; we present our pinned client cert.
            val keyManager = DeviceKeyManager(loadDeviceKeyStore())
            // Ensure the device fingerprint is known/persisted before connecting
            // (it is what the host binds in its pairing session).
            deviceClientCertFingerprint()

            val sslContext = TlsProviderChoice.newContext()
            sslContext.init(
                arrayOf<KeyManager>(keyManager),
                arrayOf<TrustManager>(PinnedTrustManager(pin)),
                secureRandom,
            )

            val socket = sslContext.socketFactory.createSocket(request.host, request.port) as? SSLSocket
                ?: throw BridgeException("TLS factory did not return an SSLSocket")
            socket.soTimeout = request.timeoutMs.coerceIn(1_000, 120_000).toInt()
            // The Windows listener is TLS 1.3 only (rustls TLS13); fail loudly
            // instead of falling back to a weaker protocol on older devices.
            if ("TLSv1.3" !in socket.enabledProtocols) {
                if ("TLSv1.3" in socket.supportedProtocols) {
                    socket.enabledProtocols = arrayOf("TLSv1.3")
                } else {
                    throw BridgeException("TLS 1.3 unavailable; the host listener requires it")
                }
            }
            val params = socket.sslParameters
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                // Same SNI as the Windows client. Pinning, not DNS/SNI, is the identity.
                params.serverNames = mutableListOf<SNIServerName>(SNIHostName("mymouse.local"))
                socket.sslParameters = params
            }
            try {
                socket.startHandshake()
                val certificate = socket.session.peerCertificates.firstOrNull() as? X509Certificate
                    ?: throw BridgeException("Peer presented no certificate")
                val observed = Fingerprints.sha256Hex(certificate.encoded)
                if (!WireProtocol.constantTimeEquals(observed, pin)) {
                    throw BridgeException("unpinned peer certificate")
                }
                val session = PinnedTlsSession(socket, request.peerId, pin)
                session.start()
                // C2: trusted myMouse v3 Hello is the FIRST frame on the
                // pinned mutual-TLS socket. Nothing else may precede it.
                session.send(
                    WireMessage.Hello(
                        WireProtocol.PROTOCOL_VERSION,
                        request.deviceId,
                        request.deviceName,
                    )
                )
                session
            } catch (t: Throwable) {
                runCatching { socket.close() }
                throw t
            }
        }

    /**
     * C2 aligned pairing. Backend `PairCode` handling (read-only reference
     * `backend/src/network.rs`) requires ALL of:
     *   1. connection already passed the pinned, trusted-v2-Hello gate
     *      (mutual TLS + pinned client cert + v2 `Hello` first — done by [connect]);
     *   2. session `matches(code)` (constant-time, unexpired TTL=300s, unconsumed);
     *   3. session `is_bound_to(peer_device_id, presented_client_cert_fingerprint)`
     *      where presented fp == THIS device's [deviceClientCertFingerprint];
     *   4. session `approved()` — i.e. host `approvePairing` was called;
     *   5. session `consume()` — one-time; second `PairCode` is rejected.
     * Mirrors shared `mymouse_android_bridge::pairing::PairingSession`
     * (aligned with backend `PairSession`). See [PAIRING_CONTRACT].
     *
     * Pairing code MUST come from host `pairingUri(peerId=<deviceId>,
     * fingerprint=<deviceClientCertFingerprint>)` (host registers + binds THIS
     * device's client-cert fingerprint); host `approvePairing(code, peerId,
     * fingerprint, verified=true)` must have been called before `PairApprove`.
     * `pairingCode` is sent EXACTLY ONCE. C2 no self-grant: this bridge never
     * grants itself a pin and requires `PairApprove`; it does NOT persist trust
     * itself — the caller persists a local trusted-device entry ONLY after
     * `PairApprove`, never on `PairReject`/error/timeout.
     */
    override suspend fun connectAndPair(request: BridgeConnectRequest): BridgeSession {
        val code = request.pairingCode.trim()
        if (code.length != 6 || !code.all { it in '0'..'9' }) {
            throw BridgeException("A 6-digit pairing code from host pairingUri is required")
        }
        // [connect] performs mutual TLS + pinned server + trusted v3 Hello FIRST.
        val session = connect(request)
        try {
            // C2: PairCode presented exactly once, on a trusted v3 Hello session
            // bound to this device id + persisted client-cert fingerprint.
            session.send(WireMessage.PairCode(code))
            val answer = session.awaitMessage(
                { it is WireMessage.PairApprove || it is WireMessage.PairReject || it is WireMessage.Error },
                request.timeoutMs,
            )
            when (answer) {
                // C2 no self-grant: trust was granted on the host by
                // approvePairing; we only require the host's PairApprove.
                is WireMessage.PairApprove -> return session
                is WireMessage.PairReject -> throw BridgeException(
                    "Host rejected pairing (need host pairingUri + approvePairing with this device's client-cert fingerprint; no self-grant)"
                )
                is WireMessage.Error -> throw BridgeException("Host error: ${answer.message}")
                else -> throw BridgeException("Unexpected pairing response")
            }
        } catch (t: Throwable) {
            session.close()
            throw t
        }
    }

    /** Android Keystore keypair handle; generates + persists once if absent. */
    private fun loadDeviceKeyStore(): KeyStore {
        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE)
        keyStore.load(null)
        if (!keyStore.containsAlias(DEVICE_KEY_ALIAS)) {
            createDeviceKeyPair()
            keyStore.load(null) // re-read after generation
        }
        return keyStore
    }

    private fun createDeviceKeyPair() {
        val generator = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            DEVICE_KEY_ALIAS,
            KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY,
        )
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256, KeyProperties.DIGEST_SHA512)
            .setCertificateSubject(X500Principal("CN=mymouse-android-device"))
            .build()
        generator.initialize(spec)
        generator.generateKeyPair()
    }

    /**
     * Presents THIS device's persisted certificate for mutual TLS. Server
     * aliases are unused; client alias is always [DEVICE_KEY_ALIAS].
     */
    private class DeviceKeyManager(private val keyStore: KeyStore) : X509KeyManager {
        override fun getClientAliases(keyType: String, issuers: Array<Principal>): Array<String> =
            arrayOf(DEVICE_KEY_ALIAS)

        override fun chooseClientAlias(
            keyTypes: Array<String>,
            issuers: Array<Principal>,
            socket: Socket?,
        ): String = DEVICE_KEY_ALIAS

        override fun getServerAliases(keyType: String, issuers: Array<Principal>): Array<String> = emptyArray()

        override fun chooseServerAlias(
            keyType: String,
            issuers: Array<Principal>,
            socket: Socket?,
        ): String? = null

        override fun getCertificateChain(alias: String): Array<X509Certificate> {
            val chain = keyStore.getCertificateChain(DEVICE_KEY_ALIAS) ?: return emptyArray()
            return chain.filterIsInstance<X509Certificate>().toTypedArray()
        }

        override fun getPrivateKey(alias: String): PrivateKey? =
            keyStore.getKey(DEVICE_KEY_ALIAS, null) as? PrivateKey
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val DEVICE_KEY_ALIAS = "mymouse_device_identity"
        private const val PREFS_NAME = "mymouse_settings"
        private const val PREF_DEVICE_FINGERPRINT = "mymouse_device_client_cert_sha256"

        /**
         * Host pairing contract this bridge drives (C1 + C2). Host endpoints are
         * `backend/src/main.rs` (read-only; NOT edited here) — see
         * `PAIRING_CONTRACT` docs in README. Android registers THIS device:
         *
         * 1. host `pairingUri(peerId=<deviceId>, fingerprint=<deviceClientCertFingerprint>)`
         *    → returns `mymouse://pair?code=<6-digit>&id=<hostId>`; pairing
         *    session is bound to THIS device id + client-cert fingerprint.
         * 2. host `approvePairing(code, peerId=<deviceId>, fingerprint=<deviceClientCertFingerprint>, verified=true)`
         *    → host approves; grants trust + pins client cert. `verified`
         *    requires out-of-band full-fingerprint check. NO self-grant.
         * 3. Android connects with mutual TLS + pinned server, sends trusted
         *    v2 `Hello` FIRST, then `PairCode` once; requires `PairApprove`.
         */
        const val PAIRING_CONTRACT: String =
            "mymouse pairing: host pairingUri(peerId, clientCertSha256) -> mymouse://pair?code&id; " +
                "host approvePairing(code, peerId, clientCertSha256, verified=true); " +
                "v3 Hello first on pinned mutual TLS; one-time PairCode; PairApprove; no self-grant; " +
                "local trusted-device entry persisted only after PairApprove"
    }

    /** Only the first certificate in the chain is pinned, exactly like the backend verifier. */
    private class PinnedTrustManager(private val expectedFingerprint: String) : X509TrustManager {
        override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) {
            throw CertificateException("myMouse never accepts client certificates")
        }

        override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
            val endEntity = chain.firstOrNull() ?: throw CertificateException("empty certificate chain")
            val observed = Fingerprints.sha256Hex(endEntity.encoded)
            if (!WireProtocol.constantTimeEquals(observed, expectedFingerprint)) {
                throw CertificateException("unpinned peer certificate")
            }
        }

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }
}

/** Routes decoded host input to the accessibility service (installed by it at bind time). */
object InputEventSink {
    @Volatile
    var handler: ((target: String, payload: ByteArray, fingerprint: String) -> Unit)? = null

    fun receive(target: String, payload: ByteArray, fingerprint: String) {
        handler?.invoke(target, payload, fingerprint)
    }
}

/** One pinned connection; one reader coroutine; serialized writes. */
private class PinnedTlsSession(
    private val socket: SSLSocket,
    peerId: String,
    override val fingerprint: String,
) : BridgeSession {

    // Verified host peer id. Seeded with the requested host id; refined to the
    // host's own `Hello.deviceId` once its trusted v3 Hello arrives. Used as the
    // trusted-store key, matching `InputRouter`/`SessionRegistry`.
    @Volatile
    override var peerId: String = peerId
        private set

    // Host device name from the host `Hello`, if provided.
    @Volatile
    override var peerName: String? = null
        private set
    private val input = DataInputStream(socket.getInputStream())
    private val output = DataOutputStream(socket.getOutputStream())
    private val writeLock = Any()
    private val listeners = CopyOnWriteArrayList<(WireMessage) -> Unit>()
    private val closeListeners = CopyOnWriteArrayList<() -> Unit>()
    private val waiters = CopyOnWriteArrayList<Waiter>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Volatile
    override var isConnected: Boolean = true
        private set

    @Volatile
    private var closed = false

    private class Waiter(
        val predicate: (WireMessage) -> Boolean,
        val deferred: CompletableDeferred<WireMessage>,
    )

    fun start() {
        scope.launch {
            try {
                while (!closed) {
                    val message = WireProtocol.readFrame(input)
                    if (message is WireMessage.Hello) {
                        // Capture verified host identity from its trusted v3 Hello.
                        if (message.deviceId.isNotBlank()) peerId = message.deviceId
                        if (message.name.isNotBlank()) peerName = message.name
                    }
                    if (message is WireMessage.InputEvent) {
                        InputEventSink.receive(message.target, message.payload, fingerprint)
                    }
                    for (listener in listeners) runCatching { listener(message) }
                    val matched = waiters.filter { it.predicate(message) }
                    for (waiter in matched) waiter.deferred.complete(message)
                    waiters.removeAll(matched.toSet())
                }
            } catch (e: EOFException) {
                // Clean peer close.
            } catch (e: SocketException) {
                if (!closed) android.util.Log.w(TAG, "Socket closed: ${e.message}")
            } catch (e: Exception) {
                if (!closed) android.util.Log.w(TAG, "Reader stopped: ${e.javaClass.simpleName}: ${e.message}")
            } finally {
                markClosed()
            }
        }
    }

    override suspend fun send(message: WireMessage) = withContext(Dispatchers.IO) {
        if (!isConnected) throw BridgeException("Session is closed")
        synchronized(writeLock) { WireProtocol.writeFrame(output, message) }
    }

    override fun addMessageListener(listener: (WireMessage) -> Unit) {
        if (listener !in listeners) listeners.add(listener)
    }

    override fun removeMessageListener(listener: (WireMessage) -> Unit) {
        listeners.remove(listener)
    }

    override fun addCloseListener(listener: () -> Unit) {
        if (listener !in closeListeners) closeListeners.add(listener)
    }

    override suspend fun awaitMessage(predicate: (WireMessage) -> Boolean, timeoutMs: Long): WireMessage {
        if (!isConnected) throw BridgeException("Session is closed")
        val waiter = Waiter(predicate, CompletableDeferred())
        waiters.add(waiter)
        return try {
            withTimeout(timeoutMs) { waiter.deferred.await() }
        } finally {
            waiters.remove(waiter)
        }
    }

    override fun close() {
        if (closed) return
        closed = true
        scope.cancel()
        markClosed()
    }

    private fun markClosed() {
        closed = true
        isConnected = false
        runCatching { socket.close() }
        for (listener in closeListeners) runCatching { listener() }
        for (waiter in waiters) waiter.deferred.cancel()
        waiters.clear()
    }

    companion object {
        private const val TAG = "MyMouseTls"
    }
}
