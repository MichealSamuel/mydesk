package app.mydesk.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

/**
 * Line icons from the v2 artboards (24-unit SVG paths, round caps). They are
 * drawn black and tinted where used (Icon's tint replaces the colour).
 */
object MdIcons {
    private fun stroke(name: String, width: Float, vararg paths: String): ImageVector {
        val b = ImageVector.Builder(
            name = name,
            defaultWidth = 24.dp,
            defaultHeight = 24.dp,
            viewportWidth = 24f,
            viewportHeight = 24f,
        )
        for (d in paths) {
            b.addPath(
                pathData = addPathNodes(d),
                stroke = SolidColor(Color.Black),
                strokeLineWidth = width,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            )
        }
        return b.build()
    }

    private fun fill(name: String, vararg paths: String): ImageVector {
        val b = ImageVector.Builder(
            name = name,
            defaultWidth = 24.dp,
            defaultHeight = 24.dp,
            viewportWidth = 24f,
            viewportHeight = 24f,
        )
        for (d in paths) b.addPath(pathData = addPathNodes(d), fill = SolidColor(Color.Black))
        return b.build()
    }

    val Scan = stroke("scan", 2f, "M3 8V5a2 2 0 0 1 2-2h3M16 3h3a2 2 0 0 1 2 2v3M21 16v3a2 2 0 0 1-2 2h-3M8 21H5a2 2 0 0 1-2-2v-3M7 12h10")
    val Settings = stroke(
        "settings", 1.8f,
        "M4 7h10M18 7h2M4 17h4M12 17h8",
        "M18 7a2 2 0 1 1-4 0a2 2 0 1 1 4 0Z",
        "M12 17a2 2 0 1 1-4 0a2 2 0 1 1 4 0Z",
    )
    val Upload = stroke("upload", 1.8f, "M12 15V3M7 8l5-5 5 5M5 14v5a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-5")
    val Pointer = stroke("pointer", 1.8f, "M5 3l6.5 17 2.3-7.2L21 10.5Z")
    val Hand = stroke(
        "hand", 1.7f,
        "M18 11V6a2 2 0 0 0-4 0M14 10V4a2 2 0 0 0-4 0v2M10 10.5V6a2 2 0 0 0-4 0v8M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.9-6-2.3l-3.6-3.6a2 2 0 0 1 2.8-2.8L7 15",
    )
    val Eye = stroke("eye", 1.8f, "M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12Z", "M15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0Z")
    val Lock = stroke("lock", 2f, "M8 11V8a4 4 0 0 1 8 0v3", "M7 11h10a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-6a2 2 0 0 1 2-2Z")
    val Folder = stroke("folder", 1.7f, "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z")
    val File = stroke("file", 1.6f, "M6 2h8l5 5v15H6z", "M14 2v5h5M9 13h6M9 17h4")
    val ArrowUp = stroke("arrowUp", 2f, "M12 19V5M6 11l6-6 6 6")
    val ArrowDown = stroke("arrowDown", 2f, "M12 5v14M6 13l6 6 6-6")
    val ArrowRight = stroke("arrowRight", 2f, "M5 12h14M13 6l6 6-6 6")
    val ArrowLeft = stroke("arrowLeft", 2f, "M19 12H5M11 6l-6 6 6 6")
    val Close = stroke("close", 2f, "M6 6l12 12M18 6 6 18")
    val Pause = stroke("pause", 2.4f, "M8.5 5.5v13M15.5 5.5v13")
    val Play = stroke("play", 2f, "M7.5 5.2v13.6a0.8 0.8 0 0 0 1.2 0.7l10.6-6.8a0.8 0.8 0 0 0 0-1.4L8.7 4.5a0.8 0.8 0 0 0-1.2 0.7Z")
    val Check = stroke("check", 3f, "M5 12l5 5 9-10")
    val Chevron = stroke("chevron", 2f, "M9 6l6 6-6 6")
    val Warning = stroke("warning", 2f, "M12 3 2 20h20Z", "M12 10v4M12 17h.01")
    val Shield = stroke("shield", 2f, "M12 3l8 3v6c0 4.5-3.4 8.2-8 9-4.6-.8-8-4.5-8-9V6Z", "M12 8v4M12 16h.01")
    val Monitor = stroke("monitor", 2f, "M5 4h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z", "M8 20h8M12 16v4")
    val More = fill(
        "more",
        "M5 10.2a1.8 1.8 0 1 1 0 3.6a1.8 1.8 0 1 1 0-3.6Z",
        "M12 10.2a1.8 1.8 0 1 1 0 3.6a1.8 1.8 0 1 1 0-3.6Z",
        "M19 10.2a1.8 1.8 0 1 1 0 3.6a1.8 1.8 0 1 1 0-3.6Z",
    )
    val StopSquare = fill("stop", "M7 5h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2Z")
}

/** Device silhouettes (Precision Light artboards, 24 units). */
object Silhouettes {
    const val PHONE = "M9.2 2.5h5.6a2.2 2.2 0 0 1 2.2 2.2v14.6a2.2 2.2 0 0 1-2.2 2.2H9.2A2.2 2.2 0 0 1 7 19.3V4.7a2.2 2.2 0 0 1 2.2-2.2ZM10.5 18.5h3"
    const val TABLET = "M6.7 2.5h10.6a2.2 2.2 0 0 1 2.2 2.2v14.6a2.2 2.2 0 0 1-2.2 2.2H6.7a2.2 2.2 0 0 1-2.2-2.2V4.7a2.2 2.2 0 0 1 2.2-2.2ZM10.5 18.5h3"
    const val LAPTOP = "M6 5h12a1.5 1.5 0 0 1 1.5 1.5V15h-15V6.5A1.5 1.5 0 0 1 6 5ZM2.5 15h19l-1 3.2a1.2 1.2 0 0 1-1.1.8H4.6a1.2 1.2 0 0 1-1.1-.8Z"
    const val DESKTOP = "M4.3 4h15.4a1.8 1.8 0 0 1 1.8 1.8v8.9a1.8 1.8 0 0 1-1.8 1.8H4.3a1.8 1.8 0 0 1-1.8-1.8V5.8A1.8 1.8 0 0 1 4.3 4ZM12 16.5v4M8.5 20.5h7"
}
