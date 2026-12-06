package app.mydesk

import android.content.Context
import android.hardware.display.DisplayManager
import android.util.DisplayMetrics
import android.view.Display

data class DisplaySize(val width: Int, val height: Int, val densityDpi: Int)

object DisplayUtil {
    /**
     * Real size of the default display in its current rotation. Uses
     * DisplayManager so it works from non-visual contexts (services) too.
     */
    fun realSize(ctx: Context): DisplaySize {
        val dm = ctx.getSystemService(DisplayManager::class.java)
        val display = dm?.getDisplay(Display.DEFAULT_DISPLAY)
        val metrics = DisplayMetrics()
        if (display != null) {
            @Suppress("DEPRECATION")
            display.getRealMetrics(metrics)
        } else {
            metrics.setTo(ctx.resources.displayMetrics)
        }
        return DisplaySize(metrics.widthPixels.coerceAtLeast(1), metrics.heightPixels.coerceAtLeast(1), metrics.densityDpi)
    }
}
