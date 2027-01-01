package app.mydesk.ui

import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mydesk.control.PillStyle
import app.mydesk.core.Connection
import app.mydesk.core.CoreEvent
import app.mydesk.core.FileAction
import app.mydesk.core.FileItem
import app.mydesk.core.FileStage
import app.mydesk.core.MyDeskCore
import app.mydesk.core.OutgoingBatch
import app.mydesk.core.Rate
import app.mydesk.core.SessionItem
import app.mydesk.core.TransferText
import app.mydesk.core.prominent
import app.mydesk.files.BrowseStatus
import kotlinx.coroutines.delay

/** Link quality sampled once a second while sharing. */
private data class LinkSample(val rttMs: Int?, val fps: Int?, val stalled: Boolean)

/**
 * "Being controlled" (docs/design/v2/a/PhoneControlled.dc.html): the
 * session card with the live link, Send files to PC, the incoming file,
 * this session's transfers and the big Stop sharing button. The red "is in
 * control" bar itself is the accessibility overlay; it is drawn here only
 * when the overlay can't be (the service is off). Home leaves the session
 * running, with [SessionBanner] on top of the Home screen.
 *
 * Share modes (docs/SESSION_MODES.md): while the screen is shared, "Stop
 * screen sharing" keeps the session for files ([onStopScreen]); in a
 * files-only session, "Share screen" ([onShareScreen]) asks Android for
 * capture again.
 */
