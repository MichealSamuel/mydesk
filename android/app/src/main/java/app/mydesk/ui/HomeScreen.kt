package app.mydesk.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.mydesk.core.Connection
import app.mydesk.core.CoreEvent
import app.mydesk.core.FileItem
import app.mydesk.core.OutgoingBatch
import app.mydesk.core.Rate
import app.mydesk.core.TrustedDevice
import app.mydesk.update.UpdateAction
import app.mydesk.update.UpdatePhase
import app.mydesk.update.UpdateState

/** This phone, as the renderers draw it. */
fun me(name: String, color: Int) = DeviceIdentity(name, color, DeviceKind.Phone)

/**
 * A paired device. Phase 0 only pairs phones with PCs, and the trust store
 * does not record the platform yet, so paired devices are drawn as desktops.
 */
fun TrustedDevice.identity(online: Boolean) = DeviceIdentity(name, color, DeviceKind.Desktop, online)

/** Home (docs/design/v2/a/PhoneHome.dc.html). */
@Composable
fun HomeScreen(
    deviceName: String,
    deviceColor: Int,
    initError: String?,
    connection: Connection,
    trusted: List<TrustedDevice>,
    outgoing: OutgoingBatch?,
    incoming: List<FileItem>,
    incomingRate: Rate?,
    offers: List<CoreEvent.FileOffer>,
    onAcceptFile: (CoreEvent.FileOffer) -> Unit,
    onRejectFile: (CoreEvent.FileOffer) -> Unit,
    onFileControl: (Long, Int) -> Unit,
    onScan: () -> Unit,
    onTypeCode: () -> Unit,
    onConnect: (TrustedDevice) -> Unit,
    onForget: (TrustedDevice) -> Unit,
    onDisconnect: () -> Unit,
    onCancelConnect: () -> Unit,
    onSendFiles: () -> Unit,
    onSettings: () -> Unit,
    update: UpdateState,
    onUpdateAction: (UpdateAction) -> Unit,
    /** Ids of paired PCs that answered discovery just now. */
    nearby: Set<String> = emptySet(),
    /** A discovery round finished since Home appeared, so "not found" means something. */
    searched: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val t = MyDeskTheme.tokens
    val myself = me(deviceName, deviceColor)
    val connectedId = when (connection) {
        is Connection.Connected -> connection.peer.id
        is Connection.Sharing -> connection.peer.id
        else -> null
    }
    Column(
        modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(22.dp),
    ) {
        // Header: mark + wordmark, settings.
        Row(Modifier.fillMaxWidth().height(48.dp), verticalAlignment = Alignment.CenterVertically) {
            BrandMark(28.dp)
            Text("MyDesk", style = t.type.heading, color = t.ink, modifier = Modifier.padding(start = 9.dp).weight(1f))
            Box(
                Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(t.shapes.smallButton))
                    .clickable(role = Role.Button, onClickLabel = "Settings", onClick = onSettings)
                    .semantics { contentDescription = "Settings" },
                contentAlignment = Alignment.Center,
            ) {
                Icon(MdIcons.Settings, contentDescription = null, tint = t.ink2, modifier = Modifier.size(20.dp))
            }
        }

        if (initError != null) CautionNote("MyDesk could not start its secure core: $initError")

        // 01 - This phone
        MdCard {
            Row(verticalAlignment = Alignment.CenterVertically) {
                DeviceAvatar(myself, 52.dp)
                Column(Modifier.padding(start = 14.dp)) {
                    SectionLabel("This phone · ${t.swatch(deviceColor).name}")
                    Text(
                        deviceName,
                        style = t.type.title.copy(lineHeight = t.type.title.fontSize * 1.17f),
                        color = t.ink,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(top = 2.dp),
                    )
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                MdButton("Scan PC code", onScan, icon = MdIcons.Scan, enabled = initError == null)
                MdButton("Type a code instead", onTypeCode, kind = ButtonKind.Quiet, height = 44.dp, enabled = initError == null)
            }
        }

        ConnectionCard(connection, myself, onDisconnect, onCancelConnect)

        // A new build: calm, dismissable ("Later" hides it for a day; Settings still has it).
        if (update.available != null && (update.phase != UpdatePhase.Idle || !update.snoozed)) {
            UpdateCard(update, live = connection is Connection.Sharing, onAction = onUpdateAction)
        }

        val from = when (connection) {
            is Connection.Connected -> connection.peer
            is Connection.Sharing -> connection.peer
            else -> null
        }
        offers.forEach { o ->
            IncomingFileCard(o, from?.name ?: "Your PC", from?.color, onAccept = { onAcceptFile(o) }, onDecline = { onRejectFile(o) })
        }
        if (incoming.isNotEmpty()) {
            ReceivingCard(incoming, incomingRate, myself, DeviceIdentity(from?.name ?: "Your PC", from?.color, DeviceKind.Desktop), onFileControl)
        }
        if (outgoing != null && !outgoing.finished && outgoing.error == null) {
            SendingCard(
                outgoing,
                connecting = connection is Connection.Connecting,
                myself = myself,
                target = DeviceIdentity(outgoing.targetName, outgoing.targetColor, DeviceKind.Desktop),
                onControl = onFileControl,
            )
        }

        // Your devices
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            SectionLabel("Your devices")
            MdCard(radius = t.shapes.listCard, padding = PaddingValues(horizontal = 16.dp), spacing = 0.dp) {
                if (trusted.isEmpty()) {
                    Row(Modifier.padding(vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                        DeviceAvatar(DeviceIdentity("", null, DeviceKind.Desktop), 44.dp)
                        Text(
                            "No paired devices yet. Open MyDesk on your PC and scan its code.",
                            style = t.type.caption,
                            color = t.ink2,
                            modifier = Modifier.padding(start = 12.dp).weight(1f),
                        )
                    }
                }
                trusted.forEachIndexed { i, d ->
                    if (i > 0) HorizontalDivider(color = t.rule, thickness = 1.dp)
                    DeviceRow(
                        d,
                        connected = d.id == connectedId,
                        nearby = d.id in nearby,
                        searched = searched,
                        busy = connection !is Connection.Idle,
                        onConnect = { onConnect(d) },
                        onForget = { onForget(d) },
                    )
                }
            }
        }

        // Quick actions
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            QuickAction(MdIcons.Upload, "Send to PC", "Photos and files", enabled = true, onClick = onSendFiles, modifier = Modifier.weight(1f))
            QuickAction(MdIcons.Pointer, "Control my PC", "Coming soon", enabled = false, onClick = {}, modifier = Modifier.weight(1f))
        }

        GestureRow()
    }
}

