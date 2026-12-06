package app.mydesk.ui

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import app.mydesk.R
import app.mydesk.ThemeChoice
import app.mydesk.ThemeId
import app.mydesk.resolve

/*
 * MyDesk v2 design system (docs/design/v2/THEMES.md). A theme is data
 * (MyDeskTokens) plus three renderers (DeviceAvatar, LinkRenderer and
 * PairingHero in Signature.kt), which are the only places that switch on
 * [MyDeskTokens.id]. Screens read roles from MyDeskTheme.tokens.
 */

/** Shape of a device's slot glyph (Warm Tactile avatars). */
enum class Glyph { HalfSun, Circle, Diamond, Triangle, Square, Hexagon }

/**
 * One device identity colour, as a theme draws it.
 * - Precision Light: [hue] strokes the silhouette on a [tint] tile.
 * - Night Studio: [hue] is the tint itself; tiles use it at 12% fill and 35% border.
 * - Warm Tactile: [hue] is the block, [lip] its lip, [tint] the offline fill.
 */
@Immutable
data class Swatch(val name: String, val hue: Color, val tint: Color, val lip: Color, val glyph: Glyph)

@Immutable
data class TypeScale(
    /** 24/28 phone title (Accept question, device name). */
    val title: TextStyle,
    /** 19-20 header wordmark and sheet title. */
    val heading: TextStyle,
    /** 15-16/600 list item and card titles. */
    val itemTitle: TextStyle,
    val body: TextStyle,
    val bodyStrong: TextStyle,
    /** 13 secondary lines. */
    val caption: TextStyle,
    /** 12 footnotes and tile subtitles. */
    val small: TextStyle,
    /** Button labels (16 large, use copy(fontSize) for small). */
    val button: TextStyle,
    /** Section label; upper-case the text at the call site. */
    val sectionLabel: TextStyle,
    /** Fingerprint readout (20-21). */
    val code: TextStyle,
    /** Mono metadata on links (11). */
    val monoSmall: TextStyle,
    /** Session timer (30). */
    val timer: TextStyle,
)

@Immutable
data class ShapeScale(
    val card: Dp,
    val listCard: Dp,
    val row: Dp,
    val button: Dp,
    val smallButton: Dp,
    val box: Dp,
    val sheet: Dp,
    /** Avatar tile corner radius as a fraction of its size. */
    val tileFraction: Float,
    /** Solid lip under cards (Warm Tactile); 0 = flat. */
    val cardLip: Dp,
    /** Lip under buttons; presses push the face into it. */
    val buttonLip: Dp,
)

@Immutable
data class MyDeskTokens(
    val id: ThemeId,
    val isDark: Boolean,
    val bg: Color,
    val surface: Color,
    val raised: Color,
    val sunk: Color,
    val rule: Color,
    val ruleStrong: Color,
    val controlLine: Color,
    val ink: Color,
    val ink2: Color,
    val ink3: Color,
    /** Your actions and the link. In Night Studio: live states only, never a large fill. */
    val accent: Color,
    val accentTint: Color,
    val accentInk: Color,
    val primary: Color,
    val onPrimary: Color,
    val primaryLip: Color,
    val secondaryFill: Color,
    val secondaryBorder: Color,
    val selectedBorder: Color,
    val selectedFill: Color,
    /** Small inline actions ("Connect"): fill, label, lip (Transparent = none). */
    val tonalFill: Color,
    val tonalInk: Color,
    val tonalLip: Color,
    val chipFill: Color,
    val chipInk: Color,
    val chipBorder: Color,
    /** Section labels and overlines. */
    val labelInk: Color,
    /** Quiet actions ("Type a code instead") are plain text (A) or outlined buttons (B, C). */
    val quietIsText: Boolean,
    /** Permission toggles are checkboxes (A) or switches (B, C). */
    val toggleIsCheckbox: Boolean,
    val onlineDot: Color,
    val onlineText: Color,
    val stop: Color,
    val onStop: Color,
    val stopText: Color,
    val stopLip: Color,
    /** The "is in control" bar: fill, text, border (Color.Transparent = none). */
    val controlBarFill: Color,
    val controlBarText: Color,
    val controlBarBorder: Color,
    val cautionBg: Color,
    val cautionText: Color,
    val cautionIcon: Color,
    val cautionBorder: Color,
    val stage: Color,
    val swatches: List<Swatch>,
    val ui: FontFamily,
    val display: FontFamily,
    val mono: FontFamily,
    val type: TypeScale,
    val shapes: ShapeScale,
) {
    /** The swatch of colour slot [slot] (0..5; other values wrap). */
    fun swatch(slot: Int): Swatch = swatches[slot.mod(swatches.size)]

}

