package app.mydesk.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
private fun MdDialog(
    title: String,
    confirm: String,
    onConfirm: () -> Unit,
    dismiss: String,
    onDismiss: () -> Unit,
    body: @Composable () -> Unit,
) {
    val t = MyDeskTheme.tokens
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = t.raised,
        shape = RoundedCornerShape(t.shapes.card),
        title = { Text(title, style = t.type.heading, color = t.ink) },
        text = { body() },
        confirmButton = {
            TextButton(onClick = onConfirm) { Text(confirm, style = t.type.button.copy(fontSize = 15.sp), color = t.accentInk) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(dismiss, style = t.type.button.copy(fontSize = 15.sp), color = t.ink2) }
        },
    )
}

@Composable
private fun Body(text: String) {
    Text(text, style = MyDeskTheme.tokens.type.body, color = MyDeskTheme.tokens.ink2)
}

/**
 * Prominent disclosure for the Accessibility API (Google Play policy): what is
 * accessed, why, and that nothing leaves the paired devices. Shown before
 * sending the user to Accessibility settings.
 */
@Composable
fun AccessibilityDisclosureDialog(stuck: Boolean, onAgree: () -> Unit, onOpenAppInfo: () -> Unit, onDismiss: () -> Unit) {
    val t = MyDeskTheme.tokens
    if (stuck) {
        MdDialog("Turn remote control back on", "Open settings", onAgree, "Not now", onDismiss) {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Body(
                    "\"MyDesk control\" is switched on, but Android has stopped it. This often happens after " +
                        "MyDesk is updated, and taps from your PC do nothing until it runs again.",
                )
                Body("On the next screen, open \"MyDesk control\", switch it off, then switch it on again.")
            }
        }
        return
    }
    MdDialog("Let your PC control this phone", "Agree and open settings", onAgree, "Not now", onDismiss) {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Body(
                "MyDesk uses Android's Accessibility service \"MyDesk control\" to carry out the taps, swipes, " +
                    "scrolling, typing and Back/Home presses you make on your paired PC.",
            )
            Body(
                "It only acts during a session you allowed, while the red \"in control\" label is showing. " +
                    "It reads the focused text field only to add the text you type. MyDesk does not collect, " +
                    "store or send anything you see or type to anyone; it only talks to your own paired PC.",
            )
            Body("On the next screen, open \"MyDesk control\" and switch it on. You can switch it off at any time.")
            Text(
                "Switch greyed out? For apps installed outside an app store, Android blocks this setting at first: " +
                    "open App info, tap ⋮ (top right), choose \"Allow restricted settings\", then try again.",
                style = t.type.caption,
                color = t.ink2,
            )
            TextButton(onClick = onOpenAppInfo, modifier = Modifier.padding(start = 0.dp)) {
                Text("Open App info", style = t.type.button.copy(fontSize = 15.sp), color = t.accentInk)
            }
        }
    }
}

@Composable
fun BatteryDialog(onAllow: () -> Unit, onDismiss: () -> Unit) {
    MdDialog("Keep sessions running", "Continue", onAllow, "Not now", onDismiss) {
        Body(
            "To stop Android from pausing MyDesk while your screen is shared or a file is on its way, " +
                "allow it to run without battery restrictions. MyDesk uses no power when no session is active.",
        )
    }
}

@Composable
fun LocalNetworkDialog(onContinue: () -> Unit, onDismiss: () -> Unit) {
    MdDialog("Find your PC on this network", "Continue", onContinue, "Cancel", onDismiss) {
        Body(
            "MyDesk connects straight to your PC over your Wi-Fi or local network, without the internet. " +
                "Android will ask you to allow access to devices on your local network.",
        )
    }
}

@Composable
fun NotificationsDialog(onContinue: () -> Unit, onDismiss: () -> Unit) {
    MdDialog("Stay in the loop", "Continue", onContinue, "Not now", onDismiss) {
        Body(
            "MyDesk shows a notification while your screen is shared (with a Stop button), and when your PC " +
                "asks to connect or sends you a file.",
        )
    }
}

/**
 * The PC opened its Files tab but there is nothing to show: no all-files
 * access and no shared folder. Leads to Android's All files access page
 * (the storage permission on Android 8-10); the browse consent still applies.
 */
@Composable
fun AllFilesDialog(peerName: String, onAllow: () -> Unit, onDismiss: () -> Unit) {
    MdDialog("Let $peerName browse your files?", "Continue", onAllow, "Not now", onDismiss) {
        Body(
            "$peerName opened its Files tab, but MyDesk may not see your files yet. Android will ask you to allow " +
                "access to all files for MyDesk. It is used only while you allow browsing in a session. " +
                "To share only some folders instead, use Settings > Browsing.",
        )
    }
}

/**
 * "Type a code instead". Short typed codes (PAKE) are coming soon (Phase 1);
 * until then this accepts the full pairing link that the PC can copy.
 */
@Composable
fun TypeCodeDialog(onSubmit: (String) -> Unit, onDismiss: () -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    val t = MyDeskTheme.tokens
    MdDialog("Type a code", "Connect", { onSubmit(text.trim()) }, "Cancel", onDismiss) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(
                "Short codes like 28-604913 are coming soon.",
                style = t.type.bodyStrong,
                color = t.ink,
            )
            Body("For now, paste the pairing link from MyDesk on your PC (it starts with mydesk://).")
            OutlinedTextField(
                value = text,
                onValueChange = { text = it },
                singleLine = true,
                textStyle = t.type.monoSmall.copy(fontSize = 13.sp, color = t.ink),
                placeholder = { Text("mydesk://p?…", style = t.type.monoSmall.copy(fontSize = 13.sp), color = t.ink3) },
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = t.accent,
                    unfocusedBorderColor = t.ruleStrong,
                    cursorColor = t.accent,
                ),
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

/**
 * "<PC> wants to browse your photos, videos, music and shared folders"
 * (docs/BROWSE.md), once per session. It needs an explicit answer: tapping
 * outside does nothing (the prompt times out after a minute as "Don't allow").
 */
@Composable
fun BrowseConsentDialog(peerName: String, onAllow: (always: Boolean) -> Unit, onDeny: () -> Unit) {
    val t = MyDeskTheme.tokens
    var always by rememberSaveable { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = { },
        containerColor = t.raised,
        shape = RoundedCornerShape(t.shapes.card),
        title = { Text("$peerName wants to browse your photos, videos, music and shared folders", style = t.type.heading, color = t.ink) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Body(
                    "It can see them and copy the ones you pick on the PC. Files shows what you allowed in " +
                        "Settings > Browsing. Nothing is sent anywhere else.",
                )
                Row(
                    Modifier
                        .fillMaxWidth()
                        .defaultMinSize(minHeight = 48.dp)
                        .toggleable(value = always, role = Role.Checkbox, onValueChange = { always = it }),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text("Always allow $peerName", style = t.type.bodyStrong, color = t.ink, modifier = Modifier.weight(1f))
                    ToggleMark(always)
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { onAllow(always) }) {
                Text("Allow for this session", style = t.type.button.copy(fontSize = 15.sp), color = t.accentInk)
            }
        },
        dismissButton = {
            TextButton(onClick = onDeny) { Text("Don't allow", style = t.type.button.copy(fontSize = 15.sp), color = t.ink2) }
        },
    )
}
