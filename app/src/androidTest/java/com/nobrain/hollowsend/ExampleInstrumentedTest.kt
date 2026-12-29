package com.nobrain.hollowsend

import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.nobrain.hollowsend.core.HollowSendBridge
import org.junit.Test
import org.junit.runner.RunWith
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.json.JSONArray
import org.json.JSONObject

/**
 * Instrumented test, which will execute on an Android device.
 *
 * See [testing documentation](http://d.android.com/tools/testing).
 */
@RunWith(AndroidJUnit4::class)
class ExampleInstrumentedTest {
    @Test
    fun useAppContext() {
        val appContext = InstrumentationRegistry.getInstrumentation().targetContext
        assertEquals("com.nobrain.hollowsend", appContext.packageName)
    }

    @Test
    fun nativeBridgeParsesAndTriesInvitationAddressCandidates() {
        assertTrue(HollowSendBridge.isNativeLoaded)

        val parsed = HollowSendBridge.nativeParseRemoteTargetJson(
            "hollowsend://connect?code=ABCD&addr=192.168.1.20:48722&addr=10.0.0.20:48722"
        )
        assertNotNull(parsed)
        val parsedTarget = JSONObject(parsed!!)
        assertEquals("direct_candidates", parsedTarget.getString("type"))
        assertEquals(2, parsedTarget.getJSONArray("addresses").length())

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val port = HollowSendBridge.nativeStartNode(
            deviceName = "Android Test",
            downloadDir = context.cacheDir.absolutePath,
            listenPort = 0
        )
        assertTrue(port > 0)
        try {
            val attempted = HollowSendBridge.nativeRequestPairCandidatesJson(
                JSONArray().put("127.0.0.1:0").toString()
            )
            assertNotNull(attempted)
            assertFalse(JSONObject(attempted!!).optBoolean("ok"))
        } finally {
            HollowSendBridge.nativeStopNode()
        }
    }
}