// ---- fonts (all SIL OFL 1.1; licences in android/third_party/<family>/OFL.txt) ----

val InstrumentSans = FontFamily(
    Font(R.font.instrumentsans_regular, FontWeight.Normal),
    Font(R.font.instrumentsans_medium, FontWeight.Medium),
    Font(R.font.instrumentsans_semibold, FontWeight.SemiBold),
    Font(R.font.instrumentsans_bold, FontWeight.Bold),
)

val Geist = FontFamily(
    Font(R.font.geist_regular, FontWeight.Normal),
    Font(R.font.geist_medium, FontWeight.Medium),
    Font(R.font.geist_semibold, FontWeight.SemiBold),
)

val GeistMono = FontFamily(
    Font(R.font.geistmono_regular, FontWeight.Normal),
    Font(R.font.geistmono_medium, FontWeight.Medium),
)

val Figtree = FontFamily(
    Font(R.font.figtree_regular, FontWeight.Normal),
    Font(R.font.figtree_medium, FontWeight.Medium),
    Font(R.font.figtree_semibold, FontWeight.SemiBold),
    Font(R.font.figtree_bold, FontWeight.Bold),
)

val Rubik = FontFamily(
    Font(R.font.rubik_medium, FontWeight.Medium),
    Font(R.font.rubik_semibold, FontWeight.SemiBold),
)

val JetBrainsMono = FontFamily(
    Font(R.font.jetbrainsmono_regular, FontWeight.Normal),
    Font(R.font.jetbrainsmono_medium, FontWeight.Medium),
    Font(R.font.jetbrainsmono_semibold, FontWeight.SemiBold),
)

private fun style(
    family: FontFamily,
    size: Int,
    weight: FontWeight,
    line: Int = 0,
    tracking: TextUnit = TextUnit.Unspecified,
) = TextStyle(
    fontFamily = family,
    fontSize = size.sp,
    fontWeight = weight,
    lineHeight = if (line > 0) line.sp else TextUnit.Unspecified,
    letterSpacing = tracking,
)

private fun c(hex: Long) = Color(hex)

// ---- Precision Light (direction A) -------------------------------------------------

private val PrecisionSwatches = listOf(
    Swatch("Tangerine", c(0xFFC2410C), c(0xFFFFF1E8), c(0xFFC2410C), Glyph.HalfSun),
    Swatch("Plum", c(0xFF8E3BB0), c(0xFFF6ECFA), c(0xFF8E3BB0), Glyph.Circle),
    Swatch("Harbor", c(0xFF0B6FA8), c(0xFFE7F3FA), c(0xFF0B6FA8), Glyph.Diamond),
    Swatch("Moss", c(0xFF3F7D20), c(0xFFEEF6E8), c(0xFF3F7D20), Glyph.Triangle),
    Swatch("Rose", c(0xFFC02660), c(0xFFFCEAF1), c(0xFFC02660), Glyph.Square),
    Swatch("Ochre", c(0xFF8A5A00), c(0xFFFBF3E2), c(0xFF8A5A00), Glyph.Hexagon),
)

