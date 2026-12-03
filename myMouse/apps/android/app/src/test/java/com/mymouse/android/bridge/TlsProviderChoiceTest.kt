package com.mymouse.android.bridge

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TlsProviderChoiceTest {
    @Test
    fun conscrypt_is_required_before_api_29_because_the_host_listener_is_tls13_only() {
        assertTrue(TlsProviderChoice.needsConscrypt(26))
        assertTrue(TlsProviderChoice.needsConscrypt(28))
        assertFalse(TlsProviderChoice.needsConscrypt(29))
        assertFalse(TlsProviderChoice.needsConscrypt(35))
    }
}
