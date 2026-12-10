package com.warrenbrowse.vpn.feature.appinfo.api

import com.warrenbrowse.vpn.core.NavKey2
import kotlinx.parcelize.Parcelize

@Parcelize data class ChangelogNavKey(val isModal: Boolean = false) : NavKey2
