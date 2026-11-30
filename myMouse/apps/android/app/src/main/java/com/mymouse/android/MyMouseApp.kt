package com.mymouse.android

import android.app.Application
import com.mymouse.android.data.TrustedDeviceStore
import com.mymouse.android.service.InputRouter

class MyMouseApp : Application() {
    lateinit var trustStore: TrustedDeviceStore
        private set

    override fun onCreate() {
        super.onCreate()
        trustStore = TrustedDeviceStore(this)
        // C4/H1: InputRouter re-checks trust, fingerprint pin and per-device
        // capabilities live on every event; it never relies on cached auth alone.
        InputRouter.trustSource = InputRouter.TrustSource { peerId -> trustStore.get(peerId) }
        InputRouter.preferencesContext = this
    }
}