/** Connecting / connected (waiting for the PC's request), drawn as the link between the two devices. */
@Composable
private fun ConnectionCard(connection: Connection, myself: DeviceIdentity, onDisconnect: () -> Unit, onCancel: () -> Unit) {
    val t = MyDeskTheme.tokens
    when (connection) {
        is Connection.Connecting -> MdCard(spacing = 12.dp) {
            LinkRenderer(LinkState.Searching, start = myself, end = DeviceIdentity("Your PC", null, DeviceKind.Desktop))
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    connection.label,
                    style = t.type.bodyStrong,
                    color = t.ink,
                    modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
                )
                MdButton("Cancel", onCancel, kind = ButtonKind.Secondary, height = 40.dp, fill = false, fontSize = 14)
            }
        }
        is Connection.Connected -> MdCard(spacing = 14.dp) {
            val peer = connection.peer
            LinkRenderer(LinkState.Idle, start = myself, end = DeviceIdentity(peer.name, peer.color, DeviceKind.Desktop))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(peer.name, style = t.type.itemTitle, color = t.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    StatusLine("Connected · waiting for its request", online = true, modifier = Modifier.padding(top = 2.dp))
                }
                MdButton("Disconnect", onDisconnect, kind = ButtonKind.Secondary, height = 40.dp, fill = false, fontSize = 14)
            }
        }
        else -> Unit
    }
}

