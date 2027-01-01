package app.mydesk.ui

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.RequiresApi
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.mydesk.AppSettings
import app.mydesk.ThemeChoice
import app.mydesk.ThemeId
import app.mydesk.core.MyDeskCore
import app.mydesk.files.MediaLibrary
import app.mydesk.update.UpdateAction
import app.mydesk.update.UpdatePhase
import app.mydesk.update.UpdateState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

data class SetupState(
    val controlOn: Boolean,
    val batteryOk: Boolean,
    val notificationsOk: Boolean,
)

private fun ThemeChoice.blurb(): String = when (this) {
    ThemeChoice.Automatic -> "Precision Light by day, Night Studio when your phone is dark"
    ThemeChoice.PrecisionLight -> "Light and exact, with one cobalt signal"
    ThemeChoice.NightStudio -> "Deep graphite; mint lights up only when live"
    ThemeChoice.WarmTactile -> "Warm paper, chunky buttons, devices as colour blocks"
}

/**
 * Settings: Appearance (theme, switches live), this device's colour, its
 * name, the setup checks (remote control, battery, notifications) and
 * updates (build number, Check for updates). [sessionLive]: Update waits.
 * [resumeTick] changes when the app comes back to the front (grants are re-read).
 */
@Composable
fun SettingsScreen(
    theme: ThemeChoice,
    systemDark: Boolean,
    deviceName: String,
    deviceColor: Int,
    fingerprint: String,
    setup: SetupState,
    resumeTick: Int,
    autoAcceptFiles: Boolean,
    onAutoAcceptFiles: (Boolean) -> Unit,
    onTheme: (ThemeChoice) -> Unit,
    onColor: (Int) -> Unit,
    onRename: (String) -> Unit,
    onControl: () -> Unit,
    onBattery: () -> Unit,
    onNotifications: () -> Unit,
    update: UpdateState,
    sessionLive: Boolean,
    onUpdateAction: (UpdateAction) -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val t = MyDeskTheme.tokens
    Column(
        modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 28.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        ScreenHeader("Settings", onBack)

        // Appearance
        SectionLabel("Appearance", Modifier.padding(top = 8.dp))
        MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp), spacing = 0.dp) {
            Column(Modifier.selectableGroup()) {
                ThemeChoice.entries.forEachIndexed { i, choice ->
                    if (i > 0) HorizontalDivider(color = t.rule, thickness = 1.dp)
                    ThemeRow(choice, systemDark, selected = choice == theme) { onTheme(choice) }
                }
            }
        }

        // This device's colour
        SectionLabel("This device's colour", Modifier.padding(top = 10.dp))
        MdCard(spacing = 14.dp) {
            Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.SpaceBetween) {
                for (slot in 0 until app.mydesk.AppSettings.COLOR_SLOTS) {
                    ColorSwatch(slot, selected = slot == deviceColor, onClick = { onColor(slot) })
                }
            }
            Text(
                "Your devices show this phone in ${t.swatch(deviceColor).name}, in every theme. A change reaches them the next time you connect.",
                style = t.type.caption,
                color = t.ink2,
            )
        }

        // Device name
        SectionLabel("Device name", Modifier.padding(top = 10.dp))
        MdCard(spacing = 12.dp) {
            var text by rememberSaveable(deviceName) { mutableStateOf(deviceName) }
            val focus = LocalFocusManager.current
            val changed = text.trim().isNotEmpty() && text.trim() != deviceName
            OutlinedTextField(
                value = text,
                onValueChange = { if (it.length <= 64) text = it },
                singleLine = true,
                textStyle = t.type.body.copy(color = t.ink),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = {
                    if (changed) onRename(text.trim())
                    focus.clearFocus()
                }),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = t.accent,
                    unfocusedBorderColor = t.ruleStrong,
                    cursorColor = t.accent,
                    focusedTextColor = t.ink,
                    unfocusedTextColor = t.ink,
                ),
                shape = RoundedCornerShape(t.shapes.smallButton),
                modifier = Modifier.fillMaxWidth(),
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Shown on your PC when you connect.", style = t.type.caption, color = t.ink2, modifier = Modifier.weight(1f))
                MdButton(
                    "Save",
                    {
                        onRename(text.trim())
                        focus.clearFocus()
                    },
                    kind = ButtonKind.Tonal,
                    height = 40.dp,
                    fill = false,
                    enabled = changed,
                    fontSize = 14,
                )
            }
        }

        // Files
        SectionLabel("Files", Modifier.padding(top = 10.dp))
        MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp, vertical = 6.dp), spacing = 0.dp) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .defaultMinSize(minHeight = 64.dp)
                    .toggleable(value = autoAcceptFiles, role = Role.Switch, onValueChange = onAutoAcceptFiles)
                    .padding(vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(Modifier.weight(1f)) {
                    Text("Automatically accept files from your devices", style = t.type.bodyStrong, color = t.ink)
                    Text(
                        if (autoAcceptFiles) {
                            "Files from paired devices go straight to Downloads/MyDesk, if there is room."
                        } else {
                            "You choose Save or Decline for each file, in a notification and here."
                        },
                        style = t.type.caption,
                        color = t.ink2,
                        modifier = Modifier.padding(top = 2.dp),
                    )
                }
                SwitchMark(autoAcceptFiles)
            }
        }
        if (!autoAcceptFiles && !setup.notificationsOk) {
            CautionNote("Notifications are off, so you will only see incoming files when MyDesk is open.")
        }

        // Browsing (docs/BROWSE.md)
        SectionLabel("Browsing", Modifier.padding(top = 10.dp))
        BrowsingCards(resumeTick)

        // Floating duck
        SectionLabel("Floating duck", Modifier.padding(top = 10.dp))
        FloatingDuckCard(controlOn = setup.controlOn)

        // Setup
        SectionLabel("Permissions", Modifier.padding(top = 10.dp))
        MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp, vertical = 6.dp), spacing = 0.dp) {
            SetupRow("Remote control", if (setup.controlOn) "On" else "Off · needed for your PC to tap and type", setup.controlOn, "Turn on", onControl)
            HorizontalDivider(color = t.rule, thickness = 1.dp)
            SetupRow("Battery", if (setup.batteryOk) "Unrestricted" else "May pause long sessions", setup.batteryOk, "Allow", onBattery)
            HorizontalDivider(color = t.rule, thickness = 1.dp)
            SetupRow("Notifications", if (setup.notificationsOk) "On" else "Off · you may miss requests", setup.notificationsOk, "Allow", onNotifications)
        }

        // Updates
        SectionLabel("Updates", Modifier.padding(top = 10.dp))
        UpdatesCard(update, onUpdateAction)
        if (update.available != null) UpdateCard(update, live = sessionLive, onAction = onUpdateAction, showLater = false)

        // About
        SectionLabel("This phone's fingerprint", Modifier.padding(top = 10.dp))
        Text(fingerprint.ifEmpty { "—" }, style = t.type.code, color = t.ink)
        Text(
            "Your PC shows the same code when you pair. MyDesk has no account and sends no telemetry; everything stays on " +
                "your local network. The only internet request is the update check (and download) from GitHub.",
            style = t.type.caption,
            color = t.ink2,
        )
    }
}