@Composable
fun SessionScreen(
    sharing: Connection.Sharing,
    deviceColor: Int,
    controlServiceOn: Boolean,
    offers: List<CoreEvent.FileOffer>,
    incoming: List<FileItem>,
    incomingRate: Rate?,
    outgoing: OutgoingBatch?,
    log: List<SessionItem>,
    onViewOnly: () -> Unit,
    onEnableControl: () -> Unit,
    onStopScreen: () -> Unit,
    onShareScreen: () -> Unit,
    onAcceptFile: (CoreEvent.FileOffer) -> Unit,
    onRejectFile: (CoreEvent.FileOffer) -> Unit,
    onFileControl: (Long, Int) -> Unit,
    onSendFiles: () -> Unit,
    onHome: () -> Unit,
    onStop: () -> Unit,
    modifier: Modifier = Modifier,
    browsing: BrowseStatus? = null,
    onStopBrowsing: () -> Unit = {},
) {
    val t = MyDeskTheme.tokens
    val peer = sharing.peer
    val myself = DeviceIdentity("This phone", deviceColor, DeviceKind.Phone)
    val pc = DeviceIdentity(peer.name, peer.color, DeviceKind.Desktop)

    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    var sample by remember { mutableStateOf(LinkSample(null, null, false)) }
    // When the screen was last (re)started: no stall shown before its first frames.
    var screenSince by remember(sharing.sinceMs) { mutableLongStateOf(sharing.sinceMs) }
    LaunchedEffect(sharing.screen) {
        if (sharing.screen) screenSince = SystemClock.elapsedRealtime()
    }
    val stalled = sharing.screen && sample.stalled && now - screenSince > 3000
    LaunchedEffect(sharing.sinceMs) {
        var lastFrames = MyDeskCore.framesSent()
        var quietSeconds = 0
        while (true) {
            delay(1000)
            now = SystemClock.elapsedRealtime()
            val frames = MyDeskCore.framesSent()
            val delta = (frames - lastFrames).coerceAtLeast(0L).toInt()
            lastFrames = frames
            quietSeconds = if (delta == 0) quietSeconds + 1 else 0
            sample = LinkSample(MyDeskCore.rttMs(), delta, stalled = quietSeconds >= 1 && now - sharing.sinceMs > 3000)
        }
    }

    BoxWithConstraints(modifier.fillMaxSize()) {
        val minHeight = maxHeight
        Column(
            Modifier
                .verticalScroll(rememberScrollState())
                .heightIn(min = minHeight)
                .padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            MdButton(
                "Home",
                onHome,
                kind = ButtonKind.Quiet,
                height = 40.dp,
                fill = false,
                icon = MdIcons.ArrowLeft,
                iconSize = 16.dp,
                fontSize = 14,
            )
            if (sharing.control && !controlServiceOn) ControlBar(peer.name, peer.color, onStop)

            // Session card
            MdCard(Modifier.padding(top = 6.dp), spacing = 16.dp) {
                val link = when {
                    stalled -> LinkState.Stall
                    // Files only: the link is up, but no frames to count.
                    !sharing.screen -> LinkState.Live(sample.rttMs, null, LinkEnd.Start, controlling = false)
                    else -> LinkState.Live(sample.rttMs, sample.fps, LinkEnd.Start, controlling = sharing.control)
                }
                LinkRenderer(link, start = myself, end = pc)
                Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Column(Modifier.weight(1f)) {
                        SectionLabel("Connected")
                        Text(
                            if (sharing.screen) "Sharing with ${peer.name}" else "Files with ${peer.name}",
                            style = t.type.bodyStrong,
                            color = t.ink,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(top = 2.dp),
                        )
                    }
                    Text(formatDuration(now - sharing.sinceMs), style = t.type.timer, color = t.ink)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (sharing.screen) Chip("See screen") else Chip("Files only")
                    if (sharing.control) Chip("Control")
                    if (sharing.files && sharing.screen) Chip("Files")
                }
                if (sharing.control && !controlServiceOn) {
                    CautionNote("Control is allowed, but \"MyDesk control\" isn't running in Accessibility settings, so taps from ${peer.name} won't work yet.")
                    MdButton("Turn on control", onEnableControl, height = 48.dp)
                }
                if (sharing.control) {
                    MdButton("Switch to view only", onViewOnly, kind = ButtonKind.Secondary, height = 48.dp, icon = MdIcons.Eye, iconSize = 18.dp)
                }
                if (sharing.screen && sharing.files) {
                    // Keeps the session for files (without files allowed, Stop sharing ends it).
                    MdButton("Stop screen sharing", onStopScreen, kind = ButtonKind.Secondary, height = 48.dp, icon = MdIcons.Monitor, iconSize = 18.dp)
                }
                if (!sharing.screen) {
                    Text(
                        "Your screen isn't shared. ${peer.name} can only send and receive files.",
                        style = t.type.small,
                        color = t.ink2,
                    )
                    MdButton("Share screen", onShareScreen, kind = ButtonKind.Tonal, height = 48.dp, icon = MdIcons.Monitor, iconSize = 18.dp)
                }
            }

            // The PC is looking through this phone's photos or folders: always visible here.
            if (browsing != null) BrowsingLine(browsing, onStopBrowsing)

            // Phone to PC, during the session.
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                MdButton("Send files to PC", onSendFiles, icon = MdIcons.Upload, iconSize = 18.dp, enabled = sharing.files)
                Text(
                    if (sharing.files) {
                        "Or from Gallery or Files: tap Share, then \"Send to PC with MyDesk\"."
                    } else {
                        "Files are off for this session."
                    },
                    style = t.type.small,
                    color = t.ink2,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }

            offers.forEach { o ->
                IncomingFileCard(o, peer.name, peer.color, onAccept = { onAcceptFile(o) }, onDecline = { onRejectFile(o) })
            }

            if (incoming.isNotEmpty()) ReceivingCard(incoming, incomingRate, myself, pc, onFileControl)

            if (outgoing != null && outgoing.targetId == peer.id && !outgoing.finished && outgoing.error == null) {
                SendingCard(outgoing, connecting = false, myself = myself, target = pc, onControl = onFileControl)
            }

            if (log.isNotEmpty()) {
                Column {
                    SectionLabel("This session", Modifier.padding(top = 4.dp, bottom = 2.dp))
                    log.forEach { item -> SessionRow(item, peer.name) }
                }
            }

            Spacer(Modifier.weight(1f).defaultMinSize(minHeight = 8.dp))
            MdButton(
                if (sharing.screen) "Stop sharing" else "End session",
                onStop,
                kind = ButtonKind.Stop,
                leading = { Box(Modifier.size(12.dp).clip(RoundedCornerShape(3.dp)).background(t.onStop)) },
            )
        }
    }
}

/**
 * Files arriving from the PC: the one in flight fills the link toward this
 * phone (size, speed, time left of that file only), with Pause/Resume and
 * Cancel; the files saved after it wait below as a compact queue.
 */
@Composable
fun ReceivingCard(
    files: List<FileItem>,
    rate: Rate?,
    myself: DeviceIdentity,
    from: DeviceIdentity,
    onControl: (Long, Int) -> Unit,
) {
    val t = MyDeskTheme.tokens
    val lead = files.prominent() ?: return
    MdCard(spacing = 12.dp) {
        SectionLabel(if (lead.stage == FileStage.Saving) "Saving ${lead.name}" else "Receiving ${lead.name}")
        LinkRenderer(LinkState.Transfer(lead.fraction, LinkEnd.Start), start = myself, end = from)
        Column(Modifier.semantics(mergeDescendants = true) { }) {
            Text(
                TransferText.status(lead, from.name, rate.takeIf { lead.stage == FileStage.Active }),
                style = t.type.small,
                color = fileStatusColor(lead),
            )
            Text("Saving to Downloads/MyDesk", style = t.type.small, color = t.ink2)
        }
        if (lead.controllable) FileControls(lead, onControl)
        FileQueue(files.filter { it.id != lead.id }, from.name, onControl)
    }
}

