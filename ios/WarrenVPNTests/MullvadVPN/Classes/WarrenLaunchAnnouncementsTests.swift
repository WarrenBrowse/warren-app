//
//  WarrenLaunchAnnouncementsTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
import XCTest

@testable import WarrenRustRuntime
@testable import WarrenVPN

private let now = Date(timeIntervalSince1970: 1_800_000_000)

private func announcement(
    id: String = "a1",
    campaign: String? = nil
) -> WarrenAnnouncement {
    WarrenAnnouncement(
        id: id,
        headline: "Production is open",
        body: "Your beta account gets a free month.",
        level: .warning,
        cta: nil,
        voucherCampaignID: campaign
    )
}

final class WarrenLaunchAnnouncementsTests: XCTestCase {
    func testAFetchIsDueUntilOneLandsAndAgainAfterTheInterval() {
        XCTAssertTrue(warrenAnnouncementsFetchIsDue(lastFetch: nil, now: now, interval: 300))
        XCTAssertFalse(
            warrenAnnouncementsFetchIsDue(
                lastFetch: now.addingTimeInterval(-60),
                now: now,
                interval: 300
            )
        )
        XCTAssertTrue(
            warrenAnnouncementsFetchIsDue(
                lastFetch: now.addingTimeInterval(-300),
                now: now,
                interval: 300
            )
        )
        // A clock rollback counts as due rather than silencing the poll for an
        // arbitrary while.
        XCTAssertTrue(
            warrenAnnouncementsFetchIsDue(
                lastFetch: now.addingTimeInterval(3600),
                now: now,
                interval: 300
            )
        )
    }

    func testALapsedSetShowsNothingWithoutAFurtherFetch() {
        // The whole anti-freeze rule: a blocked or hostile network can suppress
        // a card (it could suppress the whole API anyway) but can never freeze
        // one on screen.
        let held = WarrenHeldAnnouncements(
            announcements: [announcement()],
            activeUntil: now.addingTimeInterval(60)
        )

        XCTAssertEqual(WarrenLaunchAnnouncements.displayable(held, now: now).count, 1)
        XCTAssertTrue(
            WarrenLaunchAnnouncements.displayable(held, now: now.addingTimeInterval(60)).isEmpty
        )
        XCTAssertTrue(
            WarrenLaunchAnnouncements.displayable(.empty, now: now).isEmpty,
            "nothing is displayed before an envelope has ever verified"
        )
    }

    func testAVerifiedFetchIsPublishedAndAnnouncedAsAChange() async {
        var changes = 0
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "a1")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(read: { _ in .verified(live) })
        feed.didChange = { changes += 1 }

        await feed.refresh()

        XCTAssertEqual(feed.announcements.map(\.id), ["a1"])
        XCTAssertEqual(changes, 1)

