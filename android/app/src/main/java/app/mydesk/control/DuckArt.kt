package app.mydesk.control

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.view.View
import kotlin.properties.Delegates

/**
 * MyDesk's own duck (original artwork, drawn in code so it stays crisp at
 * any size): a round white duck with an orange beak and feet, peeking out of
 * a small round plate like Android's accessibility button. Drawn on a
 * 56-unit grid facing right; [facingLeft] mirrors it so it always looks into
 * the screen from the edge it is docked to (its back half is off-screen).
 *
 * [controlled]: the PC is in control. The plate gets a thick red rim and a
 * red badge, so the cue stays obvious even when the duck has faded.
 * [progress] 0..1 draws a transfer ring inside the rim; below 0 none.
 * [blink] and [wing] (0 = resting, 1 = raised) are driven by DuckOverlay's
 * idle beat, which is off when the user asked for reduced motion.
 */
class DuckView(ctx: Context) : View(ctx) {

    var facingLeft by Delegates.observable(false) { _, old, new -> if (old != new) invalidate() }
    var controlled by Delegates.observable(false) { _, old, new -> if (old != new) invalidate() }
    var progress by Delegates.observable(-1f) { _, old, new -> if (old != new) invalidate() }
    var blink by Delegates.observable(false) { _, old, new -> if (old != new) invalidate() }
    var wing by Delegates.observable(0f) { _, old, new -> if (old != new) invalidate() }