/**
 * Settings > Floating duck: the switch, and "Display over other apps", which
 * the duck needs when MyDesk control (its accessibility overlay) is off.
 * The grant is re-read every second while this screen shows, so coming
 * back from the system page updates it.
 */
@Composable
private fun FloatingDuckCard(controlOn: Boolean) {
    val t = MyDeskTheme.tokens
    val context = LocalContext.current
    val duckOn by AppSettings.floatingDuck.collectAsState()
    var overlayOk by remember { mutableStateOf(Settings.canDrawOverlays(context)) }
    LaunchedEffect(context) {
        while (true) {
            overlayOk = Settings.canDrawOverlays(context)
            delay(1_000)
        }
    }
    MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp, vertical = 6.dp), spacing = 0.dp) {
        Row(
            Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = 64.dp)
                .toggleable(value = duckOn, role = Role.Switch, onValueChange = { AppSettings.setFloatingDuck(it) })
                .padding(vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f)) {
                Text("Show the duck during sessions", style = t.type.bodyStrong, color = t.ink)
                Text(
                    if (duckOn) {
                        "When you leave MyDesk, a duck peeks from the screen edge. Tap it to stop, send files or pause a transfer; drag it to move it."
                    } else {
                        "Off. While your PC is in control, a red bar with Stop still shows at the top of the screen."
                    },
                    style = t.type.caption,
                    color = t.ink2,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
            SwitchMark(duckOn)
        }
        if (duckOn) {
            HorizontalDivider(color = t.rule, thickness = 1.dp)
            val status = when {
                overlayOk -> "Allowed"
                controlOn -> "Off · the duck shows only while Remote control is on"
                else -> "Off · needed for the duck"
            }
            SetupRow("Display over other apps", status, overlayOk, "Allow") { openOverlaySettings(context) }
        }
    }
}