        // The same set again is not a change: the banner is not re-rendered on
        // every poll of an unchanged announcement.
        await feed.refresh()
        XCTAssertEqual(changes, 1)
    }

    func testAnEnvelopeThatDidNotVerifyLeavesTheHeldSetAlone() async {
        var verified = true
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "a1")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(read: { _ in verified ? .verified(live) : .refused })
        await feed.refresh()
        XCTAssertEqual(feed.announcements.count, 1)

        verified = false
        await feed.refresh()

        XCTAssertEqual(
            feed.announcements.map(\.id),
            ["a1"],
            "a refusal must not erase an announcement the operator has not withdrawn"
        )
    }

    func testAFetchThatNeverGotAnAnswerLeavesTheHeldSetAlone() async {
        var reachable = true
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "a1")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(read: { _ in reachable ? .verified(live) : .unanswered })
        await feed.refresh()
        XCTAssertEqual(feed.announcements.count, 1)

        reachable = false
        await feed.refresh()

        XCTAssertEqual(feed.announcements.map(\.id), ["a1"])
    }

    func testAnUnansweredReadIsDueAgainAndARefusedOneWaitsForTheInterval() async {
        var reads = 0
        var answer = WarrenAnnouncementsRead.unanswered
        let feed = makeFeed(read: { _ in
            reads += 1
            return answer
        })

        await feed.refreshIfDue()
        await feed.refreshIfDue()
        XCTAssertEqual(reads, 2, "no answer came, so the next activation asks again")

        answer = .refused
        await feed.refreshIfDue()
        await feed.refreshIfDue()
        XCTAssertEqual(reads, 3, "a refused answer is an answer: the next one waits for the interval")
    }

    func testTheWalletIsOnlyTouchedForAnAnnouncementThatCarriesAnOffer() async {
        var asked: [String] = []
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "plain", campaign: nil)],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { campaign in
                asked.append(campaign)
                return .drawn("ABCD1234EFGH5678")
            }
        )

        await feed.refresh()

        XCTAssertEqual(
            asked,
            [],
            "the signed lookup is the one request here tied to an account; it is never speculative"
        )
        XCTAssertNil(
            feed.announcements.first?.voucherCode,
            "no campaign, no code block"
        )
    }

    func testACampaignBearingAnnouncementCarriesThisAccountsCode() async {
        var asked: [String] = []
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { campaign in
                asked.append(campaign)
                return .drawn("ABCD1234EFGH5678")
            }
        )

        await feed.refresh()

        XCTAssertEqual(asked, ["prod-launch"])
        XCTAssertEqual(feed.announcements.first?.voucherCode, "ABCD1234EFGH5678")
    }

    func testAnAccountOutsideTheCohortStillReadsTheAnnouncement() async {
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(read: { _ in .verified(live) }, voucher: { _ in .outside })

        await feed.refresh()

        XCTAssertEqual(feed.announcements.count, 1)
        XCTAssertNil(feed.announcements.first?.voucherCode)
    }

    func testTheCodeIsDrawnOnceAndNotAskedForAgainOnEveryPoll() async {
        var asked: [String] = []
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { campaign in
                asked.append(campaign)
                return .drawn("ABCD1234EFGH5678")
            }
        )

        await feed.refresh()
        await feed.refresh()
        await feed.refresh()

        // The lookup is wallet-signed. Re-issuing it on every five minute
        // refresh would turn a one-shot draw into a presence beacon: the
        // backend would learn roughly when this wallet has the app open, for
        // the life of the campaign.
        XCTAssertEqual(asked, ["prod-launch"])
        XCTAssertEqual(feed.announcements.first?.voucherCode, "ABCD1234EFGH5678")
    }

    func testAnAccountOutsideTheCohortIsNotAskedForAgain() async {
        var asked: [String] = []
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { campaign in
                asked.append(campaign)
                return .outside
            }
        )

        await feed.refresh()
        await feed.refresh()

        // Outside the cohort is a final server answer, not a failure to retry.
        XCTAssertEqual(asked, ["prod-launch"])
        XCTAssertNil(feed.announcements.first?.voucherCode)
    }

    func testALookupThatNeverAnsweredIsAskedAgainOnTheNextPoll() async {
        var asked: [String] = []
        var reachable = false
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { campaign in
                asked.append(campaign)
                return reachable ? .drawn("ABCD1234EFGH5678") : .unanswered
            }
        )

        await feed.refresh()
        XCTAssertNil(feed.announcements.first?.voucherCode)

        reachable = true
        await feed.refresh()

        // A transient outage must never tell a cohort member they were never
        // eligible, so nothing is held for it.
        XCTAssertEqual(asked, ["prod-launch", "prod-launch"])
        XCTAssertEqual(feed.announcements.first?.voucherCode, "ABCD1234EFGH5678")
    }

    func testAnAccountSwitchDropsTheCodeDrawnForThePreviousWallet() async {
        var asked: [String] = []
        var address = "wbAAAA"
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { campaign in
                asked.append(campaign)
                return .drawn("ABCD1234EFGH5678")
            },
            address: { address }
        )

        await feed.refresh()
        XCTAssertEqual(feed.announcements.first?.voucherCode, "ABCD1234EFGH5678")

        address = "wbBBBB"
        await feed.refresh()

        // A code belongs to the wallet that asked for it, and the wallet that
        // replaces it has its own or none at all.
        XCTAssertEqual(asked, ["prod-launch", "prod-launch"])
    }

    func testACodeDrawnForAWalletReplacedMidRequestIsNeverShown() async {
        var address = "wbAAAA"
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { _ in
                // The user restores another wallet while the signed request is
                // in flight.
                address = "wbBBBB"
                return .drawn("ABCD1234EFGH5678")
            },
            address: { address }
        )

        await feed.refresh()

        XCTAssertNil(
            feed.announcements.first?.voucherCode,
            "the previous wallet's code must never reach the new account's screen"
        )
    }

    func testADeviceHoldingNoWalletIsNeverAskedForACode() async {
        var asked: [String] = []
        let live = WarrenVerifiedAnnouncements(
            announcements: [announcement(id: "launch", campaign: "prod-launch")],
            activeUntil: Date().addingTimeInterval(3600)
        )
        let feed = makeFeed(
            read: { _ in .verified(live) },
            voucher: { campaign in
                asked.append(campaign)
                return .drawn("ABCD1234EFGH5678")
            },
            address: { nil }
        )

        await feed.refresh()

        XCTAssertEqual(asked, [])
        XCTAssertEqual(feed.announcements.count, 1, "the operator's text still reaches the reader")
        XCTAssertNil(feed.announcements.first?.voucherCode)
    }

    /// The operator writes one document for every channel. The App Store build
    /// may not open a checkout, a sales page or a download (guidelines 3.1.1,
    /// 3.1.3 and 2.5.2), so it drops such a call to action and keeps the card.
    func testTheStoreBuildKeepsTheCardAndDropsACallToActionItMayNotOpen() async {
        let feed = makeFeed(read: { _ in .verified(Self.launchCards) }, isStoreBuild: true)

        await feed.refresh()

        XCTAssertEqual(feed.announcements.map(\.id), ["download", "blog"])
        XCTAssertNil(feed.announcements[0].cta)
        XCTAssertEqual(feed.announcements[1].cta, Self.launchCards.announcements[1].cta)
    }

    func testABuildOutsideTheStoreKeepsEveryCallToAction() async {
        let feed = makeFeed(read: { _ in .verified(Self.launchCards) }, isStoreBuild: false)

        await feed.refresh()

        XCTAssertEqual(feed.announcements, Self.launchCards.announcements)
    }

    private static let launchCards = WarrenVerifiedAnnouncements(
        announcements: [
            WarrenAnnouncement(
                id: "download",
                headline: "Production is open",
                body: "Get the production app.",
                level: .warning,
                cta: WarrenAnnouncementCta(label: "Get Warren", url: URL(string: "https://warren.ro/telecharger")!)
            ),
            WarrenAnnouncement(
                id: "blog",
                headline: "What changed",
                body: "The release notes.",
                level: .info,
                cta: WarrenAnnouncementCta(
                    label: "Read",
                    url: URL(string: "https://warren.ro/blog/production-is-open")!
                )
            ),
        ],
        activeUntil: Date().addingTimeInterval(3600)
    )

    private func makeFeed(
        read: @escaping (String) async -> WarrenAnnouncementsRead,
        voucher: @escaping (String) async -> WarrenCampaignVoucherAnswer = { _ in .outside },
        address: @escaping () async -> String? = { "wbAAAA" },
        isStoreBuild: Bool = false
    ) -> WarrenLaunchAnnouncements {
        WarrenLaunchAnnouncements(
            currentVersion: "2026.3",
            isStoreBuild: isStoreBuild,
            backend: WarrenLaunchAnnouncements.Backend(
                read: read,
                address: address,
                voucher: voucher
            )
        )
    }
}