val PrecisionLightTokens = MyDeskTokens(
    id = ThemeId.Precision,
    isDark = false,
    bg = c(0xFFFAFAFB),
    surface = c(0xFFFFFFFF),
    raised = c(0xFFFFFFFF),
    sunk = c(0xFFF0F1F5),
    rule = c(0xFFE3E5EA),
    ruleStrong = c(0xFFC9CDD6),
    controlLine = c(0xFF8A90A4),
    ink = c(0xFF0D1020),
    ink2 = c(0xFF4A5068),
    ink3 = c(0xFF646A80),
    accent = c(0xFF2B44EB),
    accentTint = c(0xFFEEF0FE),
    accentInk = c(0xFF1F31B8),
    primary = c(0xFF2B44EB),
    onPrimary = c(0xFFFFFFFF),
    primaryLip = Color.Transparent,
    secondaryFill = c(0xFFFFFFFF),
    secondaryBorder = c(0xFFC9CDD6),
    selectedBorder = c(0xFF2B44EB),
    selectedFill = c(0xFFEEF0FE),
    tonalFill = c(0xFFEEF0FE),
    tonalInk = c(0xFF1F31B8),
    tonalLip = Color.Transparent,
    chipFill = c(0xFFEEF0FE),
    chipInk = c(0xFF1F31B8),
    chipBorder = Color.Transparent,
    labelInk = c(0xFF646A80),
    quietIsText = true,
    toggleIsCheckbox = true,
    onlineDot = c(0xFF13A05F),
    onlineText = c(0xFF14724A),
    stop = c(0xFFC9302A),
    onStop = c(0xFFFFFFFF),
    stopText = c(0xFFC9302A),
    stopLip = Color.Transparent,
    controlBarFill = c(0xFFC9302A),
    controlBarText = c(0xFFFFFFFF),
    controlBarBorder = Color.Transparent,
    cautionBg = c(0xFFFFF4DB),
    cautionText = c(0xFF5F4400),
    cautionIcon = c(0xFF6A4A00),
    cautionBorder = Color.Transparent,
    stage = c(0xFF0E1120),
    swatches = PrecisionSwatches,
    ui = InstrumentSans,
    display = InstrumentSans,
    mono = JetBrainsMono,
    type = TypeScale(
        title = style(InstrumentSans, 24, FontWeight.SemiBold, 30, (-0.02).em),
        heading = style(InstrumentSans, 19, FontWeight.SemiBold, 24, (-0.03).em),
        itemTitle = style(InstrumentSans, 16, FontWeight.SemiBold, 21),
        body = style(InstrumentSans, 15, FontWeight.Normal, 22),
        bodyStrong = style(InstrumentSans, 15, FontWeight.SemiBold, 20),
        caption = style(InstrumentSans, 13, FontWeight.Normal, 18),
        small = style(InstrumentSans, 12, FontWeight.Normal, 16),
        button = style(InstrumentSans, 16, FontWeight.SemiBold, 20),
        sectionLabel = style(JetBrainsMono, 11, FontWeight.Medium, 14, 0.08.em),
        code = style(JetBrainsMono, 20, FontWeight.Medium, 26, 0.03.em),
        monoSmall = style(JetBrainsMono, 11, FontWeight.Normal, 14),
        timer = style(JetBrainsMono, 30, FontWeight.Medium, 32, 0.02.em),
    ),
    shapes = ShapeScale(
        card = 22.dp, listCard = 20.dp, row = 16.dp, button = 16.dp, smallButton = 12.dp,
        box = 14.dp, sheet = 28.dp, tileFraction = 0.3f, cardLip = 0.dp, buttonLip = 0.dp,
    ),
)

// ---- Night Studio (direction B) ----------------------------------------------------
// Coral and Lime are additions to the brand board's four tints. Against the
// #14171E surface they measure 8.9:1 and 11.2:1 (WCAG), well above 3:1.

private fun nightSwatch(name: String, tint: Long, glyph: Glyph) =
    Swatch(name, c(tint), c(tint).copy(alpha = 0.12f), c(tint).copy(alpha = 0.35f), glyph)

