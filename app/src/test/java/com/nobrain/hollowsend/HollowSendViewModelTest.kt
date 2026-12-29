package com.nobrain.hollowsend

import com.nobrain.hollowsend.ui.HollowSendViewModel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HollowSendViewModelTest {

    @Test
    fun addManualPeer_trimsAndAddsPeer() {
        val vm = HollowSendViewModel()
        vm.addManualPeer("  192.168.1.50:48722  ")

        assertEquals(1, vm.peers.size)
        assertEquals("192.168.1.50:48722", vm.peers.first().address)
        assertEquals("manual", vm.peers.first().source)
    }

    @Test
    fun addManualPeer_ignoresBlankInput() {
        val vm = HollowSendViewModel()
        vm.addManualPeer("   ")
        assertTrue(vm.peers.isEmpty())
    }

    @Test
    fun updateDeviceName_trimsAndRejectsBlank() {
        val vm = HollowSendViewModel()
        vm.updateDeviceName("  My Pixel  ")
        assertEquals("My Pixel", vm.deviceName)
        assertEquals("Device name saved as \"My Pixel\"", vm.noticeMessage)

        vm.updateDeviceName("   ")
        assertEquals("My Pixel", vm.deviceName)
        assertEquals("Device name cannot be empty", vm.statusMessage)
    }

    @Test
    fun updateSignalingAddr_trimsAndClears() {
        val vm = HollowSendViewModel()
        vm.updateSignalingAddr("  relay.example.com:48730  ")
        assertEquals("relay.example.com:48730", vm.signalingAddr)

        vm.updateSignalingAddr("   ")
        assertEquals("", vm.signalingAddr)
    }
}
