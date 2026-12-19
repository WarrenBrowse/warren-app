//
//  WarrenHostRequestTests.swift
//  WarrenRESTTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenREST

/// The store listings promise that the app sends no identifier, no app
/// version and no system version. URLSession fills in what a request leaves
/// unset: its default User-Agent names the app, its build number and the
/// CFNetwork and Darwin versions, its Accept-Language the user's languages,
/// the cookie store and the cache add cookies and validators.
///
/// The User-Agent is the token the Rust paths send
/// (`warren_contract::product::USER_AGENT`), so a server cannot tell a request
/// Swift built from one Rust built.
final class WarrenHostRequestTests: XCTestCase {
    func testARequestToAWarrenHostNamesNoVersionNoDeviceAndCarriesNoCookieOrValidator() throws {
        let url = try XCTUnwrap(URL(string: "https://api.warrenbrowse.com/v2/multihop/directory"))

        let request = WarrenHostRequest.get(url, timeout: 15)

        XCTAssertEqual(request.url, url)
        XCTAssertEqual(request.httpMethod, "GET")
        XCTAssertEqual(request.allHTTPHeaderFields, ["User-Agent": "warren-app", "Accept-Language": "*"])
        XCTAssertFalse(request.httpShouldHandleCookies)
        XCTAssertEqual(request.cachePolicy, .reloadIgnoringLocalCacheData)
        XCTAssertEqual(request.timeoutInterval, 15)
    }

    /// A request built anywhere else goes out with the headers URLSession
    /// fills in. The one other request the app builds goes to Apple's App
    /// Store lookup, which is not a Warren host.
    func testTheAppAndTheTunnelBuildNoRequestOutsideTheNeutralBuilder() throws {
        let iosDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()  // WarrenRESTTests
            .deletingLastPathComponent()  // ios
        let builder = "WarrenHostRequest.swift"
        let appStoreLookup = "AppVersionService.swift"
        // A request built by hand, or one URLSession builds from a bare URL.
        let spellings = [#"(?<!\w)URLRequest\("#, #"\.(data|bytes|download)\(from:"#]
        // Text every spelling contains, so the regex runs only on the few lines
        // that can match: run on every line it took 70 s once on a hosted
        // runner, past the test plan's 60 s allowance.
        let needles = ["URLRequest(", "(from:"]

        var offenders: [String] = []
        var scanned = 0
        for directory in [
            "WarrenVPN", "Shared", "PacketTunnel", "PacketTunnelCore", "WarrenREST", "WarrenRustRuntime",
            "WarrenTypes", "WarrenSettings", "WarrenLogging", "Operations", "Routing",
        ] {
            let base = iosDir.appendingPathComponent(directory)
            guard let walker = FileManager.default.enumerator(at: base, includingPropertiesForKeys: nil) else {
                continue
            }
            for case let file as URL in walker where file.pathExtension == "swift" {
                scanned += 1
                let name = file.lastPathComponent
                guard name != builder else { continue }
                let text = try String(contentsOf: file, encoding: .utf8)
                for line in text.split(separator: "\n") where needles.contains(where: { line.contains($0) }) {
                    let code = line.drop { $0 == " " }
                    if code.hasPrefix("//") || code.hasPrefix("*") { continue }
                    guard spellings.contains(where: { line.range(of: $0, options: .regularExpression) != nil })
                    else { continue }
                    if name == appStoreLookup, text.contains("\"https://itunes.apple.com/lookup\"") { continue }
                    offenders.append("\(name): \(code)")
                }
            }
        }
        XCTAssertGreaterThan(scanned, 500, "the scan found no sources")
        XCTAssertEqual(offenders, [], "build the request with WarrenHostRequest instead")
    }
}
