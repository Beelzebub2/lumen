package dev.lumen.screencast.server

import android.annotation.SuppressLint
import android.content.Context
import android.util.Log
import dev.lumen.screencast.R
import io.ktor.http.ContentType
import io.ktor.http.HttpHeaders
import io.ktor.http.withCharset
import io.ktor.server.application.Application
import io.ktor.server.application.ApplicationCall
import io.ktor.server.application.install
import io.ktor.server.cio.CIO
import io.ktor.server.engine.EmbeddedServer
import io.ktor.server.engine.embeddedServer
import io.ktor.server.response.header
import io.ktor.server.response.respondBytes
import io.ktor.server.routing.get
import io.ktor.server.routing.routing
import io.ktor.server.websocket.WebSockets
import io.ktor.server.websocket.webSocket
import kotlinx.coroutines.runBlocking
import java.io.IOException
import java.net.InetSocketAddress
import java.net.ServerSocket

/**
 * Serves the browser viewer and the signaling WebSocket on the local network, plus `/info`, a short JSON
 * description the desktop app reads to find phones (it holds only what mDNS announces anyway).
 */
class WebServer(context: Context, private val hub: ViewerHub, info: String) {

    private class Asset(val bytes: ByteArray, val type: ContentType)

    private val assets: Map<String, Asset> = mapOf(
        "/" to load(context, "index.html", ContentType.Text.Html.withCharset(Charsets.UTF_8)),
        "/app.js" to load(context, "app.js", ContentType.Text.JavaScript.withCharset(Charsets.UTF_8)),
        "/app.css" to load(context, "app.css", ContentType.Text.CSS.withCharset(Charsets.UTF_8)),
        "/icon.svg" to load(context, "icon.svg", ContentType.Image.SVG),
        "/geist.ttf" to loadFont(context),
        "/info" to Asset(info.toByteArray(Charsets.UTF_8), ContentType.Application.Json),
    )

    private var server: EmbeddedServer<*, *>? = null

    /** Starts listening on the first free port of [PORTS] and returns it. */
    fun start(): Int {
        var lastError: Exception? = null
        for (port in PORTS) {
            if (!isPortFree(port)) continue
            val candidate = embeddedServer(CIO, port = port, host = "0.0.0.0") { module() }
            try {
                candidate.start(wait = false)
                // Waits until the socket is bound; throws if binding failed.
                runBlocking { candidate.engine.resolvedConnectors() }
                server = candidate
                Log.i(TAG, "Listening on port $port")
                return port
            } catch (e: Exception) {
                lastError = e
                Log.w(TAG, "Port $port unavailable", e)
                runCatching { candidate.stop(0, 500) }
            }
        }
        throw IOException("No free port between ${PORTS.first} and ${PORTS.last}", lastError)
    }

    fun stop() {
        hub.shutdown()
        server?.stop(gracePeriodMillis = 400, timeoutMillis = 2_000)
        server = null
    }

    private fun Application.module() {
        install(WebSockets) {
            pingPeriodMillis = 10_000
            timeoutMillis = 30_000
            maxFrameSize = 256L * 1024
            masking = false
        }
        routing {
            for ((path, asset) in assets) {
                get(path) { call.respondAsset(asset) }
            }
            webSocket("/signal") {
                hub.handle(this, call.request.local.remoteAddress)
            }
        }
    }

    private suspend fun ApplicationCall.respondAsset(asset: Asset) {
        response.header(HttpHeaders.CacheControl, "no-store")
        response.header("X-Content-Type-Options", "nosniff")
        response.header("Referrer-Policy", "no-referrer")
        response.header("X-Frame-Options", "DENY")
        response.header(
            "Content-Security-Policy",
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; " +
                "connect-src 'self' ws: wss:; media-src 'self' blob:; object-src 'none'; base-uri 'none'; " +
                "frame-ancestors 'none'; form-action 'none'",
        )
        respondBytes(asset.bytes, asset.type)
    }

    private fun load(context: Context, name: String, type: ContentType): Asset =
        Asset(context.assets.open("web/$name").use { it.readBytes() }, type)

    /**
     * Serves the same Geist file the phone UI uses, so the viewer page matches it. openRawResource
     * opens any resource stored as a file (raw, drawable and font files alike); lint's ResourceType
     * check only knows the @RawRes case.
     */
    @SuppressLint("ResourceType")
    private fun loadFont(context: Context): Asset =
        Asset(context.resources.openRawResource(R.font.geist).use { it.readBytes() }, ContentType("font", "ttf"))

    private fun isPortFree(port: Int): Boolean = try {
        ServerSocket().use { it.bind(InetSocketAddress(port)) }
        true
    } catch (e: IOException) {
        false
    }

    private companion object {
        const val TAG = "LumenServer"
        val PORTS = 8080..8090
    }
}
