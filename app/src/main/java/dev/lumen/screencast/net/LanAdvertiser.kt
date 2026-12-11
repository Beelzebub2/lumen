package dev.lumen.screencast.net

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.util.Log

/**
 * Announces the running viewer on the local network over mDNS / DNS-SD as `_lumen._tcp`, so the desktop app
 * finds the phone without typing an address. The TXT record carries the protocol version and the phone's
 * discovery ID; the service name is the phone's name.
 */
class LanAdvertiser(context: Context) {

    private val nsd = context.applicationContext.getSystemService(NsdManager::class.java)
    private var listener: NsdManager.RegistrationListener? = null

    fun start(name: String, port: Int, deviceId: String) {
        stop()
        val manager = nsd ?: return
        val info = NsdServiceInfo().apply {
            serviceName = name.take(MAX_NAME_LENGTH)
            serviceType = SERVICE_TYPE
            setPort(port)
            setAttribute("v", PROTOCOL_VERSION)
            setAttribute("id", deviceId)
        }
        val registration = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(serviceInfo: NsdServiceInfo) {
                Log.i(TAG, "Announced as \"${serviceInfo.serviceName}\" on port $port")
            }

            override fun onRegistrationFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                Log.w(TAG, "mDNS announcement failed: $errorCode")
            }

            override fun onServiceUnregistered(serviceInfo: NsdServiceInfo) = Unit
            override fun onUnregistrationFailed(serviceInfo: NsdServiceInfo, errorCode: Int) = Unit
        }
        try {
            manager.registerService(info, NsdManager.PROTOCOL_DNS_SD, registration)
            listener = registration
        } catch (e: RuntimeException) {
            // Discovery is a convenience; the address shown in the app still works.
            Log.w(TAG, "mDNS unavailable", e)
        }
    }

    fun stop() {
        val registration = listener ?: return
        listener = null
        try {
            nsd?.unregisterService(registration)
        } catch (e: RuntimeException) {
            Log.w(TAG, "mDNS withdrawal failed", e)
        }
    }

    private companion object {
        const val TAG = "LumenMdns"
        const val SERVICE_TYPE = "_lumen._tcp"
        const val PROTOCOL_VERSION = "1"
        // DNS labels hold at most 63 bytes.
        const val MAX_NAME_LENGTH = 40
    }
}
