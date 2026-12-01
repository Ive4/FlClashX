package com.follow.clash.core

import com.follow.clash.core.mobile.Mobile
import com.follow.clash.core.mobile.ResultHandler
import com.follow.clash.core.mobile.TunHandler
import com.follow.clash.core.rust.Mobile as RustMobile
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.URI

enum class CoreEngine(val id: String) {
    GO("go"),
    RUST("rust"),
}

object Core {
    @Volatile
    var engine = CoreEngine.GO
        private set

    private var dns = ""
    private var eventListener: ((result: ByteArray) -> Unit)? = null

    @Volatile
    private var eventRegistration: Any? = null

    fun isEngineAvailable(engine: CoreEngine): Boolean =
        engine == CoreEngine.GO || RustMobile.isAvailable()

    fun initializeEngine(preferred: CoreEngine) {
        if (isEngineAvailable(preferred)) engine = preferred
    }

    @Synchronized
    fun selectEngine(next: CoreEngine) {
        if (next == engine) return
        check(isEngineAvailable(next)) { "The ${next.id} Core is unavailable" }
        setEventListener(null)
        engine = next
        updateDNS(dns)
        setEventListener(eventListener)
    }

    private inline fun <T> dispatch(go: () -> T, rust: () -> T): T =
        if (engine == CoreEngine.GO) go() else rust()

    fun backupCodec(request: ByteArray): ByteArray =
        dispatch({ Mobile.backupCodec(request) }, { RustMobile.backupCodec(request) })

    fun forceGC() = dispatch(Mobile::forceGC, RustMobile::forceGC)

    @Synchronized
    fun updateDNS(dns: String) {
        this.dns = dns
        dispatch(
            { Mobile.updateDns(dns) },
            {
                val addresses = dns.split(',').joinToString(",") {
                    it.substringBeforeLast(':').trim('[', ']').substringBefore('%')
                }
                RustMobile.updateDns(addresses)
            },
        )
    }

    fun resetNetwork() = dispatch(Mobile::resetNetwork, RustMobile::resetNetwork)

    private fun parseInetSocketAddress(address: String): InetSocketAddress {
        val uri = URI("tcp://$address")
        val host = requireNotNull(uri.host) { "Missing host in address: $address" }
        require(uri.port >= 0) { "Missing port in address: $address" }
        return InetSocketAddress(InetAddress.getByName(host), uri.port)
    }

    fun startTun(
        fd: Int,
        protect: (Int) -> Boolean,
        resolveUid: (protocol: Int, source: InetSocketAddress, target: InetSocketAddress) -> Int,
        resolvePackage: (uid: Int) -> String,
        stack: String,
        address: String,
        dns: String,
        options: String,
    ): Boolean {
        val handler = object : TunHandler, com.follow.clash.core.rust.TunHandler {
            override fun protect(fd: Int): Boolean = protect(fd)

            override fun resolveUid(protocol: Int, source: String, target: String): Int =
                resolveUid(protocol, parseInetSocketAddress(source), parseInetSocketAddress(target))

            override fun resolvePackage(uid: Int): String = resolvePackage(uid)
        }
        return dispatch(
            { Mobile.startTun(fd, handler, stack, address, dns, options) },
            { RustMobile.startTun(fd, handler, stack, address, dns, options) },
        )
    }

    private class ResultCallback(private val callback: (ByteArray?) -> Unit) :
        ResultHandler, com.follow.clash.core.rust.ResultHandler {
        override fun onResult(data: ByteArray?) = callback(data)
    }

    fun invokeMethod(
        data: String,
        cb: (result: ByteArray?) -> Unit,
    ) {
        val handler = ResultCallback(cb)
        dispatch({ Mobile.invokeMethod(data, handler) }, { RustMobile.invokeMethod(data, handler) })
    }

    @Synchronized
    fun updateEventListener(
        callback: ((result: ByteArray) -> Unit)?,
    ) {
        eventListener = callback
        setEventListener(callback)
    }

    @Synchronized
    fun clearEventListener(callback: (ByteArray) -> Unit) {
        if (eventListener === callback) updateEventListener(null)
    }

    private fun setEventListener(callback: ((ByteArray) -> Unit)?) {
        val registration = Any()
        eventRegistration = registration
        val handler = callback?.let {
            ResultCallback { result ->
                if (result != null && eventRegistration === registration) it(result)
            }
        }
        dispatch({ Mobile.setEventListener(handler) }, { RustMobile.setEventListener(handler) })
    }

    fun quickSetup(
        initParamsString: String,
        setupParamsString: String,
        callback: (result: String?) -> Unit,
    ) {
        val handler = ResultCallback { result -> callback(result?.decodeToString()) }
        dispatch(
            { Mobile.quickSetup(initParamsString, setupParamsString, handler) },
            { RustMobile.quickSetup(initParamsString, setupParamsString, handler) },
        )
    }

    fun stopTun() = dispatch(Mobile::stopTun, RustMobile::stopTun)

    fun startListener() = dispatch(Mobile::startListener, RustMobile::startListener)

    fun stopListener() = dispatch(Mobile::stopListener, RustMobile::stopListener)

    fun getTraffic(onlyStatisticsProxy: Boolean): String =
        dispatch({ Mobile.getTraffic(onlyStatisticsProxy) }, { RustMobile.getTraffic(onlyStatisticsProxy) })

    fun getTotalTraffic(onlyStatisticsProxy: Boolean): String =
        dispatch({ Mobile.getTotalTraffic(onlyStatisticsProxy) }, { RustMobile.getTotalTraffic(onlyStatisticsProxy) })
}
