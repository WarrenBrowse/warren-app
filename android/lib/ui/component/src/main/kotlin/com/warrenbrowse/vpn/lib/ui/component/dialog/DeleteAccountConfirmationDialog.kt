package com.warrenbrowse.vpn.lib.ui.component.dialog

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.tooling.preview.Preview
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.ui.theme.AppTheme
import com.warrenbrowse.vpn.lib.ui.theme.Dimens

@Preview
@Composable
private fun PreviewDeleteAccountConfirmationDialog() {
    AppTheme { DeleteAccountConfirmationDialog(onDelete = {}, onDismiss = {}) }
}

/**
 * Deleting the account throws away the time left on it, on the server, for every device, so the
 * action waits for an explicit acknowledgement of that loss.
 */
@Composable
fun DeleteAccountConfirmationDialog(onDelete: () -> Unit, onDismiss: () -> Unit) {
    var acknowledged by remember { mutableStateOf(false) }
    NegativeConfirmationDialog(
        message = stringResource(R.string.account_delete_confirm_title),
        messageStyle = MaterialTheme.typography.titleMedium,
        confirmationText = stringResource(R.string.account_delete),
        isConfirmEnabled = acknowledged,
        body = {
            Column(verticalArrangement = Arrangement.spacedBy(Dimens.mediumPadding)) {
                Text(stringResource(R.string.account_delete_body))
                Row(
                    modifier = Modifier.fillMaxWidth().clickable { acknowledged = !acknowledged },
                    horizontalArrangement = Arrangement.spacedBy(Dimens.smallPadding),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Checkbox(checked = acknowledged, onCheckedChange = { acknowledged = it })
                    Text(stringResource(R.string.account_delete_ack))
                }
            }
        },
        onConfirm = onDelete,
        onBack = onDismiss,
    )
}
