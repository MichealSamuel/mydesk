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
    private const val KEY_DUCK = "floating_duck"
    private const val KEY_DUCK_RIGHT = "duck_right"
    private const val KEY_DUCK_Y = "duck_y"
    private const val KEY_SHARED_FOLDERS = "browse_shared_folders"
    private const val KEY_BROWSE_ALWAYS = "browse_always_allow"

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

    private val _floatingDuck = MutableStateFlow(true)

    /** Settings > Floating duck: the duck at the screen edge during a session (default on). */
    val floatingDuck: StateFlow<Boolean> = _floatingDuck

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
        _floatingDuck.value = p.getBoolean(KEY_DUCK, true)
        _sharedFolders.value = p.getString(KEY_SHARED_FOLDERS, null).orEmpty().split('\n').filter { it.isNotBlank() }
        _browseAlways.value = p.getStringSet(KEY_BROWSE_ALWAYS, null)?.toSet().orEmpty()
    }

    /**
     * Settings > Browsing: folders (SAF tree URIs, with a persisted read
     * grant) that paired devices may browse, in the order they were added.
     */
    private val _sharedFolders = MutableStateFlow<List<String>>(emptyList())
    val sharedFolders: StateFlow<List<String>> = _sharedFolders

    /** Trusted device ids whose browse requests need no prompt ("Always allow"). */
    private val _browseAlways = MutableStateFlow<Set<String>>(emptySet())
    val browseAlways: StateFlow<Set<String>> = _browseAlways

    fun addSharedFolder(treeUri: String) {
        if (treeUri in _sharedFolders.value) return
        _sharedFolders.value = _sharedFolders.value + treeUri
        // Newline-joined: a string set would lose the order. URI strings never hold a raw newline.
        prefs?.edit()?.putString(KEY_SHARED_FOLDERS, _sharedFolders.value.joinToString("\n"))?.apply()
    }

    fun removeSharedFolder(treeUri: String) {
        _sharedFolders.value = _sharedFolders.value - treeUri
        prefs?.edit()?.putString(KEY_SHARED_FOLDERS, _sharedFolders.value.joinToString("\n"))?.apply()
    }

    fun setBrowseAlways(deviceId: String, on: Boolean) {
        _browseAlways.value = if (on) _browseAlways.value + deviceId else _browseAlways.value - deviceId
        // A copy: SharedPreferences must not be handed a set it may keep.
        prefs?.edit()?.putStringSet(KEY_BROWSE_ALWAYS, HashSet(_browseAlways.value))?.apply()
    }

    fun setFloatingDuck(on: Boolean) {
        _floatingDuck.value = on
        prefs?.edit()?.putBoolean(KEY_DUCK, on)?.apply()
    }

    /** Where the user left the duck: right edge (else left), and its height as a fraction 0..1. */
    fun duckRight(): Boolean = prefs?.getBoolean(KEY_DUCK_RIGHT, true) ?: true

    fun duckY(): Float = (prefs?.getFloat(KEY_DUCK_Y, 0.35f) ?: 0.35f).coerceIn(0f, 1f)

    fun setDuckPosition(right: Boolean, y: Float) {
        prefs?.edit()?.putBoolean(KEY_DUCK_RIGHT, right)?.putFloat(KEY_DUCK_Y, y.coerceIn(0f, 1f))?.apply()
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