@Composable
private fun DeviceRow(
    d: TrustedDevice,
    connected: Boolean,
    nearby: Boolean,
    searched: Boolean,
    busy: Boolean,
    onConnect: () -> Unit,
    onForget: () -> Unit,
) {
    val t = MyDeskTheme.tokens
    var menu by remember { mutableStateOf(false) }
    Row(
        Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 72.dp)
            .padding(vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        DeviceAvatar(d.identity(online = connected), 44.dp)
        Column(Modifier.weight(1f)) {
            Text(d.name, style = t.type.itemTitle, color = t.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
            // Discovery answers decide "Nearby"; before the first round has
            // finished, the last-seen line stands in.
            val status = when {
                connected -> "Connected"
                nearby -> "Nearby"
                searched -> "Not found on this network"
                d.lastSeenUnix != null -> "Last seen ${relativeDay(d.lastSeenUnix)}"
                else -> "Paired ${relativeDay(d.addedUnix)}"
            }
            StatusLine(status, online = connected || nearby, modifier = Modifier.padding(top = 2.dp))
        }
        // Found on the network: Connect works even with no stored address.
        val canConnect = !connected && (d.hasAddress || nearby)
        if (canConnect) {
            MdButton("Connect", onConnect, kind = ButtonKind.Tonal, height = 40.dp, fill = false, enabled = !busy, fontSize = 14)
        }
        Box {
            Box(
                Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(t.shapes.smallButton))
                    .clickable(role = Role.Button, onClickLabel = "More options for ${d.name}") { menu = true }
                    .semantics { contentDescription = "More options for ${d.name}" },
                contentAlignment = Alignment.Center,
            ) {
                Icon(MdIcons.More, contentDescription = null, tint = t.ink2, modifier = Modifier.size(18.dp))
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                if (canConnect) {
                    DropdownMenuItem(
                        text = { Text("Connect", style = t.type.body, color = t.ink) },
                        onClick = {
                            menu = false
                            onConnect()
                        },
                        enabled = !busy,
                    )
                }
                DropdownMenuItem(
                    text = { Text("Forget this device", style = t.type.body, color = t.stopText) },
                    onClick = {
                        menu = false
                        onForget()
                    },
                )
            }
        }
    }
}

@Composable
private fun QuickAction(icon: ImageVector, title: String, subtitle: String, enabled: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.listCard)
    Column(
        modifier
            .lip(t.shapes.cardLip - 1.dp, t.rule, t.shapes.listCard)
            .defaultMinSize(minHeight = 112.dp)
            .clip(shape)
            .background(t.surface)
            .borderIf(1.dp, t.rule, shape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .alpha(if (enabled) 1f else 0.6f)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        IconTile(icon)
        Column {
            Text(title, style = t.type.bodyStrong, color = t.ink)
            Text(subtitle, style = t.type.small, color = t.ink2, modifier = Modifier.padding(top = 2.dp))
        }
    }
}