/**
 * Settings > Browsing: "browse all files" (All files access, or the storage
 * permission on Android 8-10), else the folders paired devices may browse in
 * their Files tab (added with the system folder picker, with a persisted read
 * grant), and the devices that may browse without asking ("Always allow").
 * Either way a PC still needs the browse consent of the session.
 */
@Composable
private fun BrowsingCards(resumeTick: Int) {
    val t = MyDeskTheme.tokens
    val context = LocalContext.current
    var allFiles by remember { mutableStateOf(MediaLibrary.allFilesAccess(context)) }
    // Back from Android's page (or its permission dialog) resumes the activity.
    LaunchedEffect(resumeTick) { allFiles = MediaLibrary.allFilesAccess(context) }
    val legacyStorage = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        allFiles = MediaLibrary.allFilesAccess(context)
        // After "Don't ask again" Android answers no without a dialog.
        if (!ok) MyDeskCore.say("Android didn't allow it. You can allow Files and media for MyDesk in App info.")
    }
    val folders by AppSettings.sharedFolders.collectAsState()
    val always by AppSettings.browseAlways.collectAsState()
    val trusted by MyDeskCore.trusted.collectAsState()
    var names by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    LaunchedEffect(folders) {
        // A provider query per folder: off the main thread.
        names = withContext(Dispatchers.IO) { folders.associateWith { MediaLibrary.folderName(context, it) } }
    }
    val pickFolder = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) shareFolder(context, uri)
    }
    MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp, vertical = 6.dp), spacing = 0.dp) {
        Row(
            Modifier.fillMaxWidth().defaultMinSize(minHeight = 60.dp).padding(vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(Modifier.weight(1f)) {
                Text("Let other devices browse all files", style = t.type.bodyStrong, color = t.ink)
                Text(
                    if (allFiles) "Allowed" else "Not allowed",
                    style = t.type.caption,
                    color = if (allFiles) t.onlineText else t.ink2,
                    modifier = Modifier.padding(top = 2.dp).semantics { liveRegion = LiveRegionMode.Polite },
                )
                Text(
                    "Your PC's Files tab shows internal storage and SD cards. A PC still needs your OK to browse, as before.",
                    style = t.type.caption,
                    color = t.ink2,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
            MdButton(
                if (allFiles) "Change" else "Allow",
                {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        openAllFilesSettings(context)
                    } else if (!allFiles) {
                        legacyStorage.launch(Manifest.permission.READ_EXTERNAL_STORAGE)
                    } else {
                        // Android 8-10: a granted permission is taken back in App info.
                        openAppDetails(context)
                    }
                },
                kind = ButtonKind.Tonal,
                height = 40.dp,
                fill = false,
                fontSize = 14,
            )
        }
    }
    MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp, vertical = 6.dp), spacing = 0.dp) {
        Column(Modifier.padding(vertical = 10.dp)) {
            Text("Or share only some folders", style = t.type.bodyStrong, color = t.ink)
            Text(
                if (allFiles) {
                    "Not needed while all files are allowed. Photos, videos and music come from your gallery, once you allow it."
                } else {
                    "Your PC's Files tab shows only these folders. Photos, videos and music come from your gallery, once you allow it."
                },
                style = t.type.caption,
                color = t.ink2,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
        folders.forEach { f ->
            HorizontalDivider(color = t.rule, thickness = 1.dp)
            RemovableRow(MdIcons.Folder, names[f] ?: "…", "Remove") { unshareFolder(context, f) }
        }
        HorizontalDivider(color = t.rule, thickness = 1.dp)
        Row(
            Modifier.fillMaxWidth().defaultMinSize(minHeight = 60.dp).padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                if (folders.isEmpty()) "None yet. Download/MyDesk is a good start." else "Folders inside them are shared too.",
                style = t.type.caption,
                color = t.ink2,
                modifier = Modifier.weight(1f),
            )
            MdButton(
                "Add folder",
                {
                    // Opens in Download; Android 11+ won't share all of Download, only a folder in it.
                    val start = DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:Download")
                    try {
                        pickFolder.launch(start)
                    } catch (e: ActivityNotFoundException) {
                        MyDeskCore.say("This phone has no folder picker")
                    }
                },
                kind = ButtonKind.Tonal,
                height = 40.dp,
                fill = false,
                fontSize = 14,
            )
        }
    }
    MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp, vertical = 6.dp), spacing = 0.dp) {
        Column(Modifier.padding(vertical = 10.dp)) {
            Text("Allowed without asking", style = t.type.bodyStrong, color = t.ink)
            Text(
                if (always.isEmpty()) {
                    "None. When a PC asks to browse, tick \"Always allow\" to skip the question next time."
                } else {
                    "These can browse this phone in any session that allows files."
                },
                style = t.type.caption,
                color = t.ink2,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
        always.sorted().forEach { id ->
            HorizontalDivider(color = t.rule, thickness = 1.dp)
            val name = trusted.firstOrNull { it.id == id }?.name ?: "A device you forgot"
            RemovableRow(MdIcons.Monitor, name, "Remove") { AppSettings.setBrowseAlways(id, false) }
        }
    }
}

@Composable
private fun RemovableRow(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, action: String, onAction: () -> Unit) {
    val t = MyDeskTheme.tokens
    Row(
        Modifier.fillMaxWidth().defaultMinSize(minHeight = 56.dp).padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        IconTile(icon, size = 36.dp, fill = t.sunk, tint = t.ink2)
        Text(title, style = t.type.bodyStrong, color = t.ink, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        MdButton(action, onAction, kind = ButtonKind.Secondary, height = 36.dp, fill = false, fontSize = 14)
    }
}

/** Keeps read access to a picked folder across restarts, then lists it. */
private fun shareFolder(context: Context, tree: Uri) {
    try {
        context.contentResolver.takePersistableUriPermission(tree, Intent.FLAG_GRANT_READ_URI_PERMISSION)
    } catch (e: SecurityException) {
        MyDeskCore.say("Android didn't let MyDesk keep access to that folder")
        return
    }
    AppSettings.addSharedFolder(tree.toString())
}

private fun unshareFolder(context: Context, tree: String) {
    AppSettings.removeSharedFolder(tree)
    try {
        context.contentResolver.releasePersistableUriPermission(Uri.parse(tree), Intent.FLAG_GRANT_READ_URI_PERMISSION)
    } catch (e: SecurityException) {
        // Already gone (the grant was revoked or the folder deleted).
    }
}

/** Android's All files access page: this app's switch, else the list of apps. */
@RequiresApi(Build.VERSION_CODES.R)
internal fun allFilesAccessIntents(context: Context): List<Intent> = listOf(
    Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.fromParts("package", context.packageName, null)),
    Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION),
)

