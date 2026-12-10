package dev.mhdibrahimcn.torust.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.BatteryManager
import androidx.core.content.ContextCompat
import dev.mhdibrahimcn.torust.data.DeviceConditions
import kotlinx.coroutines.flow.MutableStateFlow

/** Wi-Fi-only uses NET_CAPABILITY_NOT_METERED on the default network; battery via the sticky broadcast. */
class AndroidDeviceConditions(context: Context) : DeviceConditions {
    override val online = MutableStateFlow(true)
    override val metered = MutableStateFlow(false)
    override val batteryPercent = MutableStateFlow(100)
    override val charging = MutableStateFlow(true)

    init {
        val cm = context.getSystemService(ConnectivityManager::class.java)
        cm.getNetworkCapabilities(cm.activeNetwork)?.let(::applyCaps) ?: run { online.value = false }
        cm.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = applyCaps(caps)
            override fun onLost(network: Network) {
                online.value = false
            }
        })

        val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) = applyBattery(i)
        }
        ContextCompat.registerReceiver(
            context, receiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED), ContextCompat.RECEIVER_NOT_EXPORTED,
        )?.let(::applyBattery)
    }

    private fun applyCaps(caps: NetworkCapabilities) {
        online.value = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        metered.value = !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
    }

    private fun applyBattery(i: Intent) {
        val level = i.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
        val scale = i.getIntExtra(BatteryManager.EXTRA_SCALE, 100)
        if (level >= 0 && scale > 0) batteryPercent.value = level * 100 / scale
        val status = i.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
        charging.value = status == BatteryManager.BATTERY_STATUS_CHARGING || status == BatteryManager.BATTERY_STATUS_FULL
    }
}
