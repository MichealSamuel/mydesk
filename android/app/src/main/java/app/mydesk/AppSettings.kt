package app.mydesk

import android.content.Context
import android.content.SharedPreferences
import android.content.res.Configuration
import android.provider.Settings
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlin.random.Random

/** Theme setting (Settings > Appearance). [key] is what is stored. */
enum class ThemeChoice(val key: String, val label: String) {
    Automatic("auto", "Automatic"),
    PrecisionLight("precision", "Precision Light"),
    NightStudio("night", "Night Studio"),
    WarmTactile("warm", "Warm Tactile"),
    ;

    companion object {
        fun fromKey(key: String?): ThemeChoice = entries.firstOrNull { it.key == key } ?: Automatic
    }
}

/** The three skins of docs/design/v2/THEMES.md. */
enum class ThemeId { Precision, Night, Warm }

fun ThemeChoice.resolve(systemDark: Boolean): ThemeId = when (this) {
    ThemeChoice.Automatic -> if (systemDark) ThemeId.Night else ThemeId.Precision
    ThemeChoice.PrecisionLight -> ThemeId.Precision
    ThemeChoice.NightStudio -> ThemeId.Night
    ThemeChoice.WarmTactile -> ThemeId.Warm
}

/**
 * Per-device settings, stored in SharedPreferences: theme, this device's
 * identity colour slot (random at first run), an optional name override and
 * whether files from paired devices are accepted automatically.
 * Values are exposed as StateFlows so the UI and the core switch live.
 */
object AppSettings {
    /** Number of identity colour slots (mydesk_core::proto::COLOR_SLOTS). */
    const val COLOR_SLOTS = 6

    private const val FILE = "settings"
    private const val KEY_THEME = "theme"
    private const val KEY_COLOR = "device_color"
    private const val KEY_NAME = "device_name"
    private const val KEY_AUTO_ACCEPT = "auto_accept_files"

    private var prefs: SharedPreferences? = null

    private val _theme = MutableStateFlow(ThemeChoice.Automatic)
    val theme: StateFlow<ThemeChoice> = _theme

    private val _deviceColor = MutableStateFlow(0)
    val deviceColor: StateFlow<Int> = _deviceColor

    private val _deviceName = MutableStateFlow<String?>(null)

    /** The name the user typed in Settings, or null to use the system device name. */
    val deviceNameOverride: StateFlow<String?> = _deviceName

    private val _autoAcceptFiles = MutableStateFlow(false)

    /** Settings > Files: "Automatically accept files from your devices" (default on). */
    val autoAcceptFiles: StateFlow<Boolean> = _autoAcceptFiles

    fun init(context: Context) {
        if (prefs != null) return
        val p = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)
        prefs = p
        _theme.value = ThemeChoice.fromKey(p.getString(KEY_THEME, null))
        if (!p.contains(KEY_COLOR)) {
            // First run: pick a random identity colour and keep it.
            p.edit().putInt(KEY_COLOR, Random.nextInt(COLOR_SLOTS)).apply()
        }
        _deviceColor.value = p.getInt(KEY_COLOR, 0).mod(COLOR_SLOTS)
        _deviceName.value = p.getString(KEY_NAME, null)?.takeIf { it.isNotBlank() }
        _autoAcceptFiles.value = p.getBoolean(KEY_AUTO_ACCEPT, false)
    }

    fun setAutoAcceptFiles(on: Boolean) {
        _autoAcceptFiles.value = on
        prefs?.edit()?.putBoolean(KEY_AUTO_ACCEPT, on)?.apply()
    }

    fun setTheme(choice: ThemeChoice) {
        _theme.value = choice
        prefs?.edit()?.putString(KEY_THEME, choice.key)?.apply()
    }

    fun setDeviceColor(slot: Int) {
        val s = slot.mod(COLOR_SLOTS)
        _deviceColor.value = s
        prefs?.edit()?.putInt(KEY_COLOR, s)?.apply()
    }

    fun setDeviceName(name: String?) {
        val n = name?.trim()?.takeIf { it.isNotEmpty() }
        _deviceName.value = n
        val editor = prefs?.edit() ?: return
        if (n == null) editor.remove(KEY_NAME) else editor.putString(KEY_NAME, n)
        editor.apply()
    }

    fun isSystemDark(context: Context): Boolean =
        (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES

    /** The skin in use right now (for views outside Compose, like the control pill). */
    fun currentThemeId(context: Context): ThemeId = _theme.value.resolve(isSystemDark(context))

    /**
     * True when the user turned animations off (Developer options or
     * Accessibility > Remove animations both set the animator scale to 0).
     */
    fun isReducedMotion(context: Context): Boolean =
        Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
}