/**
 * Files on their way to [target]: "Sending" from the tap on, then the file
 * in flight with size, speed and time left (only it counts: the others wait
 * their turn), Pause/Resume and Cancel, and the rest as a compact queue.
 */
@Composable
fun SendingCard(
    batch: OutgoingBatch,
    connecting: Boolean,
    myself: DeviceIdentity,
    target: DeviceIdentity,
    onControl: (Long, Int) -> Unit,
) {
    val t = MyDeskTheme.tokens
    val lead = batch.files.prominent()
    MdCard(spacing = 12.dp) {
        SectionLabel(lead?.let { "Sending ${it.name}" } ?: "Sending to ${batch.targetName}")
        LinkRenderer(
            LinkState.Transfer(batch.progress, LinkEnd.End, "${(batch.ended + 1).coerceAtMost(batch.total)} of ${batch.total}"),
            start = myself,
            end = target,
        )
        Text(outgoingStatus(batch, connecting), style = t.type.small, color = t.ink2)
        if (lead != null && lead.controllable && !connecting) FileControls(lead, onControl)
        FileQueue(batch.files.filter { it.id != lead?.id }, batch.targetName, onControl, unannounced = batch.unannounced)
    }
}

/**
 * "Opening the files…", "Waiting for Office PC to accept", "Queued",
 * "Paused on Office PC", or "12 MB of 1.20 GB · 8.4 MB/s · 2 min left".
 */
fun outgoingStatus(batch: OutgoingBatch, connecting: Boolean): String {
    val lead = batch.files.prominent()
    return when {
        batch.preparing && lead == null -> "Opening the files…"
        connecting -> "Connecting to ${batch.targetName}…"
        lead != null -> TransferText.status(lead, batch.targetName, batch.rate.takeIf { lead.stage == FileStage.Active })
        else -> "Waiting for ${batch.targetName} to accept"
    }
}

/** Pause (or Resume) and Cancel for the file a card puts first. Cancel is neutral, not red: it is not an error. */
@Composable
fun FileControls(item: FileItem, onControl: (Long, Int) -> Unit) {
    val paused = item.stage == FileStage.Paused
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        MdButton(
            if (paused) "Resume" else "Pause",
            { onControl(item.id, if (paused) FileAction.RESUME else FileAction.PAUSE) },
            modifier = Modifier.weight(1f),
            kind = if (paused) ButtonKind.Tonal else ButtonKind.Secondary,
            height = 44.dp,
            icon = if (paused) MdIcons.Play else MdIcons.Pause,
            iconSize = 16.dp,
        )
        MdButton(
            "Cancel",
            { onControl(item.id, FileAction.CANCEL) },
            modifier = Modifier.weight(1f),
            kind = ButtonKind.Secondary,
            height = 44.dp,
            icon = MdIcons.Close,
            iconSize = 16.dp,
        )
    }
}

/** Rows shown before "3 more queued" folds the rest away. */
private const val QUEUE_PREVIEW = 3

/**
 * The other files of a card, one compact row each with its state (files
 * still to come first, in order, then finished ones). Long lists fold into
 * "3 more queued"; [unannounced] files the core has not listed yet count
 * there too.
 */
@Composable
fun FileQueue(files: List<FileItem>, peer: String, onControl: (Long, Int) -> Unit, unannounced: Int = 0) {
    if (files.isEmpty() && unannounced <= 0) return
    val t = MyDeskTheme.tokens
    var expanded by remember { mutableStateOf(false) }
    val ordered = files.filter { !it.ended } + files.filter { it.ended }
    val shown = if (expanded) ordered else ordered.take(QUEUE_PREVIEW)
    val hidden = ordered.drop(shown.size)
    val waiting = unannounced.coerceAtLeast(0)
    Column {
        Box(Modifier.fillMaxWidth().height(1.dp).background(t.rule))
        shown.forEach { FileRow(it, peer, onControl) }
        val moreCount = hidden.size + waiting
        val label = when {
            hidden.isNotEmpty() && hidden.all { !it.ended } -> "$moreCount more queued"
            hidden.isNotEmpty() -> "$moreCount more"
            expanded && ordered.size > QUEUE_PREVIEW -> if (waiting > 0) "Show less · $waiting more queued" else "Show less"
            waiting > 0 -> "$waiting more queued"
            else -> null
        }
        if (label != null) {
            val canToggle = hidden.isNotEmpty() || (expanded && ordered.size > QUEUE_PREVIEW)
            Row(
                Modifier
                    .fillMaxWidth()
                    .defaultMinSize(minHeight = 44.dp)
                    .then(
                        if (canToggle) {
                            Modifier.clickable(role = Role.Button, onClickLabel = if (expanded) "Show fewer files" else "Show all files") {
                                expanded = !expanded
                            }
                        } else {
                            Modifier
                        },
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    label,
                    style = t.type.small.copy(fontWeight = t.type.itemTitle.fontWeight),
                    color = if (canToggle) t.accentInk else t.ink2,
                    modifier = Modifier.weight(1f),
                )
                if (canToggle && hidden.isNotEmpty()) {
                    Icon(MdIcons.Chevron, contentDescription = null, tint = t.accentInk, modifier = Modifier.size(14.dp))
                }
            }
        }
    }
}

