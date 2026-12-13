package app.mydesk.files

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.util.Size
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.mydesk.AppSettings
import app.mydesk.core.Connection
import app.mydesk.core.FileStage
import app.mydesk.core.MyDeskCore
import app.mydesk.core.TrustedDevice
import app.mydesk.core.prominent
import app.mydesk.ui.ButtonKind
import app.mydesk.ui.BrandMark
import app.mydesk.ui.DeviceAvatar
import app.mydesk.ui.DeviceIdentity
import app.mydesk.ui.DeviceKind
import app.mydesk.ui.FileControls
import app.mydesk.ui.FileQueue
import app.mydesk.ui.LinkEnd
import app.mydesk.ui.LinkRenderer
import app.mydesk.ui.LinkState
import app.mydesk.ui.MdButton
import app.mydesk.ui.MdIcons
import app.mydesk.ui.MyDeskTheme
import app.mydesk.ui.RadioMark
import app.mydesk.ui.SectionLabel
import app.mydesk.ui.borderIf
import app.mydesk.ui.identity
import app.mydesk.ui.outgoingStatus
import app.mydesk.ui.relativeDay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Something shared into MyDesk: a content URI, or plain text. */
data class SharedItem(val uri: Uri?, val name: String, val mime: String?, val text: String? = null)

private fun noun(items: List<SharedItem>): String {
    val n = items.size
    val kind = when {
        items.all { it.mime?.startsWith("image/") == true } -> "photo"
        items.all { it.mime?.startsWith("video/") == true } -> "video"
        else -> "file"
    }
    return if (n == 1) "1 $kind" else "$n ${kind}s"
}

