package app.mydesk.ui

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.core.view.WindowCompat
import app.mydesk.AppSettings
import app.mydesk.LocalNetwork
import app.mydesk.Notifications
import app.mydesk.ThemeChoice
import app.mydesk.capture.ScreenCaptureService
import app.mydesk.control.ControlService
import app.mydesk.core.Connection
import app.mydesk.core.CoreEvent
import app.mydesk.core.MyDeskCore
import app.mydesk.files.BrowseServer
import app.mydesk.files.FileSaver
import app.mydesk.files.MediaLibrary
import app.mydesk.update.UpdateAction
import app.mydesk.update.Updater
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext

private enum class Screen { Home, Scanner, Settings }

private enum class DialogKind { None, Accessibility, Battery, LocalNetwork, Notifications, TypeCode }

/** Home looks for paired PCs on the network this often while it is on screen. */
private const val DISCOVERY_EVERY_MS = 5_000L

class MainActivity : ComponentActivity() {
    /** Bumped in onResume so setup state (accessibility, battery) is re-read. */
    var resumeTick by mutableIntStateOf(0)
        private set

    /** Between onResume and onPause: Home's discovery only runs while the app is on screen. */
    var onScreen by mutableStateOf(false)
        private set

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        Updater.init(this)
        setContent {
            val choice by AppSettings.theme.collectAsState()
            val systemDark = isSystemInDarkTheme()
            // Re-read the animation setting whenever the user comes back to the app.
            val reduced = remember(resumeTick) { AppSettings.isReducedMotion(this) }
            MyDeskTheme(choice, systemDark, reduced) {
                val dark = MyDeskTheme.tokens.isDark
                val view = LocalView.current
                SideEffect {
                    // Status and navigation bar icons follow the chosen skin, not the system.
                    val controller = WindowCompat.getInsetsController(window, view)
                    controller.isAppearanceLightStatusBars = !dark
                    controller.isAppearanceLightNavigationBars = !dark
                }
                App(this, choice, systemDark)
            }
        }
    }

    override fun onResume() {
        super.onResume()
        MyDeskCore.uiVisible = true
        onScreen = true
        resumeTick++
        // Back from "Install unknown apps" or Android's install screen; and the 12-hourly check.
        Updater.onResume(this)
        Updater.maybeAutoCheck(this)
    }

    override fun onPause() {
        MyDeskCore.uiVisible = false
        onScreen = false
        // A browse prompt shown only as a dialog would wait unseen.
        BrowseServer.onUiHidden()
        super.onPause()
    }
}

private fun isIgnoringBattery(ctx: Context): Boolean =
    ctx.getSystemService(PowerManager::class.java)?.isIgnoringBatteryOptimizations(ctx.packageName) == true

private fun openSettings(activity: Activity, action: String, uri: Uri? = null, fallback: String? = null) {
    try {
        activity.startActivity(Intent(action).apply { if (uri != null) data = uri })
    } catch (e: ActivityNotFoundException) {
        if (fallback != null) {
            try {
                activity.startActivity(Intent(fallback))
            } catch (e2: ActivityNotFoundException) {
                MyDeskCore.say("Could not open Settings")
            }
        }
    }
}