/** One file of a queue: name, state (red only when it failed), and small Pause/Resume and Cancel. */
@Composable
private fun FileRow(item: FileItem, peer: String, onControl: (Long, Int) -> Unit) {
    val t = MyDeskTheme.tokens
    Row(
        Modifier.fillMaxWidth().defaultMinSize(minHeight = 52.dp).padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Column(Modifier.weight(1f).semantics(mergeDescendants = true) { }) {
            Text(
                item.name,
                style = t.type.bodyStrong.copy(fontSize = 14.sp),
                color = if (item.stage == FileStage.Cancelled) t.ink2 else t.ink,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                TransferText.status(item, peer, null),
                style = t.type.small,
                color = fileStatusColor(item),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (item.controllable) {
            val paused = item.stage == FileStage.Paused
            SmallIconButton(
                if (paused) MdIcons.Play else MdIcons.Pause,
                if (paused) "Resume ${item.name}" else "Pause ${item.name}",
            ) { onControl(item.id, if (paused) FileAction.RESUME else FileAction.PAUSE) }
            SmallIconButton(MdIcons.Close, "Cancel ${item.name}") { onControl(item.id, FileAction.CANCEL) }
        }
    }
    Box(Modifier.fillMaxWidth().height(1.dp).background(t.rule))
}

/** A 36 dp secondary-style icon button inside a 44 dp touch target, labelled for TalkBack. */
@Composable
private fun SmallIconButton(icon: ImageVector, label: String, onClick: () -> Unit) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.smallButton)
    Box(
        Modifier
            .size(44.dp)
            .clip(shape)
            .clickable(role = Role.Button, onClickLabel = label, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(36.dp).clip(shape).background(t.secondaryFill).borderIf(1.dp, t.secondaryBorder, shape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, contentDescription = null, tint = t.ink, modifier = Modifier.size(16.dp))
        }
    }
}

/** Failed is red; sent or saved is green; cancelled, paused and waiting stay neutral grey. */
@Composable
fun fileStatusColor(item: FileItem): Color {
    val t = MyDeskTheme.tokens
    return when (item.stage) {
        FileStage.Failed -> t.stopText
        FileStage.Done -> t.onlineText
        FileStage.Active -> t.ink
        else -> t.ink2
    }
}

