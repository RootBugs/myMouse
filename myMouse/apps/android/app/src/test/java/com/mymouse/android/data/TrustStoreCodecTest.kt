package com.mymouse.android.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Fail-closed trust-store parsing: corrupt documents and single malformed
 * entries must never grant capabilities or discard unrelated devices.
 */
class TrustStoreCodecTest {

    @Test
    fun `corrupt document is an empty list instead of a crash`() {
        assertTrue(TrustStoreCodec.decode("{ not json").isEmpty())
        assertTrue(TrustStoreCodec.decode("").isEmpty())
        assertTrue(TrustStoreCodec.decode("{}").isEmpty())
    }

    @Test
    fun `one malformed entry is skipped and the other devices survive`() {
        val raw = """
            [
              {"deviceId":"pc-good","name":"Good","capabilities":{"input":true,"clipboard":false,"files":false,"screen":false},"fingerprint":"aa","pairedAtUnixMs":1},
              {"name":"No id","capabilities":{"input":true}},
              {"deviceId":"pc-bad","name":"Bad","capabilities":"not-an-object"},
              {"deviceId":"pc-other","name":"Other","capabilities":{"input":false,"clipboard":false,"files":true,"screen":false},"pairedAtUnixMs":2}
            ]
        """.trimIndent()

        val devices = TrustStoreCodec.decode(raw)
        assertEquals(listOf("pc-good", "pc-other"), devices.map { it.deviceId })
        assertTrue(devices.first { it.deviceId == "pc-good" }.capabilities.input)
        assertTrue(devices.first { it.deviceId == "pc-other" }.capabilities.files)
        assertEquals("aa", devices.first { it.deviceId == "pc-good" }.fingerprint)
    }

    @Test
    fun `missing capabilities deny everything`() {
        val raw = """[{"deviceId":"pc-1","name":"PC"}]"""
        val device = TrustStoreCodec.decode(raw).single()
        assertEquals("pc-1", device.deviceId)
        assertEquals(Capabilities(), device.capabilities)
        assertFalse(device.capabilities.input)
        assertFalse(device.capabilities.clipboard)
        assertFalse(device.capabilities.files)
        assertFalse(device.capabilities.screen)
    }

    @Test
    fun `partial capabilities only grant the explicit booleans`() {
        val raw = """[{"deviceId":"pc-1","name":"PC","capabilities":{"input":true}}]"""
        assertEquals(
            Capabilities(input = true, clipboard = false, files = false, screen = false),
            TrustStoreCodec.decode(raw).single().capabilities,
        )
    }

    @Test
    fun `non-boolean values such as the string true are not grants`() {
        val raw = """
            [{"deviceId":"pc-1","name":"PC","capabilities":{
              "input":"true","clipboard":1,"files":{},"screen":null
            }}]
        """.trimIndent()
        assertEquals(Capabilities(), TrustStoreCodec.decode(raw).single().capabilities)
    }

    @Test
    fun `explicit capabilities round trip through encode and decode`() {
        val original = TrustedDevice(
            deviceId = "pc-1",
            name = "PC",
            capabilities = Capabilities(input = true, clipboard = false, files = true, screen = false),
            fingerprint = "deadbeef",
            pairedAtUnixMs = 123,
        )
        val decoded = TrustStoreCodec.decode(TrustStoreCodec.encode(listOf(original))).single()
        assertEquals(original, decoded)
    }

    @Test
    fun `blank fingerprint is stored as null`() {
        val raw = """[{"deviceId":"pc-1","name":"PC","fingerprint":"  "}]"""
        assertNull(TrustStoreCodec.decode(raw).single().fingerprint)
    }

    @Test
    fun `invalid device ids are dropped and a blank name falls back to the id`() {
        val raw = """
            [
              {"deviceId":"pc/../bad","name":"Bad"},
              {"deviceId":"","name":"Empty"},
              {"deviceId":"pc-ok","name":"  "}
            ]
        """.trimIndent()
        val devices = TrustStoreCodec.decode(raw)
        assertEquals(listOf("pc-ok"), devices.map { it.deviceId })
        assertEquals("pc-ok", devices.single().name)
    }
}
