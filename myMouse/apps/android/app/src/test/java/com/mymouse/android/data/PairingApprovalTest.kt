package com.mymouse.android.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Approval -> persist/mapping path. A local [TrustedDevice] is persisted ONLY
 * after a host `PairApprove` on the pinned mutual-TLS session; this verifies
 * the mapping and that persistence goes through [TrustedDeviceStore.upsert].
 */
class PairingApprovalTest {

    private class RecordingSink : TrustedDeviceSink {
        val upserts = mutableListOf<TrustedDevice>()
        override fun upsert(device: TrustedDevice) { upserts.add(device) }
    }

    private val fp = "a".repeat(64) // SHA-256 hex of pinned server certificate

    @Test
    fun `trustedDeviceFromApproval maps verified host peer id name pinned sha256 and current default capabilities`() {
        val device = PairingApproval.trustedDeviceFromApproval(
            peerId = "host-peer-123",
            peerName = "Karan's PC",
            pinnedFingerprint = fp,
            nowUnixMs = 1_700_000_000_000L,
        )

        assertEquals("host-peer-123", device.deviceId)
        assertEquals("Karan's PC", device.name)
        assertEquals(fp, device.fingerprint)
        assertEquals(1_700_000_000_000L, device.pairedAtUnixMs)
        // explicit full grant for a newly approved pairing
        assertEquals(Capabilities.all(), device.capabilities)
        assertTrue(device.capabilities.input)
        assertTrue(device.capabilities.clipboard)
        assertTrue(device.capabilities.files)
        assertTrue(device.capabilities.screen)
    }

    @Test
    fun `persistApprovedPairing persists exactly once via TrustedDeviceStore upsert after approval`() {
        val sink = RecordingSink()

        val persisted = PairingApproval.persistApprovedPairing(
            sink = sink,
            peerId = "host-peer-123",
            peerName = "Karan's PC",
            pinnedFingerprint = fp,
            nowUnixMs = 1_700_000_000_000L,
        )

        assertEquals(1, sink.upserts.size)
        assertEquals(persisted, sink.upserts.single())
        assertEquals("host-peer-123", sink.upserts.single().deviceId)
        assertEquals(fp, sink.upserts.single().fingerprint)
        assertEquals(Capabilities.all(), sink.upserts.single().capabilities)
    }

    @Test
    fun `host name falls back to peer id when host device name is unavailable`() {
        val blank = PairingApproval.trustedDeviceFromApproval(
            peerId = "host-peer-123", peerName = "", pinnedFingerprint = fp, nowUnixMs = 0L,
        )
        val nullName = PairingApproval.trustedDeviceFromApproval(
            peerId = "host-peer-123", peerName = null, pinnedFingerprint = fp, nowUnixMs = 0L,
        )
        assertEquals("host-peer-123", blank.name)
        assertEquals("host-peer-123", nullName.name)
    }

    @Test
    fun `capabilities default to current local defaults but can be overridden`() {
        val custom = Capabilities(input = false, clipboard = false, files = true, screen = false)
        val device = PairingApproval.trustedDeviceFromApproval(
            peerId = "h", peerName = "host", pinnedFingerprint = fp,
            capabilities = custom, nowUnixMs = 0L,
        )
        assertEquals(custom, device.capabilities)
    }
}
