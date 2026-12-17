package com.warrenbrowse.vpn.lib.repository

/**
 * The native account deletion (the `warren-jni` `deleteAccount` export). Kept apart from
 * [WarrenJniBridge] so its consumer and its fakes carry only this call.
 */
fun interface WarrenAccountDeletionBridge {
    /**
     * Deletes the account of the wallet [mnemonic] derives from the server: its subscription and
     * every record tied to its key. `true` once the server holds nothing of it, `false` when it
     * kept the account (refused, unreachable). Blocks on a network call: invoke it off the main
     * thread.
     */
    fun deleteAccount(mnemonic: String): Boolean
}