@Composable
private fun SessionRow(item: SessionItem, peerName: String) {
    val t = MyDeskTheme.tokens
    Row(
        Modifier.fillMaxWidth().defaultMinSize(minHeight = 52.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(if (item.outgoing) MdIcons.ArrowUp else MdIcons.ArrowDown, contentDescription = null, tint = t.ink2, modifier = Modifier.size(18.dp))
        Column(Modifier.weight(1f)) {
            Text(item.name, style = t.type.bodyStrong.copy(fontSize = 14.sp), color = t.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val size = if (item.size > 0) " · ${formatSize(item.size)}" else ""
            Text(if (item.outgoing) "To $peerName$size" else "From $peerName$size", style = t.type.small, color = t.ink2)
        }
        Text(if (item.outgoing) "Sent" else "Saved", style = t.type.small.copy(fontWeight = t.type.itemTitle.fontWeight), color = t.onlineText)
    }
    Box(Modifier.fillMaxWidth().height(1.dp).background(t.rule))
}

/** "VIRUSIA is browsing your photos · sending 3", with Stop (ends browsing for this session). */
@Composable
private fun BrowsingLine(status: BrowseStatus, onStop: () -> Unit) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.row)
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(t.sunk)
            .padding(start = 14.dp, end = 4.dp)
            .semantics(mergeDescendants = false) { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        StatusDot(t.onlineDot)
        val extra = if (status.sending > 0) " · sending ${status.sending}" else ""
        Text(
            "${status.peerName} is browsing your ${status.what}$extra",
            style = t.type.small,
            color = t.ink,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        MdButton("Stop", onStop, kind = ButtonKind.Quiet, height = 36.dp, fill = false, fontSize = 14)
    }
}

/** In-app "<PC> is in control · Stop" bar (the overlay version is in ControlPill). */
@Composable
fun ControlBar(peerName: String, peerColor: Int, onStop: () -> Unit) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.row)
    Row(
        Modifier
            .fillMaxWidth()
            .lip(t.shapes.buttonLip, t.stopLip, t.shapes.row)
            .height(52.dp)
            .clip(shape)
            .background(t.controlBarFill)
            .borderIf(1.dp, t.controlBarBorder, shape)
            .padding(start = 12.dp, end = 4.dp)
            .semantics(mergeDescendants = false) { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (PillStyle.of(t.id).showAvatar) {
            Box(Modifier.size(34.dp).clip(CircleShape).background(Color.White), contentAlignment = Alignment.Center) {
                DeviceAvatar(DeviceIdentity(peerName, peerColor, DeviceKind.Desktop), 26.dp)
            }
        } else {
            Box(Modifier.size(10.dp).clip(CircleShape).background(if (t.isDark) t.stopText else t.controlBarText))
        }
        Text("$peerName is in control", style = t.type.bodyStrong, color = t.controlBarText, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        MdButton(
            "Stop",
            onStop,
            kind = if (t.isDark) ButtonKind.Stop else ButtonKind.Secondary,
            height = 40.dp,
            fill = false,
            fontSize = 14,
        )
    }
}

/** Incoming file offer: who sent it (in its colour), name and size, Save / Decline. */
@Composable
fun IncomingFileCard(offer: CoreEvent.FileOffer, fromName: String, fromColor: Int?, onAccept: () -> Unit, onDecline: () -> Unit) {
    val t = MyDeskTheme.tokens
    MdCard(spacing = 12.dp, padding = PaddingValues(16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DeviceAvatar(DeviceIdentity(fromName, fromColor, DeviceKind.Desktop), 20.dp)
            SectionLabel("Incoming from $fromName")
        }
        Row(
            Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            IconTile(MdIcons.File, size = 44.dp, fill = t.sunk, tint = t.ink2)
            Column(Modifier.weight(1f)) {
                Text(offer.name, style = t.type.itemTitle, color = t.ink, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text("${formatSize(offer.size)} · waits for you", style = t.type.caption, color = t.ink2, modifier = Modifier.padding(top = 2.dp))
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            MdButton("Save", onAccept, modifier = Modifier.weight(1f), height = 44.dp)
            MdButton("Decline", onDecline, modifier = Modifier.weight(1f), kind = ButtonKind.Secondary, height = 44.dp)
        }
    }
}

/**
 * Slim "Connected to Office PC · Stop" bar on top of Home while a session
 * runs. Tapping it reopens the session screen.
 */
@Composable
fun SessionBanner(
    sharing: Connection.Sharing,
    incoming: List<FileItem>,
    onOpen: () -> Unit,
    onStop: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.row)
    val what = when {
        !sharing.screen -> "files only"
        sharing.control -> "in control"
        else -> "viewing"
    }
    val lead = incoming.prominent()
    val detail = when {
        lead == null -> ""
        lead.stage == FileStage.Paused -> " · receiving paused"
        lead.stage == FileStage.Active && lead.total > 0 -> " · receiving ${(lead.bytes * 100 / lead.total).coerceIn(0L, 100L)}%"
        else -> ""
    }
    Row(
        modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 16.dp, top = 8.dp)
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(t.controlBarFill)
            .borderIf(1.dp, t.controlBarBorder, shape)
            .clickable(role = Role.Button, onClickLabel = "Open the session", onClick = onOpen)
            .padding(start = 14.dp, end = 4.dp)
            .semantics(mergeDescendants = false) { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(if (t.isDark) t.stopText else t.controlBarText))
        Text(
            "Connected to ${sharing.peer.name} · $what$detail",
            style = t.type.bodyStrong.copy(fontSize = 14.sp),
            color = t.controlBarText,
            modifier = Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        MdButton(
            "Stop",
            onStop,
            kind = if (t.isDark) ButtonKind.Stop else ButtonKind.Secondary,
            height = 36.dp,
            fill = false,
            fontSize = 14,
        )
    }
}
