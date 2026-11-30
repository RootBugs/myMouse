package com.mymouse.android.bridge

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets

/**
 * Android input wire contract: byte-exact to the backend `CapturedEvent`.
 *
 * C3 finding: Android used to emit a 20-byte `MINP/1` payload, but the backend
 * (`backend/src/network.rs::decode_captured_event`) decodes the
 * `Message::InputEvent.payload` with bincode 1.3 `with_fixint_encoding` as a
 * `CapturedEvent` (`backend/src/input.rs`). Android therefore emitted bytes the
 * host could never inject. This codec now produces and consumes exactly the
 * backend `CapturedEvent` bincode bytes; the contract is pinned in lock-step by
 * Rust golden vectors in `shared/android-bridge/src/protocol.rs`
 * (`encode_captured_event`) and `shared/android-bridge/src/transport.rs`.
 *
 * bincode 1.3 fixint little-endian:
 *   enum variant -> u32 LE; `String` -> u64 LE length + UTF-8; `bool` -> u8;
 *   struct fields in declaration order; unit `MouseButton` -> u32 LE.
 *
 * Backend `CapturedEvent`:
 *   Key(0) { key, ctrl, alt, shift, down }
 *   Hotkey(1)                       -- inbound from a peer is REJECTED; never emitted/consumed here
 *   MouseMove(2) { x, y }
 *   MouseButton(3) { button, down, x, y }   button = MouseButton u32 LE
 *   MouseWheel(4) { delta, x, y }
 * `MouseButton` = Left(0), Right(1), Middle(2), X1(3), X2(4).
 *
 * Backend injection additionally requires `Message::InputEvent.target ==` the
 * receiving device's local id (`can_inject`) and `caps.input`; that is enforced
 * in [com.mymouse.android.service.InputRouter], not here.
 *
 * `target==local id` consumers: only inject when `target` equals this device's
 * local id; see InputRouter.
 */
object InputEventCodec {

    // ------------------------------------------------------------------
    // Android-local injection model (NOT the wire format).
    // ------------------------------------------------------------------

    /** Android injection kinds. SWIPE/HOME/BACK/RECENTS have no backend CapturedEvent; never emitted to a backend. */
    enum class Kind { MOVE, DOWN, UP, SWIPE, HOME, BACK, RECENTS }

    /**
     * Android-local event. [keyCode] is decoded for forward compatibility but
     * raw key injection is not available via public Accessibility APIs, and it
     * is not sent on the backend wire. [buttons] is a 4-bit mask (bit0 = left).
     */
    data class Event(
        val kind: Kind,
        val pointerId: Int,
        val buttons: Int,
        val x: Int,
        val y: Int,
        val keyCode: Int = 0,
    )

    // ------------------------------------------------------------------
    // Backend-exact wire model.
    // ------------------------------------------------------------------

    /** Mirror of backend `MouseButton`; [code] is the bincode discriminant. */
    enum class MouseButton(val code: Int) {
        LEFT(0), RIGHT(1), MIDDLE(2), X1(3), X2(4);

        companion object {
            fun fromCode(code: Int): MouseButton? = values().firstOrNull { it.code == code }
        }
    }

    /** Mirror of backend `CapturedEvent`, restricted to peer-injectable variants. `Hotkey` intentionally absent. */
    sealed class CapturedEvent {
        /** variant 0 */
        data class Key(
            val key: String,
            val ctrl: Boolean,
            val alt: Boolean,
            val shift: Boolean,
            val down: Boolean,
        ) : CapturedEvent()

        /** variant 2 */
        data class MouseMove(val x: Int, val y: Int) : CapturedEvent()

        /** variant 3 */
        data class MouseButton(
            val button: InputEventCodec.MouseButton,
            val down: Boolean,
            val x: Int,
            val y: Int,
        ) : CapturedEvent()

        /** variant 4 */
        data class MouseWheel(val delta: Int, val x: Int, val y: Int) : CapturedEvent()
    }

