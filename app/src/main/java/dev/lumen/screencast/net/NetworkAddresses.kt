package dev.lumen.screencast.net

import java.net.Inet4Address
import java.net.NetworkInterface
import java.net.SocketException

/** Finds the IPv4 addresses a PC on the same Wi-Fi (or the phone's hotspot) can reach. */
object NetworkAddresses {

    data class Candidate(val interfaceName: String, val address: String)

    fun lanAddresses(): List<String> = rank(scan()).map { it.address }

    /** Best first: Wi-Fi, then hotspot/tethering, then Ethernet, then everything else; cellular is dropped. */
    fun rank(candidates: List<Candidate>): List<Candidate> =
        candidates
            .filter { priority(it.interfaceName) < EXCLUDED }
            .sortedWith(compareBy<Candidate> { priority(it.interfaceName) }.thenBy { it.interfaceName })
            .distinctBy { it.address }

    fun priority(interfaceName: String): Int {
        val name = interfaceName.lowercase()
        return when {
            name.startsWith("rmnet") || name.startsWith("ccmni") || name.startsWith("v4-") ||
                name.startsWith("clat") || name.startsWith("dummy") || name.startsWith("p2p") ||
                name.startsWith("lo") -> EXCLUDED
            name.startsWith("wlan") -> 0
            name.startsWith("swlan") || name.startsWith("ap") || name.startsWith("softap") -> 1
            name.startsWith("eth") || name.startsWith("rndis") || name.startsWith("usb") || name.startsWith("ncm") -> 2
            name.startsWith("tun") || name.startsWith("wg") || name.startsWith("ppp") -> 4
            else -> 3
        }
    }

    fun isLanAddress(address: Inet4Address): Boolean {
        if (address.isLoopbackAddress || address.isLinkLocalAddress || address.isAnyLocalAddress) return false
        if (address.isSiteLocalAddress) return true
        // 100.64.0.0/10 (carrier-grade NAT range, also used by mesh VPNs such as Tailscale).
        val bytes = address.address
        val first = bytes[0].toInt() and 0xFF
        val second = bytes[1].toInt() and 0xFF
        return first == 100 && second in 64..127
    }

    private fun scan(): List<Candidate> {
        val interfaces = try {
            NetworkInterface.getNetworkInterfaces()?.toList().orEmpty()
        } catch (e: SocketException) {
            emptyList()
        }
        val result = mutableListOf<Candidate>()
        for (networkInterface in interfaces) {
            val usable = try {
                networkInterface.isUp && !networkInterface.isLoopback
            } catch (e: SocketException) {
                false
            }
            if (!usable) continue
            for (address in networkInterface.inetAddresses) {
                if (address is Inet4Address && isLanAddress(address)) {
                    result += Candidate(networkInterface.name, address.hostAddress ?: continue)
                }
            }
        }
        return result
    }

    private const val EXCLUDED = 100
}
