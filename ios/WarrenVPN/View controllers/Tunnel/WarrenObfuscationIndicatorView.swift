//
//  WarrenObfuscationIndicatorView.swift
//  WarrenVPN
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Obfuscation indicator banner of the read-only obfuscation settings
//  screen: it explains that Warren traffic is indistinguishable from
//  regular HTTPS by default (no toggle, always-on baseline), since the
//  legacy WireGuard obfuscation methods do not apply to Warren tunnels.
//  The home's connection details name it on a line of their own.
//

import SwiftUI

/// Always-on obfuscation banner. HTTP/3 mimicry is the Warren
/// baseline (no Mullvad-style bridge/Shadowsocks rotation needed).
public struct WarrenObfuscationIndicatorView: View {
    /// The connect card hands its themed palette in; the settings screens,
    /// which have no light design, keep the dark one.
    let palette: ConnectSurfacePalette

    init(palette: ConnectSurfacePalette = ConnectSurfacePalette(theme: .dark)) {
        self.palette = palette
    }

    public var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "checkmark.shield.fill")
                .foregroundColor(palette.color(.pill))
                .font(.title3)
            VStack(alignment: .leading, spacing: 2) {
                Text(String(localized: "HTTP/3 mimicry active", table: "Settings"))
                    .font(.warrenSmallSemiBold)
                    .foregroundColor(palette.color(.text))
                Text(String(localized: "Your VPN traffic is indistinguishable from regular HTTPS browsing.", table: "Settings"))
                    .font(.warrenMicro)
                    .foregroundColor(palette.color(.textSecondary))
            }
            Spacer()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(
            RoundedRectangle(cornerRadius: 10)
                .fill(palette.color(.button))
                .overlay(
                    RoundedRectangle(cornerRadius: 10)
                        .strokeBorder(palette.color(.buttonLine), lineWidth: 0.5)
                )
        )
        .accessibilityElement(children: .combine)
        .accessibilityLabel(String(localized: "HTTP/3 mimicry is active. Traffic is indistinguishable from regular HTTPS.", table: "Settings"))
    }
}

/// Read-only obfuscation settings screen for Warren tunnels.
///
/// Warren runs warren-core's QUIC transport, whose HTTP/3 mimicry is
/// always-on and not togglable (disabling it would make Warren clients
/// immediately recognisable on the network). The legacy Mullvad obfuscation
/// methods (Shadowsocks, UDP-over-TCP, QUIC, LWO) are WireGuard-only and do
/// not apply to Warren tunnels, so no interactive picker is offered - this
/// mirrors the desktop anti-censorship view.
public struct WarrenObfuscationSettingsReadOnlyView: View {
    public init() {}

    public var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            WarrenObfuscationIndicatorView()

            // The desktop anti-censorship view and the Android tunnel screen
            // explain it in these words.
            Text(
                String(
                    localized: """
                        To evade censorship, Warren disguises the tunnel as ordinary web browsing: on the network it \
                        looks like standard browser traffic to a regular website (HTTP/3 on port 443). Obfuscation \
                        cannot be turned off, as traffic that stands out is traffic that can be blocked.
                        """,
                    table: "Settings"
                )
            )
            .font(.warrenSmall)
            .foregroundColor(.white.opacity(0.8))

            Spacer(minLength: 0)
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