/** Gesture mode (Phase 2): shown, switched off, "coming soon". */
@Composable
private fun GestureRow() {
    val t = MyDeskTheme.tokens
    Row(
        Modifier
            .fillMaxWidth()
            .dashedBorder(1.dp, t.ruleStrong, t.shapes.listCard)
            .padding(horizontal = 16.dp, vertical = 14.dp)
            .semantics(mergeDescendants = true) { stateDescription = "Off, coming soon" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        IconTile(MdIcons.Hand, fill = t.sunk, tint = t.ink2)
        Column(Modifier.weight(1f)) {
            Text("Gesture mode", style = t.type.bodyStrong, color = t.ink)
            Text(
                "Coming soon · grab a file on one screen, drop it on the other",
                style = t.type.small,
                color = t.ink2,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
        SwitchMark(checked = false, enabled = false)
    }
}

/**
 * "MyDesk build N is ready" (Home and Settings): what's new, then Update /
 * Later, the download, the one-time "Install unknown apps" step, and the
 * hand-off to Android. [live]: a session is running, so Update waits.
 */
@Composable
fun UpdateCard(update: UpdateState, live: Boolean, onAction: (UpdateAction) -> Unit, showLater: Boolean = true) {
    val rel = update.available ?: return
    val t = MyDeskTheme.tokens
    val phase = update.phase
    MdCard(spacing = 14.dp) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconTile(MdIcons.ArrowDown)
            Column(Modifier.padding(start = 12.dp).weight(1f)) {
                Text("MyDesk build ${rel.build} is ready", style = t.type.itemTitle, color = t.ink)
                val sub = when (phase) {
                    is UpdatePhase.Downloading -> if (phase.total > 0) {
                        "Downloading · ${formatSize(phase.done)} of ${formatSize(phase.total)}"
                    } else {
                        "Downloading · ${formatSize(phase.done)}"
                    }
                    UpdatePhase.NeedsPermission -> "One more step"
                    UpdatePhase.Installing -> "Handing over to Android…"
                    UpdatePhase.Idle -> when {
                        live -> "Finish the session first: updating restarts MyDesk"
                        update.ownBuild > 0 -> "You have build ${update.ownBuild}"
                        else -> "A new build is out"
                    }
                }
                Text(
                    sub,
                    style = t.type.caption,
                    color = t.ink2,
                    modifier = Modifier.padding(top = 2.dp).semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }

        if (phase == UpdatePhase.NeedsPermission) {
            Text(
                "Android asks once before an app can install its own updates. On the next screen, switch on " +
                    "\"Allow from this source\", then come back to MyDesk.",
                style = t.type.caption,
                color = t.ink2,
            )
        } else if (rel.notes.isNotBlank()) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                SectionLabel("What's new")
                Text(rel.notes, style = t.type.caption, color = t.ink2, maxLines = 8, overflow = TextOverflow.Ellipsis)
            }
        }

        when (phase) {
            is UpdatePhase.Downloading -> {
                val fraction = if (phase.total > 0) (phase.done.toFloat() / phase.total).coerceIn(0f, 1f) else 0f
                ProgressTrack(fraction)
                MdButton("Cancel", { onAction(UpdateAction.Cancel) }, kind = ButtonKind.Secondary, height = 44.dp, icon = MdIcons.Close, iconSize = 16.dp)
            }
            UpdatePhase.NeedsPermission -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                MdButton("Open settings", { onAction(UpdateAction.AllowInstalls) }, modifier = Modifier.weight(1f), height = 48.dp)
                if (showLater) {
                    MdButton("Later", { onAction(UpdateAction.Later) }, modifier = Modifier.weight(1f), kind = ButtonKind.Secondary, height = 48.dp)
                }
            }
            // Only an escape hatch: normally Android's confirmation takes over from here.
            UpdatePhase.Installing -> MdButton("Cancel", { onAction(UpdateAction.Cancel) }, kind = ButtonKind.Secondary, height = 44.dp)
            UpdatePhase.Idle -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                MdButton(
                    "Update",
                    { onAction(UpdateAction.Update) },
                    modifier = Modifier.weight(1f),
                    height = 48.dp,
                    enabled = !live,
                    icon = MdIcons.ArrowDown,
                    iconSize = 18.dp,
                )
                if (showLater) {
                    MdButton("Later", { onAction(UpdateAction.Later) }, modifier = Modifier.weight(1f), kind = ButtonKind.Secondary, height = 48.dp)
                }
            }
        }
    }
}

/** A thin determinate bar (the theme's accent on its sunk track). */
@Composable
private fun ProgressTrack(fraction: Float) {
    val t = MyDeskTheme.tokens
    Box(
        Modifier
            .fillMaxWidth()
            .height(6.dp)
            .clip(RoundedCornerShape(999.dp))
            .background(t.sunk)
            .semantics { progressBarRangeInfo = ProgressBarRangeInfo(fraction, 0f..1f) },
    ) {
        Box(Modifier.fillMaxWidth(fraction).fillMaxHeight().background(t.accent))
    }
}