/**
 * "Send with MyDesk" (docs/design/v2/a/PhoneSend.dc.html), opened from
 * Android's share sheet: choose a device (devices that can't be reached are
 * listed but disabled), Send, then follow the file along the link.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SendSheet(items: List<SharedItem>, onClose: () -> Unit) {
    val t = MyDeskTheme.tokens
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val trusted by MyDeskCore.trusted.collectAsState()
    val connection by MyDeskCore.connection.collectAsState()
    val outgoing by MyDeskCore.outgoing.collectAsState()
    val deviceColor by AppSettings.deviceColor.collectAsState()

    val connectedId = MyDeskCore.currentPeer()?.id.takeIf { connection is Connection.Connected || connection is Connection.Sharing }
    val busyWith = (connection as? Connection.Sharing)?.peer
    fun canSend(d: TrustedDevice) = if (busyWith != null) d.id == busyWith.id else d.id == connectedId || d.hasAddress

    var selectedId by rememberSaveable {
        mutableStateOf(connectedId ?: trusted.firstOrNull { it.hasAddress }?.id)
    }
    var started by remember { mutableStateOf(false) }
    val selected = trusted.firstOrNull { it.id == selectedId && canSend(it) }
    val radius = t.shapes.sheet

    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = radius, topEnd = radius),
        containerColor = t.raised,
        dragHandle = {
            Box(
                Modifier
                    .padding(top = 10.dp, bottom = 2.dp)
                    .size(width = 36.dp, height = 4.dp)
                    .clip(RoundedCornerShape(2.dp))
                    .background(t.ruleStrong),
            )
        },
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(start = 20.dp, end = 20.dp, bottom = 24.dp),
        ) {
            // Header
            Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                BrandMark(24.dp)
                Text("Send with MyDesk", style = t.type.heading, color = t.ink, modifier = Modifier.padding(start = 9.dp).weight(1f))
                Box(
                    Modifier
                        .size(44.dp)
                        .clip(RoundedCornerShape(t.shapes.smallButton))
                        .clickable(role = Role.Button, onClickLabel = "Close", onClick = onClose)
                        .semantics { contentDescription = "Close" },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(MdIcons.Close, contentDescription = null, tint = t.ink2, modifier = Modifier.size(18.dp))
                }
            }

            // What is being sent
            Row(Modifier.padding(top = 14.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val shown = items.take(3)
                shown.forEachIndexed { i, item ->
                    val more = if (i == shown.lastIndex) items.size - shown.size else 0
                    Thumbnail(item, more, Modifier.weight(1f))
                }
                repeat(3 - shown.size) { Spacer(Modifier.weight(1f)) }
            }
            Text("${noun(items)} selected", style = t.type.caption, color = t.ink2, modifier = Modifier.padding(top = 8.dp))

            // Send to
            SectionLabel("Send to", Modifier.padding(top = 22.dp, bottom = 10.dp))
            Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (trusted.isEmpty()) {
                    Text(
                        "No paired devices yet. Open MyDesk, tap Scan PC code and scan the code on your PC.",
                        style = t.type.caption,
                        color = t.ink2,
                    )
                }
                trusted.forEach { d ->
                    DeviceOption(
                        d,
                        online = d.id == connectedId,
                        enabled = canSend(d) && !started,
                        selected = d.id == selectedId && canSend(d),
                        busyWith = busyWith?.takeIf { it.id != d.id }?.name,
                        onSelect = { selectedId = d.id },
                    )
                }
            }

            Spacer(Modifier.height(24.dp))

            val batch = outgoing
            if (started && batch != null) {
                val target = DeviceIdentity(batch.targetName, batch.targetColor, DeviceKind.Desktop)
                val connecting = connection is Connection.Connecting
                val allCancelled = batch.files.isNotEmpty() && batch.files.all { it.stage == FileStage.Cancelled }
                val title = when {
                    batch.cancelled -> "Cancelled"
                    batch.error != null -> "Could not send to ${batch.targetName}"
                    batch.finished && batch.done == batch.total -> "Sent to ${batch.targetName}"
                    batch.finished && allCancelled -> "Cancelled"
                    batch.finished && batch.done > 0 -> "Sent ${batch.done} of ${batch.total} to ${batch.targetName}"
                    batch.finished -> "Could not send to ${batch.targetName}"
                    else -> "Sending to ${batch.targetName}…"
                }
                // A finished batch that lost files says why (the first failure), or that they were cancelled.
                val finishedNote = when {
                    batch.done == batch.total -> "Delivered over your local network."
                    else -> batch.files.firstOrNull { it.stage == FileStage.Failed }?.let { "${it.name}: ${it.msg ?: "failed"}" }
                        ?: "${batch.total - batch.done} cancelled"
                }
                val lostToError = batch.finished && batch.files.any { it.stage == FileStage.Failed } && batch.done < batch.total
                val shape = RoundedCornerShape(t.shapes.box + 4.dp)
                Column(
                    Modifier
                        .fillMaxWidth()
                        .clip(shape)
                        .background(t.bg)
                        .borderIf(1.dp, t.rule, shape)
                        .padding(16.dp)
                        .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    LinkRenderer(
                        LinkState.Transfer(if (batch.finished) 1f else batch.progress, LinkEnd.End),
                        start = DeviceIdentity("This phone", deviceColor, DeviceKind.Phone),
                        end = target,
                    )
                    Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Column(Modifier.weight(1f)) {
                            Text(title, style = t.type.bodyStrong, color = t.ink)
                            Text(
                                batch.error ?: if (batch.finished) finishedNote else outgoingStatus(batch, connecting),
                                style = t.type.small,
                                // Red only for errors: a Cancel is grey.
                                color = if ((batch.error != null && !batch.cancelled) || lostToError) t.stopText else t.ink2,
                                modifier = Modifier.padding(top = 2.dp),
                            )
                            if (batch.error == null && !batch.finished) {
                                Text(
                                    "You can leave this screen; sending continues.",
                                    style = t.type.small,
                                    color = t.ink3,
                                    modifier = Modifier.padding(top = 2.dp),
                                )
                            }
                        }
                        val shownIndex = (batch.ended + if (batch.finished) 0 else 1).coerceAtMost(batch.total)
                        Text("$shownIndex of ${batch.total}", style = t.type.monoSmall.copy(fontSize = t.type.caption.fontSize), color = t.accentInk)
                    }
                }
                if (batch.error == null && !batch.finished) {
                    // The same controls as the app's Sending card: the file in flight, then the queue.
                    val lead = batch.files.prominent()
                    if (lead != null && lead.controllable && !connecting) {
                        Spacer(Modifier.height(12.dp))
                        FileControls(lead) { id, action -> MyDeskCore.fileControl(id, action) }
                    }
                    Spacer(Modifier.height(8.dp))
                    FileQueue(batch.files.filter { it.id != lead?.id }, batch.targetName, { id, action -> MyDeskCore.fileControl(id, action) }, batch.unannounced)
                }
                Spacer(Modifier.height(14.dp))
                if (batch.finished) {
                    MdButton("Done", onClose)
                } else {
                    MdButton(if (batch.error != null) "Close" else "Hide", onClose, kind = ButtonKind.Secondary, height = 52.dp)
                }
            } else {
                val target = selected
                MdButton(
                    text = if (target != null) "Send ${noun(items)}" else "Choose a device",
                    onClick = {
                        if (target == null || started) return@MdButton
                        // Shows "Sending" at once; the files are opened (not copied) while
                        // this activity still holds the URI grants. False: it said why.
                        started = MyDeskCore.sendUris(items.mapNotNull { it.uri }, items.mapNotNull { it.text }, target)
                    },
                    enabled = target != null,
                    icon = MdIcons.ArrowRight,
                    iconSize = 18.dp,
                )
            }
        }
    }
}

@Composable
private fun DeviceOption(
    d: TrustedDevice,
    online: Boolean,
    enabled: Boolean,
    selected: Boolean,
    busyWith: String?,
    onSelect: () -> Unit,
) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.row)
    val status = when {
        online -> "Online · connected"
        busyWith != null -> "Busy · sharing with $busyWith"
        d.hasAddress -> "Last seen ${relativeDay(d.lastSeenUnix ?: d.addedUnix)} · reconnects to send"
        else -> "Offline · scan its code again"
    }
    Row(
        Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 70.dp)
            .clip(shape)
            .background(if (selected) t.selectedFill else t.surface)
            .borderIf(if (selected) 1.5.dp else 1.dp, if (selected) t.selectedBorder else t.rule, shape)
            .selectable(selected = selected, enabled = enabled, role = Role.RadioButton, onClick = onSelect)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        DeviceAvatar(d.identity(online = online || d.hasAddress), 44.dp)
        Column(Modifier.weight(1f).alpha(if (enabled || selected) 1f else 0.7f)) {
            Text(d.name, style = t.type.itemTitle, color = if (enabled) t.ink else t.ink2, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (online) {
                    Box(Modifier.size(6.dp).clip(RoundedCornerShape(3.dp)).background(t.onlineDot))
                }
                Text(status, style = t.type.caption, color = if (online) t.onlineText else t.ink2, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        RadioMark(selected)
    }
}

@Composable
private fun Thumbnail(item: SharedItem, more: Int, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val context = LocalContext.current
    val visual = item.mime?.startsWith("image/") == true || item.mime?.startsWith("video/") == true
    val bitmap by produceState<ImageBitmap?>(null, item.uri) {
        val uri = item.uri
        if (uri != null && visual) value = withContext(Dispatchers.IO) { loadThumbnail(context, uri) }
    }
    val shape = RoundedCornerShape(14.dp)
    Box(
        modifier
            .height(100.dp)
            .clip(shape)
            .background(t.sunk)
            .semantics { contentDescription = item.name },
        contentAlignment = Alignment.Center,
    ) {
        val b = bitmap
        if (b != null) {
            Image(b, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
        } else {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Icon(MdIcons.File, contentDescription = null, tint = t.ink2, modifier = Modifier.size(24.dp))
                Text(
                    item.name.substringAfterLast('.', "").uppercase().take(4).ifEmpty { if (item.text != null) "TEXT" else "FILE" },
                    style = t.type.monoSmall,
                    color = t.ink2,
                )
            }
        }
        if (more > 0) {
            Box(Modifier.fillMaxSize().background(t.ink.copy(alpha = 0.55f)), contentAlignment = Alignment.Center) {
                Text("+$more", style = t.type.heading, color = t.bg)
            }
        }
    }
}

/** A small preview of a shared image or video, or null. */
private fun loadThumbnail(ctx: Context, uri: Uri): ImageBitmap? = try {
    val bmp: Bitmap? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        ctx.contentResolver.loadThumbnail(uri, Size(320, 320), null)
    } else {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        ctx.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= 320 && bounds.outHeight / (sample * 2) >= 320) sample *= 2
        val opts = BitmapFactory.Options().apply { inSampleSize = sample }
        ctx.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, opts) }
    }
    bmp?.asImageBitmap()
} catch (e: Exception) {
    null
}