private val NightSwatches = listOf(
    nightSwatch("Sky", 0xFF7CB4FF, Glyph.HalfSun),
    nightSwatch("Iris", 0xFFB39DFF, Glyph.Circle),
    nightSwatch("Sand", 0xFFE3C37E, Glyph.Diamond),
    nightSwatch("Rose", 0xFFF49CC2, Glyph.Triangle),
    nightSwatch("Coral", 0xFFFF9E7A, Glyph.Square),
    nightSwatch("Lime", 0xFFB8D86B, Glyph.Hexagon),
)

val NightStudioTokens = MyDeskTokens(
    id = ThemeId.Night,
    isDark = true,
    bg = c(0xFF0B0D12),
    surface = c(0xFF14171E),
    raised = c(0xFF1C2029),
    sunk = c(0xFF0F1217),
    rule = c(0xFF272C37),
    ruleStrong = c(0xFF383E4B),
    controlLine = c(0xFF6E7686),
    ink = c(0xFFECEEF3),
    ink2 = c(0xFFA6AEBD),
    ink3 = c(0xFF8A92A2),
    accent = c(0xFF5CE1C6),
    accentTint = c(0xFF11302B),
    accentInk = c(0xFF5CE1C6),
    primary = c(0xFFECEEF3),
    onPrimary = c(0xFF0B0D12),
    primaryLip = Color.Transparent,
    secondaryFill = c(0xFF1C2029),
    secondaryBorder = c(0xFF383E4B),
    selectedBorder = c(0xFFECEEF3),
    selectedFill = c(0xFF252A35),
    tonalFill = c(0xFFECEEF3),
    tonalInk = c(0xFF0B0D12),
    tonalLip = Color.Transparent,
    chipFill = c(0xFF1C2029),
    chipInk = c(0xFFECEEF3),
    chipBorder = c(0xFF272C37),
    labelInk = c(0xFFA6AEBD),
    quietIsText = false,
    toggleIsCheckbox = false,
    onlineDot = c(0xFF5CE1C6),
    onlineText = c(0xFF5CE1C6),
    stop = c(0xFFC9333B),
    onStop = c(0xFFFFFFFF),
    stopText = c(0xFFFF6B6B),
    stopLip = Color.Transparent,
    controlBarFill = c(0xFF2C1417),
    controlBarText = c(0xFFECEEF3),
    controlBarBorder = c(0xFFC9333B),
    cautionBg = c(0xFF2A2213),
    cautionText = c(0xFFF2D08A),
    cautionIcon = c(0xFFF4BE5E),
    cautionBorder = c(0xFF4A3B1C),
    stage = c(0xFF07090C),
    swatches = NightSwatches,
    ui = Geist,
    display = Geist,
    mono = GeistMono,
    type = TypeScale(
        title = style(Geist, 24, FontWeight.SemiBold, 30, (-0.5).sp),
        heading = style(Geist, 20, FontWeight.SemiBold, 26, (-0.3).sp),
        itemTitle = style(Geist, 15, FontWeight.SemiBold, 20),
        body = style(Geist, 14, FontWeight.Normal, 20),
        bodyStrong = style(Geist, 15, FontWeight.Medium, 20),
        caption = style(Geist, 13, FontWeight.Normal, 18),
        small = style(Geist, 12, FontWeight.Normal, 16),
        button = style(Geist, 16, FontWeight.SemiBold, 20),
        sectionLabel = style(Geist, 12, FontWeight.SemiBold, 16, 0.8.sp),
        code = style(GeistMono, 21, FontWeight.Medium, 26, 1.5.sp),
        monoSmall = style(GeistMono, 11, FontWeight.Normal, 14),
        timer = style(GeistMono, 30, FontWeight.Medium, 34, 1.sp),
    ),
    shapes = ShapeScale(
        card = 22.dp, listCard = 20.dp, row = 16.dp, button = 14.dp, smallButton = 12.dp,
        box = 16.dp, sheet = 28.dp, tileFraction = 0.3f, cardLip = 0.dp, buttonLip = 0.dp,
    ),
)

// ---- Warm Tactile (direction C, light palette) -------------------------------------

