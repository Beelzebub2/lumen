package dev.lumen.screencast.net

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.Inet4Address
import java.net.InetAddress

class NetworkAddressesTest {

    private fun v4(text: String) = InetAddress.getByName(text) as Inet4Address

    @Test
    fun wifiComesFirstAndCellularIsDropped() {
        val ranked = NetworkAddresses.rank(
            listOf(
                NetworkAddresses.Candidate("rmnet_data0", "10.12.0.5"),
                NetworkAddresses.Candidate("tun0", "100.101.1.2"),
                NetworkAddresses.Candidate("swlan0", "192.168.43.1"),
                NetworkAddresses.Candidate("wlan0", "192.168.1.42"),
            )
        )
        assertEquals(listOf("192.168.1.42", "192.168.43.1", "100.101.1.2"), ranked.map { it.address })
    }

    @Test
    fun duplicatesAreRemoved() {
        val ranked = NetworkAddresses.rank(
            listOf(
                NetworkAddresses.Candidate("wlan0", "192.168.1.42"),
                NetworkAddresses.Candidate("wlan1", "192.168.1.42"),
            )
        )
        assertEquals(1, ranked.size)
    }

    @Test
    fun lanAddressRanges() {
        assertTrue(NetworkAddresses.isLanAddress(v4("192.168.1.10")))
        assertTrue(NetworkAddresses.isLanAddress(v4("10.0.0.2")))
        assertTrue(NetworkAddresses.isLanAddress(v4("172.20.1.1")))
        assertTrue(NetworkAddresses.isLanAddress(v4("100.64.0.1")))
        assertFalse(NetworkAddresses.isLanAddress(v4("100.128.0.1")))
        assertFalse(NetworkAddresses.isLanAddress(v4("8.8.8.8")))
        assertFalse(NetworkAddresses.isLanAddress(v4("127.0.0.1")))
        assertFalse(NetworkAddresses.isLanAddress(v4("169.254.3.4")))
    }
}