    // bincode variant indices, in backend declaration order.
    private const val V_KEY = 0
    // variant 1 = Hotkey (never accepted from / emitted to a peer).
    private const val V_MOUSE_MOVE = 2
    private const val V_MOUSE_BUTTON = 3
    private const val V_MOUSE_WHEEL = 4

    private const val MAX_COORDINATE = 100_000
    private const val MAX_KEY_LEN = 128

    // ------------------------------------------------------------------
    // Encoding (Android -> backend).
    // ------------------------------------------------------------------

    /** Encode an Android event as backend-exact `CapturedEvent` bytes for `Message::InputEvent.payload`. */
    fun encode(event: Event): ByteArray = encodeCapturedEvent(toCapturedEvent(event))

    /** Map an Android-local event to a backend `CapturedEvent`. */
    fun toCapturedEvent(event: Event): CapturedEvent {
        require(event.pointerId in 0..9) { "pointerId out of range" }
        require(event.buttons in 0..0x0f) { "button mask out of range" }
        require(event.x in -MAX_COORDINATE..MAX_COORDINATE) { "x out of range" }
        require(event.y in -MAX_COORDINATE..MAX_COORDINATE) { "y out of range" }
        return when (event.kind) {
            Kind.MOVE -> CapturedEvent.MouseMove(event.x, event.y)
            Kind.DOWN -> CapturedEvent.MouseButton(wireButton(event.buttons), true, event.x, event.y)
            Kind.UP -> CapturedEvent.MouseButton(wireButton(event.buttons), false, event.x, event.y)
            // No backend CapturedEvent variant exists for these Android injection
            // kinds; emitting them to a backend would not decode. Reject loudly.
            Kind.SWIPE, Kind.HOME, Kind.BACK, Kind.RECENTS ->
                throw IllegalArgumentException("${event.kind} has no backend CapturedEvent; not sent to backend")
        }
    }

    /** Map a 4-bit Android button mask to a single backend `MouseButton` (bit0 = left). */
    private fun wireButton(buttons: Int): MouseButton = when {
        buttons and 0x1 != 0 -> MouseButton.LEFT
        buttons and 0x2 != 0 -> MouseButton.RIGHT
        buttons and 0x4 != 0 -> MouseButton.MIDDLE
        buttons and 0x8 != 0 -> MouseButton.X1
        else -> MouseButton.LEFT
    }

    /** Encode a backend `CapturedEvent` to bincode 1.3 fixint LE bytes (matches `encode_captured_event`). */
    fun encodeCapturedEvent(event: CapturedEvent): ByteArray {
        val w = Writer()
        when (event) {
            is CapturedEvent.Key -> {
                w.u32(V_KEY)
                require(event.key.length <= MAX_KEY_LEN) { "key too long" }
                w.string(event.key)
                w.bool(event.ctrl)
                w.bool(event.alt)
                w.bool(event.shift)
                w.bool(event.down)
            }
            is CapturedEvent.MouseMove -> {
                w.u32(V_MOUSE_MOVE)
                w.i32(event.x)
                w.i32(event.y)
            }
            is CapturedEvent.MouseButton -> {
                w.u32(V_MOUSE_BUTTON)
                w.u32(event.button.code)
                w.bool(event.down)
                w.i32(event.x)
                w.i32(event.y)
            }
            is CapturedEvent.MouseWheel -> {
                w.u32(V_MOUSE_WHEEL)
                w.i32(event.delta)
                w.i32(event.x)
                w.i32(event.y)
            }
        }
        return w.toByteArray()
    }

    // ------------------------------------------------------------------
    // Decoding (backend -> Android). Total; malformed input is rejected.
    // ------------------------------------------------------------------