private val WarmSwatches = listOf(
    Swatch("Persimmon", c(0xFFAD4217), c(0xFFFBE3D6), c(0xFF7F3010), Glyph.HalfSun),
    Swatch("Sea", c(0xFF0B6B5F), c(0xFFD5EEE8), c(0xFF084F46), Glyph.Circle),
    Swatch("Plum", c(0xFF7A3F8F), c(0xFFEEDFF2), c(0xFF5A2D6A), Glyph.Diamond),
    Swatch("Ochre", c(0xFF8A5A00), c(0xFFF7E7C4), c(0xFF664200), Glyph.Triangle),
    Swatch("Moss", c(0xFF4D6A1C), c(0xFFE4EDD2), c(0xFF384E14), Glyph.Square),
    Swatch("Berry", c(0xFFA3305C), c(0xFFF8DDE6), c(0xFF792343), Glyph.Hexagon),
)

val WarmTactileTokens = MyDeskTokens(
    id = ThemeId.Warm,
    isDark = false,
    bg = c(0xFFF3EEE6),
    surface = c(0xFFFFFCF7),
    raised = c(0xFFFFFCF7),
    sunk = c(0xFFEBE4D8),
    rule = c(0xFFE2D9CB),
    ruleStrong = c(0xFFCFC4B3),
    controlLine = c(0xFF8F8374),
    ink = c(0xFF221E1A),
    ink2 = c(0xFF6A6157),
    ink3 = c(0xFF6A6157),
    accent = c(0xFF3442C6),
    accentTint = c(0xFFE6E8FA),
    accentInk = c(0xFF1F2A8A),
    primary = c(0xFF3442C6),
    onPrimary = c(0xFFFFFFFF),
    primaryLip = c(0xFF232E95),
    secondaryFill = c(0xFFFFFCF7),
    secondaryBorder = c(0xFFCFC4B3),
    selectedBorder = c(0xFF3442C6),
    selectedFill = c(0xFFE6E8FA),
    tonalFill = c(0xFF3442C6),
    tonalInk = c(0xFFFFFFFF),
    tonalLip = c(0xFF232E95),
    chipFill = c(0xFFE6E8FA),
    chipInk = c(0xFF1F2A8A),
    chipBorder = Color.Transparent,
    labelInk = c(0xFF6A6157),
    quietIsText = false,
    toggleIsCheckbox = false,
    onlineDot = c(0xFF2E7D4F),
    onlineText = c(0xFF1E5E39),
    stop = c(0xFFB3261E),
    onStop = c(0xFFFFFFFF),
    stopText = c(0xFFB3261E),
    stopLip = c(0xFF7E1A15),
    controlBarFill = c(0xFFB3261E),
    controlBarText = c(0xFFFFFFFF),
    controlBarBorder = Color.Transparent,
    cautionBg = c(0xFFFBEFD3),
    cautionText = c(0xFF6B4A00),
    cautionIcon = c(0xFF6B4A00),
    cautionBorder = Color.Transparent,
    stage = c(0xFF2A2521),
    swatches = WarmSwatches,
    ui = Figtree,
    display = Rubik,
    mono = JetBrainsMono,
    type = TypeScale(
        title = style(Rubik, 23, FontWeight.SemiBold, 29, (-0.3).sp),
        heading = style(Rubik, 20, FontWeight.SemiBold, 26, (-0.3).sp),
        itemTitle = style(Figtree, 15, FontWeight.Bold, 20),
        body = style(Figtree, 15, FontWeight.Medium, 21),
        bodyStrong = style(Figtree, 15, FontWeight.Bold, 20),
        caption = style(Figtree, 13, FontWeight.Medium, 18),
        small = style(Figtree, 12, FontWeight.Medium, 16),
        button = style(Figtree, 16, FontWeight.Bold, 20),
        sectionLabel = style(Figtree, 12, FontWeight.Bold, 16, 0.8.sp),
        code = style(JetBrainsMono, 19, FontWeight.SemiBold, 24, 0.5.sp),
        monoSmall = style(JetBrainsMono, 11, FontWeight.Medium, 14),
        timer = style(Rubik, 30, FontWeight.SemiBold, 34, (-0.5).sp),
    ),
    shapes = ShapeScale(
        card = 28.dp, listCard = 24.dp, row = 22.dp, button = 18.dp, smallButton = 15.dp,
        box = 20.dp, sheet = 32.dp, tileFraction = 0.32f, cardLip = 4.dp, buttonLip = 4.dp,
    ),
)

