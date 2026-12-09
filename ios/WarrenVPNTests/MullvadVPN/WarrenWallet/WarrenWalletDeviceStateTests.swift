//
//  WarrenWalletDeviceStateTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import WarrenSettings
import XCTest
@testable import WarrenVPN

final class WarrenWalletDeviceStateTests: XCTestCase {
    func test_walletBacked_carriesSS58AsAccountNumber() {
        let state = DeviceState.walletBacked(
            ss58Address: "wb7kgy8FF4exampleAddr",
            publicKeyHex: "00112233aabbccdd"
        )
        XCTAssertEqual(state.accountData?.number, "wb7kgy8FF4exampleAddr")
        XCTAssertEqual(state.accountData?.identifier, "00112233aabbccdd")
    }

    func test_walletBacked_isLoggedInAndNeverExpires() {
        let state = DeviceState.walletBacked(ss58Address: "wbAddr", publicKeyHex: "deadbeef")
        XCTAssertTrue(state.isLoggedIn)
        XCTAssertEqual(state.accountData?.expiry, .distantFuture)
        XCTAssertEqual(state.accountData?.isExpired, false)
    }

    /// The placeholder is no answer of the account API: nothing reads it as one.
    func test_walletBacked_hasNoFetchedExpiryUntilTheAPIAnswers() throws {
        var account = try XCTUnwrap(
            DeviceState.walletBacked(ss58Address: "wbAddr", publicKeyHex: "deadbeef").accountData)
        XCTAssertNil(account.fetchedExpiry)

        let answered = Date(timeIntervalSince1970: 1_800_000_000)
        account.expiry = answered
        XCTAssertEqual(account.fetchedExpiry, answered)
    }

    /// The header's time left read the placeholder as "1974 years" before the
    /// first expiry fetch answered, and kept it while the fetch failed.
    func test_walletBacked_headerShowsNoTimeLeftBeforeTheFirstFetch() {
        let state = DeviceState.walletBacked(ss58Address: "wbAddr", publicKeyHex: "deadbeef")

        let header = RootDeviceInfoViewModel(isPresentingAccountExpiryBanner: false, deviceState: state)

        XCTAssertNil(header.configuration.expiry)
    }

    func test_walletBacked_headerShowsAFetchedExpiry() throws {
        var account = try XCTUnwrap(
            DeviceState.walletBacked(ss58Address: "wbAddr", publicKeyHex: "deadbeef").accountData)
        let device = try XCTUnwrap(
            DeviceState.walletBacked(ss58Address: "wbAddr", publicKeyHex: "deadbeef").deviceData)
        let answered = Date().addingTimeInterval(86_400 * 30)
        account.expiry = answered

        let header = RootDeviceInfoViewModel(
            isPresentingAccountExpiryBanner: false, deviceState: .loggedIn(account, device))

        XCTAssertEqual(header.configuration.expiry, answered)
    }

    /// The home footer's "N years left" read the same placeholder.
    func test_walletBacked_footerShowsNoTimeLeftBeforeTheFirstFetch() throws {
        var account = try XCTUnwrap(
            DeviceState.walletBacked(ss58Address: "wbAddr", publicKeyHex: "deadbeef").accountData)
        let footer = HomeFooterModel()

        footer.show(account)
        XCTAssertEqual(footer.pubkey, "wbAddr")
        XCTAssertNil(footer.expiry)

        let answered = Date().addingTimeInterval(86_400 * 30)
        account.expiry = answered
        footer.show(account)
        XCTAssertEqual(footer.expiry, answered)
    }

    func test_walletBacked_deviceDataIsPresentForScaffolding() {
        let state = DeviceState.walletBacked(ss58Address: "wbAddr", publicKeyHex: "deadbeef")
        XCTAssertEqual(state.deviceData?.identifier, "deadbeef")
        XCTAssertEqual(state.deviceData?.name, "warren-wallet")
    }
}