@RequiresApi(Build.VERSION_CODES.R)
private fun openAllFilesSettings(context: Context) {
    for (intent in allFilesAccessIntents(context)) {
        try {
            context.startActivity(intent)
            return
        } catch (e: ActivityNotFoundException) {
            // Try the next one.
        }
    }
    MyDeskCore.say("Could not open Settings")
}

private fun openAppDetails(context: Context) {
    try {
        context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
    } catch (e: ActivityNotFoundException) {
        MyDeskCore.say("Could not open Settings")
    }
}

private fun openOverlaySettings(context: Context) {
    try {
        context.startActivity(Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.fromParts("package", context.packageName, null)))
    } catch (e: ActivityNotFoundException) {
        try {
            context.startActivity(Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION))
        } catch (e2: ActivityNotFoundException) {
            MyDeskCore.say("Could not open Settings")
        }
    }
}

/** Settings > Updates: this build, where the check stands, and "Check for updates". */
@Composable
private fun UpdatesCard(update: UpdateState, onAction: (UpdateAction) -> Unit) {
    val t = MyDeskTheme.tokens
    val available = update.available
    val upToDate = update.canCheck && !update.checking && available == null && update.lastCheckedMs > 0
    val status = when {
        !update.canCheck -> "Built outside GitHub Releases, so it doesn't check for updates."
        update.checking -> "Checking GitHub…"
        available != null -> "Build ${available.build} is ready"
        update.lastCheckedMs > 0 -> "Up to date · checked ${ago(update.lastCheckedMs)}"
        else -> "Checks GitHub at most twice a day, only when this phone is online."
    }
    MdCard(spacing = 12.dp) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(Modifier.weight(1f)) {
                Text(
                    if (update.ownBuild > 0) "MyDesk build ${update.ownBuild}" else "MyDesk development build",
                    style = t.type.bodyStrong,
                    color = t.ink,
                )
                Text(
                    status,
                    style = t.type.caption,
                    color = if (upToDate) t.onlineText else t.ink2,
                    modifier = Modifier.padding(top = 2.dp).semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            if (update.canCheck) {
                MdButton(
                    if (update.checking) "Checking…" else "Check for updates",
                    { onAction(UpdateAction.Check) },
                    kind = ButtonKind.Tonal,
                    height = 40.dp,
                    fill = false,
                    enabled = !update.checking && update.phase == UpdatePhase.Idle,
                    fontSize = 14,
                )
            }
        }
        // Problems from the manual check (no release, private repo, offline...). Success shows in the status line.
        val note = update.note
        if (note != null && note.problem) CautionNote(note.text)
    }
}

