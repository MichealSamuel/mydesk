package app.mydesk.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.mydesk.core.PendingRequest
import kotlinx.coroutines.delay

/**
 * Full-screen Accept prompt (docs/design/v2/a/PhoneAccept.dc.html): the
 * pairing hero, the fingerprint check, the permissions, the scam warning,
 * Allow / Deny and the footnote. "Share my screen" (on by default) comes
 * first: off means a files-only session (docs/SESSION_MODES.md), with no
 * capture prompt; control needs the screen, so it turns off with it.
 */
@Composable
fun AcceptScreen(
    request: PendingRequest,
    deviceColor: Int,
    onAllow: (shareScreen: Boolean, allowControl: Boolean, allowFiles: Boolean) -> Unit,
    onDeny: () -> Unit,
) {
    val t = MyDeskTheme.tokens
    val reduced = LocalReducedMotion.current
    var screen by rememberSaveable(request) { mutableStateOf(request.wantsScreen) }
    var control by rememberSaveable(request) { mutableStateOf(request.wantsControl) }
    var files by rememberSaveable(request) { mutableStateOf(true) }
    // Nothing to allow with both off: Allow waits for one of them.
    val anything = screen || files
    // Not saveable: after a configuration change the consent must not be launched twice.
    var linked by remember(request) { mutableStateOf(false) }
    val name = request.peer.name
    val allow by rememberUpdatedState(onAllow)

    // Allow: let the link complete (hero animation), then ask Android for
    // capture (only when the screen is shared).
    LaunchedEffect(linked) {
        if (linked) {
            if (!reduced) delay(340)
            allow(screen, screen && control && request.wantsControl, files)
        }
    }

    BoxWithConstraints(
        Modifier
            .fillMaxSize()
            .background(t.bg)
            .safeDrawingPadding(),
    ) {
        // At least one screen tall so the buttons sit at the bottom; scrolls on small screens.
        val minHeight = maxHeight
        Column(
            Modifier
                .verticalScroll(rememberScrollState())
                .heightIn(min = minHeight)
                .padding(start = 20.dp, end = 20.dp, top = 28.dp, bottom = 20.dp),
        ) {
            PairingHero(
                peer = DeviceIdentity(name, request.peer.color, DeviceKind.Desktop),
                me = DeviceIdentity("This phone", deviceColor, DeviceKind.Phone),
                fingerprint = request.peer.fingerprint,
                linked = linked,
            )

            Text(
                when {
                    !request.wantsScreen -> "$name wants to send and receive files"
                    request.wantsControl -> "$name wants to see and control this phone"
                    else -> "$name wants to see this phone"
                },
                style = t.type.title,
                color = t.ink,
                modifier = Modifier.padding(top = 22.dp),
            )
            val paired = request.pairedUnix?.let { "Paired ${relativeDay(it)}" } ?: "Paired with this phone"
            Text("$paired · on your local network", style = t.type.caption.copy(fontSize = t.type.body.fontSize), color = t.ink2, modifier = Modifier.padding(top = 6.dp))

            // Fingerprint check
            Column(
                Modifier
                    .padding(top = 18.dp)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(t.shapes.box))
                    .background(t.sunk)
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text("Check this matches the code on your PC", style = t.type.caption, color = t.ink2)
                Text(request.peer.fingerprint, style = t.type.code, color = t.ink)
            }

            // Permissions
            val groupShape = RoundedCornerShape(t.shapes.row)
            Column(
                Modifier
                    .padding(top = 14.dp)
                    .fillMaxWidth()
                    .clip(groupShape)
                    .background(t.surface)
                    .borderIf(1.dp, t.rule, groupShape)
                    .padding(horizontal = 14.dp),
            ) {
                PermissionRow(
                    MdIcons.Eye,
                    "Share my screen",
                    if (screen) "$name sees this phone's screen" else "Off: files only, your screen stays private",
                    checked = screen,
                    locked = false,
                ) { screen = it }
                if (request.wantsControl) {
                    HorizontalDivider(color = t.rule, thickness = 1.dp)
                    PermissionRow(
                        MdIcons.Pointer,
                        "Allow control",
                        if (screen) "Tap, type and swipe" else "Needs Share my screen",
                        checked = control && screen,
                        locked = false,
                        enabled = screen,
                    ) { control = it }
                }
                HorizontalDivider(color = t.rule, thickness = 1.dp)
                PermissionRow(MdIcons.Folder, "Allow files", "Send and receive files", checked = files, locked = false) { files = it }
            }

            CautionNote(
                "Only allow devices you own or fully trust. Never allow someone who called or messaged you asking for access.",
                Modifier.padding(top = 14.dp),
            )

            Spacer(Modifier.weight(1f).defaultMinSize(minHeight = 16.dp))

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                MdButton("Allow", { linked = true }, height = 54.dp, enabled = !linked && anything)
                MdButton("Deny", onDeny, kind = ButtonKind.Secondary, height = 48.dp, enabled = !linked, fontSize = 16)
                Text(
                    when {
                        !anything -> "Turn on screen sharing or files to allow."
                        screen -> "Android will ask once more to start screen sharing."
                        else -> "Files only: nothing on your screen is shared."
                    },
                    modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                    style = t.type.small,
                    color = t.ink2,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }
}

/** [enabled] false greys the row out and ignores taps (Control without the screen). */
@Composable
private fun PermissionRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    checked: Boolean,
    locked: Boolean,
    enabled: Boolean = true,
    onChange: (Boolean) -> Unit,
) {
    val t = MyDeskTheme.tokens
    Row(
        Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 54.dp)
            .alpha(if (enabled) 1f else 0.5f)
            .toggleable(
                value = checked,
                enabled = !locked && enabled,
                role = if (t.toggleIsCheckbox) Role.Checkbox else Role.Switch,
                onValueChange = onChange,
            )
            .padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, contentDescription = null, tint = t.ink2, modifier = Modifier.size(20.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = t.type.bodyStrong, color = t.ink)
            Text(subtitle, style = t.type.small, color = t.ink2)
        }
        ToggleMark(checked, locked)
    }
}