    /** Decode backend-exact `CapturedEvent` bytes. */
    fun decodeCapturedEvent(bytes: ByteArray): CapturedEvent {
        val r = Reader(bytes)
        val event = when (val variant = r.u32()) {
            V_KEY -> CapturedEvent.Key(
                key = r.string(),
                ctrl = r.bool(),
                alt = r.bool(),
                shift = r.bool(),
                down = r.bool(),
            )
            // variant 1 Hotkey: backend rejects inbound hotkeys; so do we.
            1 -> throw InputEventDecodeException("hotkeys cannot be received from a peer")
            V_MOUSE_MOVE -> CapturedEvent.MouseMove(r.i32(), r.i32())
            V_MOUSE_BUTTON -> {
                val button = MouseButton.fromCode(r.u32())
                    ?: throw InputEventDecodeException("unknown mouse button")
                val down = r.bool()
                val x = r.i32()
                val y = r.i32()
                CapturedEvent.MouseButton(button, down, x, y)
            }
            V_MOUSE_WHEEL -> CapturedEvent.MouseWheel(r.i32(), r.i32(), r.i32())
            else -> throw InputEventDecodeException("unknown event kind $variant")
        }
        if (r.remaining() != 0) throw InputEventDecodeException("trailing bytes")
        return event
    }

    /**
     * Decode a backend-exact payload to an Android injection [Event]. Raw key
     * injection and wheel injection are not available via public Accessibility
     * APIs, so `Key`/`MouseWheel` are rejected here (still available from
     * [decodeCapturedEvent]).
     */
    fun decode(bytes: ByteArray): Event = when (val e = decodeCapturedEvent(bytes)) {
        is CapturedEvent.MouseMove -> Event(Kind.MOVE, 0, 0, e.x, e.y)
        is CapturedEvent.MouseButton -> Event(
            kind = if (e.down) Kind.DOWN else Kind.UP,
            pointerId = 0,
            buttons = if (e.down) e.button.code else 0,
            x = e.x,
            y = e.y,
        )
        is CapturedEvent.Key -> throw InputEventDecodeException("raw key injection is not available on Android")
        is CapturedEvent.MouseWheel -> throw InputEventDecodeException("wheel injection is not available on Android")
    }

    // ------------------------------------------------------------------
    // Little-endian bincode primitives.
    // ------------------------------------------------------------------

    private class Writer {
        private val out = ByteArrayOutputStream()
        fun u8(v: Int) { out.write(v and 0xff) }
        fun bool(v: Boolean) { u8(if (v) 1 else 0) }
        fun u32(v: Int) { repeat(4) { u8(v shr (it * 8)) } }
        fun i32(v: Int) { u32(v) }
        fun u64(v: Long) { repeat(8) { u8((v shr (it * 8)).toInt()) } }
        fun string(v: String) {
            val raw = v.toByteArray(StandardCharsets.UTF_8)
            u64(raw.size.toLong())
            out.write(raw, 0, raw.size)
        }
        fun toByteArray(): ByteArray = out.toByteArray()
    }

    private class Reader(private val bytes: ByteArray) {
        private var pos = 0
        fun remaining(): Int = bytes.size - pos
        private fun u8(): Int {
            if (remaining() < 1) throw InputEventDecodeException("unexpected end of payload")
            return bytes[pos++].toInt() and 0xff
        }
        fun bool(): Boolean = u8() != 0
        fun u32(): Int = (0 until 4).fold(0) { acc, i -> acc or (u8() shl (i * 8)) }
        fun i32(): Int = u32()
        private fun u64(): Long {
            var value = 0L
            for (i in 0 until 8) value = value or ((u8().toLong() and 0xff) shl (i * 8))
            if (value < 0) throw InputEventDecodeException("length out of range")
            return value
        }
        fun string(): String {
            val len = u64()
            if (len > remaining()) throw InputEventDecodeException("string length out of range")
            val raw = bytes.copyOfRange(pos, pos + len.toInt())
            pos += len.toInt()
            val decoder = StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
            return runCatching { decoder.decode(ByteBuffer.wrap(raw)).toString() }
                .getOrElse { throw InputEventDecodeException("invalid UTF-8") }
        }
    }
}

class InputEventDecodeException(message: String) : Exception(message)
