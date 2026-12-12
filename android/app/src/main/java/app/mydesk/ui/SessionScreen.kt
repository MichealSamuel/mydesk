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
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mydesk.control.PillStyle
import app.mydesk.core.Connection
import app.mydesk.core.CoreEvent
import app.mydesk.core.MyDeskCore
import app.mydesk.core.OutgoingBatch
import app.mydesk.core.Rate
import app.mydesk.core.SessionItem
import app.mydesk.core.TransferText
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
 */
@Composable
fun SessionScreen(
    sharing: Connection.Sharing,
    deviceColor: Int,
    controlServiceOn: Boolean,
    offers: List<CoreEvent.FileOffer>,
    transfer: CoreEvent.FileProgress?,
    incomingRate: Rate?,
    outgoing: OutgoingBatch?,
    log: List<SessionItem>,
    onViewOnly: () -> Unit,
    onEnableControl: () -> Unit,
    onAcceptFile: (CoreEvent.FileOffer) -> Unit,
    onRejectFile: (CoreEvent.FileOffer) -> Unit,
    onSendFiles: () -> Unit,
    onHome: () -> Unit,
    onStop: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val t = MyDeskTheme.tokens
    val peer = sharing.peer
    val myself = DeviceIdentity("This phone", deviceColor, DeviceKind.Phone)
    val pc = DeviceIdentity(peer.name, peer.color, DeviceKind.Desktop)

    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    var sample by remember { mutableStateOf(LinkSample(null, null, false)) }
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
                val link = if (sample.stalled) {
                    LinkState.Stall
                } else {
                    LinkState.Live(sample.rttMs, sample.fps, LinkEnd.Start, controlling = sharing.control)
                }
                LinkRenderer(link, start = myself, end = pc)
                Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Column(Modifier.weight(1f)) {
                        SectionLabel("Connected")
                        Text(
                            "Sharing with ${peer.name}",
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
                    Chip("See screen")
                    if (sharing.control) Chip("Control")
                    if (sharing.files) Chip("Files")
                }
                if (sharing.control && !controlServiceOn) {
                    CautionNote("Control is allowed, but \"MyDesk control\" isn't running in Accessibility settings, so taps from ${peer.name} won't work yet.")
                    MdButton("Turn on control", onEnableControl, height = 48.dp)
                }
                if (sharing.control) {
                    MdButton("Switch to view only", onViewOnly, kind = ButtonKind.Secondary, height = 48.dp, icon = MdIcons.Eye, iconSize = 18.dp)
                }
            }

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

            if (transfer != null) ReceivingCard(transfer, incomingRate, myself, pc)

            if (outgoing != null && outgoing.targetId == peer.id && !outgoing.finished && outgoing.error == null) {
                SendingCard(outgoing, connecting = false, myself = myself, target = pc)
            }

            if (log.isNotEmpty()) {
                Column {
                    SectionLabel("This session", Modifier.padding(top = 4.dp, bottom = 2.dp))
                    log.forEach { item -> SessionRow(item, peer.name) }
                }
            }

            Spacer(Modifier.weight(1f).defaultMinSize(minHeight = 8.dp))
            MdButton(
                "Stop sharing",
                onStop,
                kind = ButtonKind.Stop,
                leading = { Box(Modifier.size(12.dp).clip(RoundedCornerShape(3.dp)).background(t.onStop)) },
            )
        }
    }
}

/** A file arriving from the PC: the link fills toward this phone, with size, speed and time left. */
@Composable
fun ReceivingCard(transfer: CoreEvent.FileProgress, rate: Rate?, myself: DeviceIdentity, from: DeviceIdentity) {
    val t = MyDeskTheme.tokens
    MdCard(spacing = 12.dp) {
        SectionLabel("Receiving ${transfer.name}")
        val p = if (transfer.total > 0) (transfer.bytes.toFloat() / transfer.total).coerceIn(0f, 1f) else 0f
        LinkRenderer(LinkState.Transfer(p, LinkEnd.Start), start = myself, end = from)
        Column(Modifier.semantics(mergeDescendants = true) { }) {
            Text(TransferText.progress(transfer.bytes, transfer.total, rate), style = t.type.small, color = t.ink)
            Text("Saving to Downloads/MyDesk", style = t.type.small, color = t.ink2)
        }
    }
}

/** Files on their way to [target]: "Sending" from the tap on, then size, speed and time left. */
@Composable
fun SendingCard(batch: OutgoingBatch, connecting: Boolean, myself: DeviceIdentity, target: DeviceIdentity) {
    val t = MyDeskTheme.tokens
    MdCard(spacing = 12.dp) {
        SectionLabel(batch.current?.let { "Sending ${it.name}" } ?: "Sending to ${batch.targetName}")
        LinkRenderer(
            LinkState.Transfer(batch.progress, LinkEnd.End, "${(batch.done + 1).coerceAtMost(batch.total)} of ${batch.total}"),
            start = myself,
            end = target,
        )
        Text(outgoingStatus(batch, connecting), style = t.type.small, color = t.ink2)
    }
}

/** "Opening the files…", "Waiting for Office PC to accept", or "12 MB of 1.20 GB · 8.4 MB/s · 2 min left". */
fun outgoingStatus(batch: OutgoingBatch, connecting: Boolean): String {
    val cur = batch.current
    return when {
        batch.preparing -> "Opening the files…"
        connecting -> "Connecting to ${batch.targetName}…"
        cur != null -> TransferText.progress(cur.bytes, cur.total, batch.rate)
        else -> "Waiting for ${batch.targetName} to accept"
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
    transfer: CoreEvent.FileProgress?,
    onOpen: () -> Unit,
    onStop: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.row)
    val what = if (sharing.control) "in control" else "viewing"
    val detail = transfer?.takeIf { it.total > 0 }?.let { " · receiving ${(it.bytes * 100 / it.total).coerceIn(0L, 100L)}%" }.orEmpty()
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