    /** Theme colours (ARGB): the plate, its thin rim, the red of "control", the progress ring. */
    var plateColor = 0xFFFFFFFF.toInt()
    var rimColor = 0xFFC9CDD6.toInt()
    var stopColor = 0xFFC9302A.toInt()
    var accentColor = 0xFF2B44EB.toInt()

    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }

    // Shapes on the 56-unit grid, built once (no allocation while drawing).
    private val plate = Path().apply { addCircle(C, C, PLATE_R, Path.Direction.CW) }
    private val silhouette = Path()
    private val belly = RectF(12f, 41.5f, 38f, 51.5f)
    private val wingPath = Path()
    private val beakTop = Path()
    private val beakBottom = Path()
    private val tuft = Path()
    private val lid = Path()
    private val footA = RectF(16.5f, 48.8f, 24f, 53f)
    private val footB = RectF(25.5f, 48.8f, 33f, 53f)
    private val ring = RectF(C - RING_R, C - RING_R, C + RING_R, C + RING_R)

    init {
        // Body, head and tail as one outline, so the cartoon stroke runs around the whole duck.
        silhouette.addOval(RectF(7f, 30f, 42f, 51f), Path.Direction.CW)
        val head = Path().apply { addCircle(34f, 23f, 10.5f, Path.Direction.CW) }
        val tail = Path().apply {
            moveTo(10f, 36.5f)
            lineTo(3.8f, 30.8f)
            quadTo(4.4f, 39.5f, 11f, 42.5f)
            close()
        }
        silhouette.op(head, Path.Op.UNION)
        silhouette.op(tail, Path.Op.UNION)

        // The wing rests along the back; it rotates about its shoulder (29, 37) to wave.
        wingPath.moveTo(29f, 37f)
        wingPath.cubicTo(25f, 33.2f, 17f, 33.8f, 14f, 39f)
        wingPath.cubicTo(18f, 44.2f, 26f, 44f, 29f, 37f)
        wingPath.close()

        beakTop.moveTo(42.2f, 21.4f)
        beakTop.quadTo(50f, 20.4f, 52.6f, 24.6f)
        beakTop.quadTo(48f, 27f, 42.2f, 26.6f)
        beakTop.close()
        beakBottom.moveTo(42.6f, 26.2f)
        beakBottom.quadTo(48.5f, 26.6f, 50.6f, 27.6f)
        beakBottom.quadTo(47f, 30.6f, 42.6f, 29.2f)
        beakBottom.close()

        tuft.moveTo(32f, 12.9f)
        tuft.quadTo(32.4f, 9.4f, 35.6f, 9.9f)
        tuft.moveTo(34.2f, 13f)
        tuft.quadTo(36.2f, 10.9f, 38.2f, 12.3f)

        lid.moveTo(35.5f, 20.6f)
        lid.quadTo(37.6f, 22.2f, 39.7f, 20.6f)

        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (width == 0 || height == 0) return
        canvas.save()
        canvas.scale(width / GRID, height / GRID)
        if (facingLeft) canvas.scale(-1f, 1f, C, C)

        // Soft drop shadow, then the plate and its rim.
        fill.color = SHADOW
        canvas.drawCircle(C, C + 1.4f, PLATE_R + 0.4f, fill)
        fill.color = plateColor
        canvas.drawCircle(C, C, PLATE_R, fill)

        // The duck peeks out of the plate: clipped to it.
        canvas.save()
        canvas.clipPath(plate)
        canvas.translate(0f, -wing * 1.2f) // a little hop while it waves
        drawDuck(canvas)
        canvas.restore()

        if (progress >= 0f) {
            line.color = accentColor
            line.strokeWidth = 2.4f
            canvas.drawArc(ring, -90f, 360f * progress.coerceIn(0f, 1f), false, line)
        }

        line.color = if (controlled) stopColor else rimColor
        line.strokeWidth = if (controlled) 3.4f else 1.4f
        canvas.drawCircle(C, C, PLATE_R - line.strokeWidth / 2f, line)

        if (controlled) {
            // The "in control" badge: a red dot with a white rim, on the side facing the screen.
            fill.color = 0xFFFFFFFF.toInt()
            canvas.drawCircle(BADGE_X, BADGE_Y, 7.4f, fill)
            fill.color = stopColor
            canvas.drawCircle(BADGE_X, BADGE_Y, 5.8f, fill)
        }
        canvas.restore()
    }

    private fun drawDuck(canvas: Canvas) {
        line.strokeWidth = OUTLINE_W
        line.color = OUTLINE

        // Feet first: the body sits on them.
        fill.color = FEET
        canvas.drawOval(footA, fill)
        canvas.drawOval(footB, fill)
        canvas.drawOval(footA, line)
        canvas.drawOval(footB, line)

        fill.color = WHITE
        canvas.drawPath(silhouette, fill)
        // A cool shade under the belly gives the round body some volume.
        canvas.save()
        canvas.clipPath(silhouette)
        fill.color = BELLY
        canvas.drawOval(belly, fill)
        canvas.restore()
        canvas.drawPath(silhouette, line)

        canvas.save()
        canvas.rotate(wing * 38f, 29f, 37f)
        fill.color = WING
        canvas.drawPath(wingPath, fill)
        canvas.drawPath(wingPath, line)
        canvas.restore()

        canvas.drawPath(tuft, line)

        fill.color = BEAK_DARK
        canvas.drawPath(beakBottom, fill)
        canvas.drawPath(beakBottom, line)
        fill.color = BEAK
        canvas.drawPath(beakTop, fill)
        canvas.drawPath(beakTop, line)

        fill.color = CHEEK
        canvas.drawCircle(39.4f, 27f, 2.1f, fill)

        if (blink) {
            canvas.drawPath(lid, line)
        } else {
            fill.color = OUTLINE
            canvas.drawCircle(37.6f, 20.6f, 2.2f, fill)
            fill.color = WHITE
            canvas.drawCircle(38.3f, 19.8f, 0.8f, fill)
        }
    }

    private companion object {
        const val GRID = 56f
        const val C = 28f
        const val PLATE_R = 25.5f
        const val RING_R = 22.2f
        const val BADGE_X = 46.6f
        const val BADGE_Y = 9.6f
        const val OUTLINE_W = 1.6f
        const val SHADOW = 0x30000000
        const val OUTLINE = 0xFF2D2A32.toInt()
        const val WHITE = 0xFFFFFFFF.toInt()
        const val BELLY = 0xFFE8EDF4.toInt()
        const val WING = 0xFFF4F6FA.toInt()
        const val BEAK = 0xFFFFA41C.toInt()
        const val BEAK_DARK = 0xFFF08A00.toInt()
        const val FEET = 0xFFFF9500.toInt()
        const val CHEEK = 0x66FF8FA3
    }
}