fun tokensFor(id: ThemeId): MyDeskTokens = when (id) {
    ThemeId.Precision -> PrecisionLightTokens
    ThemeId.Night -> NightStudioTokens
    ThemeId.Warm -> WarmTactileTokens
}

private val LocalTokens = staticCompositionLocalOf { PrecisionLightTokens }

/** True when system animations are off: renderers draw static marks instead of motion. */
val LocalReducedMotion = staticCompositionLocalOf { false }

object MyDeskTheme {
    val tokens: MyDeskTokens
        @Composable @ReadOnlyComposable
        get() = LocalTokens.current
}

private fun colorScheme(t: MyDeskTokens): ColorScheme = if (t.isDark) {
    darkColorScheme(
        primary = t.primary, onPrimary = t.onPrimary, primaryContainer = t.accentTint, onPrimaryContainer = t.accentInk,
        secondary = t.ink2, onSecondary = t.bg, background = t.bg, onBackground = t.ink, surface = t.surface,
        onSurface = t.ink, surfaceVariant = t.raised, onSurfaceVariant = t.ink2, outline = t.ruleStrong,
        outlineVariant = t.rule, error = t.stop, onError = t.onStop, surfaceTint = t.surface,
        surfaceContainer = t.raised, surfaceContainerHigh = t.raised, surfaceContainerLow = t.surface,
    )
} else {
    lightColorScheme(
        primary = t.primary, onPrimary = t.onPrimary, primaryContainer = t.accentTint, onPrimaryContainer = t.accentInk,
        secondary = t.ink2, onSecondary = t.surface, background = t.bg, onBackground = t.ink, surface = t.surface,
        onSurface = t.ink, surfaceVariant = t.sunk, onSurfaceVariant = t.ink2, outline = t.ruleStrong,
        outlineVariant = t.rule, error = t.stop, onError = t.onStop, surfaceTint = t.surface,
        surfaceContainer = t.surface, surfaceContainerHigh = t.surface, surfaceContainerLow = t.surface,
    )
}

private fun typography(t: MyDeskTokens) = Typography(
    headlineSmall = t.type.title,
    titleLarge = t.type.heading,
    titleMedium = t.type.itemTitle,
    titleSmall = t.type.bodyStrong.copy(fontSize = 14.sp),
    bodyLarge = t.type.body,
    bodyMedium = t.type.body.copy(fontSize = 14.sp, lineHeight = 20.sp),
    bodySmall = t.type.caption,
    labelLarge = t.type.button.copy(fontSize = 15.sp),
    labelMedium = t.type.button.copy(fontSize = 14.sp),
    labelSmall = t.type.small,
)

/**
 * Provides the tokens for [choice] (Automatic follows the system: Precision
 * Light by day, Night Studio at night) plus a matching Material 3 scheme, so
 * stock components (dialogs, text fields, menus) fit the skin.
 */
@Composable
fun MyDeskTheme(
    choice: ThemeChoice,
    systemDark: Boolean,
    reducedMotion: Boolean,
    content: @Composable () -> Unit,
) {
    val t = tokensFor(choice.resolve(systemDark))
    val scheme = remember(t) { colorScheme(t) }
    val typography = remember(t) { typography(t) }
    CompositionLocalProvider(LocalTokens provides t, LocalReducedMotion provides reducedMotion) {
        MaterialTheme(
            colorScheme = scheme,
            typography = typography,
            shapes = Shapes(
                small = RoundedCornerShape(t.shapes.smallButton),
                medium = RoundedCornerShape(t.shapes.row),
                large = RoundedCornerShape(t.shapes.card),
            ),
            content = content,
        )
    }
}