/** "just now", "5 min ago", "3 h ago", then days. */
private fun ago(wallMs: Long): String {
    val d = (System.currentTimeMillis() - wallMs).coerceAtLeast(0L)
    return when {
        d < 60_000L -> "just now"
        d < 3_600_000L -> "${d / 60_000L} min ago"
        d < 86_400_000L -> "${d / 3_600_000L} h ago"
        else -> relativeDay(wallMs / 1000L)
    }
}

@Composable
private fun ThemeRow(choice: ThemeChoice, systemDark: Boolean, selected: Boolean, onClick: () -> Unit) {
    val t = MyDeskTheme.tokens
    Row(
        Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 64.dp)
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick)
            .padding(vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ThemePreview(choice)
        Column(Modifier.weight(1f)) {
            val now = if (choice == ThemeChoice.Automatic) (if (systemDark) " · now Night Studio" else " · now Precision Light") else ""
            Text(choice.label + now, style = t.type.itemTitle, color = t.ink)
            Text(choice.blurb(), style = t.type.small, color = t.ink2, modifier = Modifier.padding(top = 2.dp))
        }
        RadioMark(selected)
    }
}

/** A small swatch of a theme: its window, a card and its accent (Automatic shows both halves). */
@Composable
private fun ThemePreview(choice: ThemeChoice) {
    val outline = MyDeskTheme.tokens.rule
    val ids = when (choice) {
        ThemeChoice.Automatic -> listOf(ThemeId.Precision, ThemeId.Night)
        ThemeChoice.PrecisionLight -> listOf(ThemeId.Precision)
        ThemeChoice.NightStudio -> listOf(ThemeId.Night)
        ThemeChoice.WarmTactile -> listOf(ThemeId.Warm)
    }
    val shape = RoundedCornerShape(10.dp)
    Canvas(
        Modifier
            .size(44.dp)
            .clip(shape)
            .border(1.dp, outline, shape),
    ) {
        val parts = ids.map { tokensFor(it) }
        val w = size.width / parts.size
        parts.forEachIndexed { i, p ->
            val x = i * w
            drawRect(p.bg, Offset(x, 0f), androidx.compose.ui.geometry.Size(w, size.height))
            drawRect(p.surface, Offset(x + w * 0.18f, size.height * 0.22f), androidx.compose.ui.geometry.Size(w * 0.64f, size.height * 0.4f))
            drawCircle(p.accent, radius = size.minDimension * 0.09f, center = Offset(x + w / 2f, size.height * 0.78f))
        }
    }
}

@Composable
private fun ColorSwatch(slot: Int, selected: Boolean, onClick: () -> Unit) {
    val t = MyDeskTheme.tokens
    val ring = if (selected) t.selectedBorder else Color.Transparent
    Box(
        Modifier
            .size(48.dp)
            .clip(RoundedCornerShape(16.dp))
            .border(2.dp, ring, RoundedCornerShape(16.dp))
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick)
            .semantics { contentDescription = t.swatch(slot).name },
        contentAlignment = Alignment.Center,
    ) {
        DeviceAvatar(DeviceIdentity(t.swatch(slot).name, slot, DeviceKind.Phone), 36.dp)
    }
}

@Composable
private fun SetupRow(title: String, status: String, ok: Boolean, action: String, onAction: () -> Unit) {
    val t = MyDeskTheme.tokens
    Row(
        Modifier.fillMaxWidth().defaultMinSize(minHeight = 60.dp).padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = t.type.bodyStrong, color = t.ink)
            Text(status, style = t.type.caption, color = if (ok) t.onlineText else t.ink2)
        }
        if (!ok) MdButton(action, onAction, kind = ButtonKind.Tonal, height = 40.dp, fill = false, fontSize = 14)
    }
}
