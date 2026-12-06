package app.mydesk

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.ContextCompat

/**
 * Android 17 (API 37) local network protection.
 *
 * Verified on developer.android.com/privacy-and-security/local-network-permission:
 * apps targeting 37+ need the runtime permission `ACCESS_LOCAL_NETWORK`
 * (NEARBY_DEVICES group, dangerous) for any LAN traffic, UDP included.
 * Apps targeting 36 or lower get it implicitly with INTERNET and must not
 * declare it. MyDesk currently targets 36 (see app/build.gradle.kts), so
 * [needsRequest] is false until targetSdk is raised.
 */
object LocalNetwork {
    /** `Manifest.permission.ACCESS_LOCAL_NETWORK` (API 37); a literal so it compiles on any SDK. */
    const val PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"
    private const val API_37 = 37

    fun isEnforced(ctx: Context): Boolean =
        Build.VERSION.SDK_INT >= API_37 && ctx.applicationInfo.targetSdkVersion >= API_37

    fun needsRequest(ctx: Context): Boolean =
        isEnforced(ctx) && ContextCompat.checkSelfPermission(ctx, PERMISSION) != PackageManager.PERMISSION_GRANTED
}