@Composable
private fun App(activity: MainActivity, theme: ThemeChoice, systemDark: Boolean) {
    val t = MyDeskTheme.tokens
    val deviceName by MyDeskCore.deviceName.collectAsState()
    val deviceColor by AppSettings.deviceColor.collectAsState()
    val outgoing by MyDeskCore.outgoing.collectAsState()
    val fingerprint by MyDeskCore.fingerprint.collectAsState()
    val initError by MyDeskCore.initError.collectAsState()
    val connection by MyDeskCore.connection.collectAsState()
    val request by MyDeskCore.request.collectAsState()
    val trusted by MyDeskCore.trusted.collectAsState()
    val nearby by MyDeskCore.nearby.collectAsState()
    val searched by MyDeskCore.searched.collectAsState()
    val offers by MyDeskCore.fileOffers.collectAsState()
    val incoming by MyDeskCore.incoming.collectAsState()
    val incomingRate by MyDeskCore.incomingRate.collectAsState()
    val autoAccept by AppSettings.autoAcceptFiles.collectAsState()
    val sessionLog by MyDeskCore.sessionLog.collectAsState()
    val update by Updater.state.collectAsState()
    val browsePrompt by BrowseServer.prompt.collectAsState()
    val browseAskPermission by BrowseServer.askPermission.collectAsState()
    val browseAskAllFiles by BrowseServer.askAllFiles.collectAsState()
    val browsing by BrowseServer.status.collectAsState()

    var screen by rememberSaveable { mutableStateOf(Screen.Home) }
    var dialog by rememberSaveable { mutableStateOf(DialogKind.None) }
    var afterLan by remember { mutableStateOf<(() -> Unit)?>(null) }
    var acceptControl by rememberSaveable { mutableStateOf(true) }
    var acceptFiles by rememberSaveable { mutableStateOf(true) }
    // The capture consent in flight is for "Share screen" in a files-only
    // session, not for the Accept screen.
    var resumingScreen by rememberSaveable { mutableStateOf(false) }
    // Home was chosen during a session; the session keeps running (banner on Home).
    var sessionHome by rememberSaveable { mutableStateOf(false) }
    var seenSession by rememberSaveable { mutableStateOf<Long?>(null) }
    val sharingSince = (connection as? Connection.Sharing)?.sinceMs
    val snackbar = remember { SnackbarHostState() }
    val prefs = remember { activity.getSharedPreferences("ui", Context.MODE_PRIVATE) }

    val tick = activity.resumeTick
    val setup = remember(tick, dialog, connection) {
        SetupState(
            controlOn = ControlService.isActive(activity),
            batteryOk = isIgnoringBattery(activity),
            notificationsOk = Notifications.canPost(activity),
        )
    }

    LaunchedEffect(Unit) {
        MyDeskCore.messages.collect { snackbar.showSnackbar(it) }
    }

    // First launch after an update: Android often stops "MyDesk control" then (seen on a
    // Redmi), so offer "Turn remote control back on" at once instead of at the next session.
    var afterUpdate by rememberSaveable { mutableStateOf(Updater.consumeJustUpdated()) }
    LaunchedEffect(Unit) {
        if (!afterUpdate) return@LaunchedEffect
        // The service binds a moment after the process starts: don't take that for stuck.
        delay(1_500)
        if (Updater.ownBuild > 0) MyDeskCore.say("MyDesk was updated to build ${Updater.ownBuild}")
        snapshotFlow { dialog }.first { it == DialogKind.None }
        if (ControlService.isStuck(activity)) dialog = DialogKind.Accessibility
        afterUpdate = false
    }

    fun onUpdateAction(a: UpdateAction) {
        when (a) {
            UpdateAction.Check -> Updater.checkNow(activity)
            UpdateAction.Update -> Updater.startUpdate(activity)
            UpdateAction.Later -> Updater.later()
            UpdateAction.Cancel -> Updater.cancel()
            UpdateAction.AllowInstalls -> Updater.openInstallSettings(activity)
        }
    }

    // A new session opens on the session screen (not after a rotation).
    LaunchedEffect(sharingSince) {
        if (sharingSince != null && sharingSince != seenSession) {
            seenSession = sharingSince
            sessionHome = false
        }
    }

    // Paired PCs on this network (their IP may have changed since the last
    // session): probe every few seconds while Home is on screen and nothing
    // is connecting or connected; Connect probes once more by itself.
    val homeVisible = activity.onScreen && screen == Screen.Home && request == null &&
        connection is Connection.Idle && trusted.isNotEmpty()
    LaunchedEffect(homeVisible) {
        if (!homeVisible || LocalNetwork.needsRequest(activity)) return@LaunchedEffect
        MyDeskCore.startSearch()
        while (true) {
            withContext(Dispatchers.IO) { MyDeskCore.discoverNow() }
            delay(DISCOVERY_EVERY_MS)
        }
    }

    // The "is in control" overlay follows the skin too (it is rebuilt only if the skin changed).
    LaunchedEffect(t.id) {
        ControlService.instance?.setControlled(MyDeskCore.controllingPeer())
    }

    // ---- permission and system-screen launchers ---------------------------------

    val notificationsLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { }
    val lanLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        val next = afterLan
        afterLan = null
        if (ok) next?.invoke() else MyDeskCore.say("MyDesk can't reach your PC without local network access")
    }
    val storageLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { }
    // Photos, videos and music for a PC that is allowed to browse (docs/BROWSE.md).
    val mediaLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        BrowseServer.onPermissionResult()
    }
    LaunchedEffect(browseAskPermission, activity.onScreen) {
        if (!browseAskPermission || !activity.onScreen) return@LaunchedEffect
        BrowseServer.permissionAskStarted()
        try {
            mediaLauncher.launch(MediaLibrary.permissionsToRequest())
        } catch (e: ActivityNotFoundException) {
            BrowseServer.onPermissionResult()
        }
    }
    // "Browse all files" for a PC whose Files tab found nothing: Android's All files
    // access page (11+) or the storage permission (8-10). The waiting request goes on after.
    val allFilesPageLauncher = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        BrowseServer.onPermissionResult()
    }
    val allFilesLegacyLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        BrowseServer.onPermissionResult()
    }
    fun requestAllFiles() {
        BrowseServer.allFilesAnswered(opening = true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            for (intent in allFilesAccessIntents(activity)) {
                try {
                    allFilesPageLauncher.launch(intent)
                    return
                } catch (e: ActivityNotFoundException) {
                    // Some builds have only the list of apps: try that next.
                }
            }
            MyDeskCore.say("Could not open Settings")
            BrowseServer.onPermissionResult()
        } else {
            try {
                allFilesLegacyLauncher.launch(Manifest.permission.READ_EXTERNAL_STORAGE)
            } catch (e: ActivityNotFoundException) {
                BrowseServer.onPermissionResult()
            }
        }
    }
    // The files are opened and streamed as they are (no copy); the "Sending" card shows at once.
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) MyDeskCore.sendUris(uris)
    }
    /** After a session starts: the control service if control needs it, else (once) the battery exemption. */
    fun afterSessionStarted(control: Boolean) {
        if (control && !ControlService.isActive(activity)) {
            dialog = DialogKind.Accessibility
        } else if (!isIgnoringBattery(activity) && !prefs.getBoolean("asked_battery", false)) {
            prefs.edit().putBoolean("asked_battery", true).apply()
            dialog = DialogKind.Battery
        }
    }

    val projectionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val data = result.data
        val resuming = resumingScreen
        resumingScreen = false
        if (result.resultCode == Activity.RESULT_OK && data != null) {
            // Share screen again (files only -> screen), or the Accept screen's Allow.
            val sharing = if (resuming) MyDeskCore.resumeScreenShare() else MyDeskCore.onCaptureGranted(acceptControl, acceptFiles)
            if (sharing != null) {
                ScreenCaptureService.start(activity, result.resultCode, data, sharing.peer.name, sharing.control)
                if (resuming) {
                    if (sharing.control && !ControlService.isActive(activity)) dialog = DialogKind.Accessibility
                } else {
                    afterSessionStarted(sharing.control)
                }
            }
        } else if (resuming) {
            // The session goes on as files only.
            MyDeskCore.say("Screen sharing was not started")
        } else {
            MyDeskCore.decline()
            MyDeskCore.say("Screen sharing was not started")
        }
    }

    // Ask once for notifications (Android 13+), with an explainer first.
    LaunchedEffect(Unit) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !Notifications.canPost(activity) &&
            !prefs.getBoolean("asked_notifications", false)
        ) {
            dialog = DialogKind.Notifications
        }
    }

    /** Runs [action] once local network access is available (Android 17, targetSdk 37+). */
    fun withLan(action: () -> Unit) {
        if (LocalNetwork.needsRequest(activity)) {
            afterLan = action
            dialog = DialogKind.LocalNetwork
        } else {
            action()
        }
    }

    /** Android's capture consent; [resume]: for "Share screen" in a running files-only session. */
    fun startProjectionConsent(resume: Boolean) {
        val mpm = activity.getSystemService(MediaProjectionManager::class.java) ?: return
        val intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            // Full display only: opt out of single-app capture (API 34+).
            mpm.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
        } else {
            mpm.createScreenCaptureIntent()
        }
        resumingScreen = resume
        try {
            projectionLauncher.launch(intent)
        } catch (e: ActivityNotFoundException) {
            resumingScreen = false
            if (!resume) MyDeskCore.decline()
            MyDeskCore.say("This phone does not support screen sharing")
        }
    }

    fun acceptFile(o: CoreEvent.FileOffer) {
        if (FileSaver.needsLegacyPermission(activity)) storageLauncher.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE)
        MyDeskCore.acceptFile(o)
    }

    BackHandler(enabled = screen != Screen.Home && request == null) { screen = Screen.Home }
    // Back on the session screen goes Home; the session keeps running.
    BackHandler(enabled = screen == Screen.Home && request == null && sharingSince != null && !sessionHome) { sessionHome = true }
    // The Accept prompt needs an explicit answer.
    BackHandler(enabled = request != null) { }

    Box(Modifier.fillMaxSize()) {
        if (screen == Screen.Scanner) {
            ScannerScreen(
                lifecycleOwner = activity,
                onResult = { uri ->
                    screen = Screen.Home
                    MyDeskCore.dialUri(uri)
                },
                onClose = { screen = Screen.Home },
            )
        } else {
            Scaffold(
                containerColor = t.bg,
                snackbarHost = { SnackbarHost(snackbar) },
            ) { padding ->
                val c = connection
                val content = Modifier.padding(padding)
                if (screen == Screen.Settings) {
                    SettingsScreen(
                        theme = theme,
                        systemDark = systemDark,
                        deviceName = deviceName,
                        deviceColor = deviceColor,
                        fingerprint = fingerprint,
                        setup = setup,
                        resumeTick = tick,
                        autoAcceptFiles = autoAccept,
                        onAutoAcceptFiles = { AppSettings.setAutoAcceptFiles(it) },
                        onTheme = { AppSettings.setTheme(it) },
                        onColor = { MyDeskCore.setDeviceColor(it) },
                        onRename = { MyDeskCore.setDeviceName(it) },
                        onControl = { dialog = DialogKind.Accessibility },
                        onBattery = { dialog = DialogKind.Battery },
                        onNotifications = {
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                notificationsLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                            } else {
                                openSettings(activity, Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.packageName, null))
                            }
                        },
                        update = update,
                        sessionLive = c is Connection.Sharing,
                        onUpdateAction = ::onUpdateAction,
                        onBack = { screen = Screen.Home },
                        modifier = content,
                    )
                } else if (c is Connection.Sharing && !sessionHome) {
                    SessionScreen(
                        sharing = c,
                        deviceColor = deviceColor,
                        controlServiceOn = setup.controlOn,
                        offers = offers,
                        incoming = incoming,
                        incomingRate = incomingRate,
                        outgoing = outgoing,
                        log = sessionLog,
                        onViewOnly = { MyDeskCore.switchToViewOnly() },
                        onEnableControl = { dialog = DialogKind.Accessibility },
                        onStopScreen = { MyDeskCore.stopScreenShare() },
                        onShareScreen = { startProjectionConsent(resume = true) },
                        onAcceptFile = ::acceptFile,
                        onRejectFile = { MyDeskCore.rejectFile(it) },
                        onFileControl = { id, action -> MyDeskCore.fileControl(id, action) },
                        onSendFiles = { pickFiles.launch(arrayOf("*/*")) },
                        onHome = { sessionHome = true },
                        onStop = { MyDeskCore.stopSession() },
                        browsing = browsing,
                        onStopBrowsing = { BrowseServer.stopForSession() },
                        modifier = content,
                    )
                } else {
                    Column(content.fillMaxSize()) {
                        if (c is Connection.Sharing) {
                            SessionBanner(
                                sharing = c,
                                incoming = incoming,
                                onOpen = { sessionHome = false },
                                onStop = { MyDeskCore.stopSession() },
                            )
                        }
                        HomeScreen(
                            deviceName = deviceName,
                            deviceColor = deviceColor,
                            initError = initError,
                            connection = c,
                            trusted = trusted,
                            nearby = nearby.keys,
                            searched = searched,
                            outgoing = outgoing,
                            incoming = incoming,
                            incomingRate = incomingRate,
                            offers = offers,
                            onAcceptFile = ::acceptFile,
                            onRejectFile = { MyDeskCore.rejectFile(it) },
                            onFileControl = { id, action -> MyDeskCore.fileControl(id, action) },
                            onScan = { withLan { screen = Screen.Scanner } },
                            onTypeCode = { dialog = DialogKind.TypeCode },
                            onConnect = { d -> withLan { MyDeskCore.dialKnown(d) } },
                            onForget = { MyDeskCore.forget(it) },
                            onDisconnect = { MyDeskCore.stopSession() },
                            onCancelConnect = { MyDeskCore.cancelConnect() },
                            onSendFiles = { pickFiles.launch(arrayOf("*/*")) },
                            onSettings = { screen = Screen.Settings },
                            update = update,
                            onUpdateAction = ::onUpdateAction,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }

        val r = request
        if (r != null) {
            AcceptScreen(
                request = r,
                deviceColor = deviceColor,
                onAllow = { screenOn, control, files ->
                    acceptControl = control
                    acceptFiles = files
                    if (screenOn) {
                        startProjectionConsent(resume = false)
                    } else {
                        // Files only: no capture consent, no capture service.
                        val sharing = MyDeskCore.acceptRequest(screen = false, allowControl = false, allowFiles = files)
                        if (sharing != null) afterSessionStarted(control = false)
                    }
                },
                onDeny = { MyDeskCore.decline() },
            )
        }
    }

    val bp = browsePrompt
    if (bp != null && request == null) {
        BrowseConsentDialog(
            peerName = bp.peerName,
            onAllow = { always -> BrowseServer.answer(allow = true, always = always, key = bp.sessionKey) },
            onDeny = { BrowseServer.answer(allow = false, always = false, key = bp.sessionKey) },
        )
    }

    val askFiles = browseAskAllFiles
    if (askFiles != null && bp == null && request == null && activity.onScreen) {
        AllFilesDialog(
            peerName = askFiles,
            onAllow = ::requestAllFiles,
            onDismiss = { BrowseServer.allFilesAnswered(opening = false) },
        )
    }

    when (dialog) {
        DialogKind.None -> Unit
        DialogKind.Accessibility -> AccessibilityDisclosureDialog(
            stuck = ControlService.isStuck(activity),
            onAgree = {
                dialog = DialogKind.None
                openSettings(activity, Settings.ACTION_ACCESSIBILITY_SETTINGS)
            },
            onOpenAppInfo = {
                openSettings(activity, Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.packageName, null))
            },
            onDismiss = { dialog = DialogKind.None },
        )
        DialogKind.Battery -> BatteryDialog(
            onAllow = {
                dialog = DialogKind.None
                openSettings(
                    activity,
                    Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                    Uri.parse("package:${activity.packageName}"),
                    fallback = Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS,
                )
            },
            onDismiss = { dialog = DialogKind.None },
        )
        DialogKind.LocalNetwork -> LocalNetworkDialog(
            onContinue = {
                dialog = DialogKind.None
                lanLauncher.launch(LocalNetwork.PERMISSION)
            },
            onDismiss = {
                dialog = DialogKind.None
                afterLan = null
            },
        )
        DialogKind.Notifications -> NotificationsDialog(
            onContinue = {
                dialog = DialogKind.None
                prefs.edit().putBoolean("asked_notifications", true).apply()
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    notificationsLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            },
            onDismiss = {
                dialog = DialogKind.None
                prefs.edit().putBoolean("asked_notifications", true).apply()
            },
        )
        DialogKind.TypeCode -> TypeCodeDialog(
            onSubmit = { text ->
                dialog = DialogKind.None
                if (text.startsWith("mydesk:", ignoreCase = true)) {
                    withLan { MyDeskCore.dialUri(text) }
                } else {
                    MyDeskCore.say("That is not a MyDesk pairing link")
                }
            },
            onDismiss = { dialog = DialogKind.None },
        )
    }
}
