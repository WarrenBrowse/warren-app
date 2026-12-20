# Warren VPN: Beta Release Procurement Guide

Consolidated procurement guide for signing certificates and external accounts required by `.github/workflows/release.yml` to produce signed installers on all 5 target platforms (Linux, macOS, Windows, iOS, Android).

Without these credentials the CI still builds unsigned artifacts (skip-if-no-secrets logic), useful for dry-runs, but the resulting binaries are not distributable to end users.

## Estimated annual cost

| Item | Cost | Recurrence |
|------|------|------------|
| Apple Developer Program (macOS notarization + iOS TestFlight) | 99 USD | annual |
| Windows Authenticode certificate (IV individual or OV org, cloud-signing) | ~200-280 EUR | annual (Sectigo, SSL.com, Certum) |
| Google Play Console developer account | 25 USD | one-time |
| Hetzner production servers (warren-exit-1 + warren-backend-api) | already provisioned | monthly |

Cost considered for the first year, baseline beta launch: **~400-500 EUR**.

## No company yet: what is actually reachable today

State on 2026-08-07: **no signing secret exists on `WarrenBrowse/warren-app`**
(`gh secret list` shows only the engine, core-read and update-publishing ones), so
every desktop installer the beta ships is unsigned. `pkgutil --check-signature` on
the published `WarrenVPN-Beta-1.1.2-macos-universal.pkg` answers `no signature`.
That is not only cosmetic on Windows: Smart App Control refuses to load an
unsigned DLL, so `warren-daemon.exe --register-service` fails and the NSIS
installer stops on "Failed to install Warren VPN Beta service".

The two platforms are NOT symmetric on what an entity buys you.

- **macOS needs no company.** The Apple Developer Program enrolls a natural
  person (Individual, 99 USD/year, no D-U-N-S, approval in about 24-48 h) and an
  Individual account issues **Developer ID Application** and **Developer ID
  Installer** certificates plus notarization, which is the whole macOS story. The
  certificate carries the person's legal name instead of a company name; that is
  the only difference the user sees. Nothing else about `docs/macos-signing.md`
  changes.
- **Windows has no free lane.** Azure Trusted Signing (renamed Azure Artifact
  Signing) is closed to us twice over: Public Trust for *individual* developers
  requires the developer to be located in the US or Canada, and the
  *organization* path requires roughly three years of verifiable operating
  history, which a freshly registered warrenBrowse SRL will not have. Both are
  Microsoft's own documented rules. The release workflow signs through Certum
  SimplySign instead (`docs/signing-accounts-agent-runbook.md` section 3).

So Windows means a classic Authenticode certificate from a CA in the Microsoft
Trusted Root Program. Since 2023-06-01 the private key must live on certified
hardware, so CI signs through the CA's cloud service (SSL.com eSigner, Certum
SimplySign, DigiCert KeyLocker) rather than from a `.pfx`.

| option | who it is issued to | rough price | what it fixes |
|---|---|---|---|
| Sectigo / SSL.com **IV** (Individual Validation) | a natural person, ID check | ~200-280 EUR/year | Smart App Control blocks, "unknown publisher" |
| Certum **Open Source Code Signing** | a natural person, publisher shown as "Open Source Developer" | ~100-190 EUR/year | same, cheaper, needs the project to be verifiably open source |
| Sectigo / SSL.com **OV** | the company, once it exists | ~270-280 EUR/year | same, publisher shows the company |
| any **EV** | the company | ~600-1000 EUR/year | the above plus instant SmartScreen reputation |

Two facts decide this table:

- **Smart App Control accepts any RSA signature from a CA in the Trusted Root
  Program.** EV is not required, which is what makes the cheap individual
  certificate worth buying: it turns a hard install failure into, at worst, a
  dismissable SmartScreen screen. Note the constraint in Microsoft's own page:
  SAC does not evaluate ECC signatures, so the certificate must be RSA.
- **SmartScreen reputation is per certificate and accrues with downloads.** Only
  EV grants it on day one. An IV or OV certificate still shows "Windows protected
  your PC" at first, which the user can click past.

Certum's open-source product is the cheapest lane but it verifies the project is
published under an open licence. warren-app is GPL-3.0 and warrenguard AGPL-3.0,
yet both repositories are private until launch, so eligibility has to be
confirmed with Certum before counting on it.

Since 2026-03-01 no publicly trusted code-signing certificate may be issued for
more than 458 days, so a multi-year purchase means scheduled reissues, not one
long certificate.

Recommended order, given a beta that is live and blocking real testers: enroll
Apple as an Individual first (it is the only fully closing fix and the fastest),
then buy one Windows IV certificate with cloud signing. Waiting for the SRL buys
nothing on Windows, because Trusted Signing stays out of reach for three years
after incorporation either way.

## Linux: no signing required

Linux `.deb`/`.rpm` are unsigned by convention (users verify via SHA-256 checksums published in GitHub Release). The CI auto-builds Linux artifacts without any procurement.

## macOS: Apple Developer Program

1. Subscribe to https://developer.apple.com/programs/. Cost: 99 USD/year. Enroll as
   an **Individual** while no company exists (no D-U-N-S, approval in about 24-48 h,
   Developer ID and notarization included); switch to Organization later if the
   published publisher name has to read warrenBrowse SRL rather than a person.
2. Once enrolled, generate two signing keys and certificates following `docs/macos-signing.md`:
    - "Developer ID Application" `.p12`
    - "Developer ID Installer" `.p12`
3. Notarization authenticates with the App Store Connect team API key (App Store Connect,
   Users and Access, Integrations, App Store Connect API, role Developer or App Manager),
   the same key the iOS job uploads with (`APPSTORECONNECT_API_KEY_*`, section iOS). Any
   runner can use it: the release job writes the `.p8` to a file only the runner user can
   read (`ci/notary-key.sh`) and `ci/notarize-pkg.sh` passes it to `notarytool`
   (`scripts/utils/notarytool-auth.sh`). That script runs after the build, outside its
   retry, and asks Apple for the verdict until a deadline (60 minutes by default,
   `WARREN_NOTARY_DEADLINE_MINUTES`). A new team's first submissions can be held a
   day or two for "additional analysis"; the error then names the submission, which
   keeps running at Apple (`xcrun notarytool info <id>`).

   Fallback, used only while that key is incomplete: a notarytool keychain profile,
   created in the runner user's own session on the self-hosted Mac (SSH cannot write
   that keychain):

   ```sh
   xcrun notarytool store-credentials warren-notary \
     --apple-id <email> \
     --team-id <team-id> \
     --password <app-specific-password>
   ```

4. Base64-encode the artifacts and add the following GitHub Secrets to `WarrenBrowse/warren-app`:

   ```sh
   base64 -i macos_signing_application.p12 | pbcopy  # paste into WARREN_CSC_LINK_MACOS
   ```

5. Required secrets:
    - `WARREN_CSC_LINK_MACOS`: base64 of `.p12` Developer ID Application
    - `WARREN_CSC_KEY_PASSWORD_MACOS`: passphrase of the `.p12`
    - `WARREN_CSC_INSTALLER_LINK_MACOS`: base64 of the `.p12` Developer ID Installer, which
      signs the `.pkg` (a separate certificate; without it the pkg ships unsigned and
      notarization refuses it)
    - `WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS`: passphrase of that `.p12`
    - `APPSTORECONNECT_API_KEY_BASE64`, `APPSTORECONNECT_API_KEY_ID`,
      `APPSTORECONNECT_API_ISSUER_ID`: the notarization key of step 3 (listed again under iOS)
    - or, as the fallback: `WARREN_NOTARIZE_KEYCHAIN`, the keychain path (default
      `~/Library/Keychains/login.keychain-db`), and `WARREN_NOTARIZE_KEYCHAIN_PROFILE`, the
      notarytool profile name (`warren-notary` above)

## Windows: Authenticode OV (or EV) certificate

> **Read "No company yet" above first.** Since 2023-06-01 CAs no longer deliver OV/EV
> certificates as a downloadable `.pfx` (keys must live on certified hardware). The release
> workflow signs with a **Certum Standard Code Signing** certificate held in SimplySign, its
> cloud service: the production Windows job signs in with `SIMPLYSIGN_USER` and
> `SIMPLYSIGN_TOTP_SECRET`, and `build.sh` signs by `SIMPLYSIGN_CERT_SHA1`
> (`signing-accounts-agent-runbook.md` section 3). The steps below describe the older
> downloadable `.pfx` model and apply to none of today's certificates.

1. Purchase a code-signing certificate from a recognized CA: **IV** (Individual Validation) while
   there is no company, **OV** (Organization Validation) once there is one. Recommended vendors:
    - SSL.com (~280 EUR/year, fast OV validation)
    - DigiCert (~430 USD/year)
    - Sectigo (~270 EUR/year)
2. Complete the OV validation process (typically 2-3 days). The CA verifies the organization (warrenBrowse SRL, the manufacturer of the client under the EU Cyber Resilience Act) via D-U-N-S number or equivalent EU registry.
3. Export the certificate as `.pfx` from the CA's portal. Apply a strong passphrase.
4. Base64-encode and add secrets:

   ```sh
   base64 -i warren-codesign.pfx | pbcopy  # paste into WARREN_CSC_LINK_WIN
   ```

5. Required secrets:
    - `WARREN_CSC_LINK_WIN`: base64 of the `.pfx`
    - `WARREN_CSC_KEY_PASSWORD_WIN`: passphrase

> Note: EV certificates (~600-1000 EUR/year) provide instant SmartScreen reputation but require a hardware token (USB key) which is incompatible with cloud CI. Skip unless distributing outside GitHub Releases.

## iOS: TestFlight + App Store Connect

1. Apple Developer Program enrollment (same as macOS, can share the 99 USD/year fee).
2. In Xcode, create an "iOS Distribution" certificate and matching provisioning profile for `com.warrenbrowse.vpn.ios`:
    - Bundle ID: `com.warrenbrowse.vpn.ios`
    - App Group: `group.com.warrenbrowse.vpn`
    - Capabilities: NetworkExtension, Personal VPN
3. Export the certificate as `.p12` with passphrase.
4. Download the `.mobileprovision` from https://developer.apple.com/account/resources/profiles/list.
5. Create an App Store Connect API key:
    - https://appstoreconnect.apple.com/access/api → Keys tab → "+"
    - Role: App Manager
    - Download the `.p8` key
6. Base64-encode and add secrets:

   ```sh
   base64 -i WarrenVPN_ios_distribution.p12 | pbcopy
   base64 -i WarrenVPN.mobileprovision | pbcopy
   base64 -i AuthKey_<id>.p8 | pbcopy
   ```

7. Required secrets:
    - `IOS_DISTRIBUTION_CERT_BASE64`: base64 of `.p12`
    - `IOS_DISTRIBUTION_PASSWORD`: passphrase
    - `IOS_APP_PROVISIONING_PROFILE_BASE64`, `IOS_TUNNEL_PROVISIONING_PROFILE_BASE64`: base64 of the
      `.mobileprovision` of the app (`com.warrenbrowse.vpn.ios`) and of its packet tunnel extension
      (`com.warrenbrowse.vpn.ios.PacketTunnel`)
    - `IOS_APP_PROVISIONING_PROFILE_BASE64_BETA`, `IOS_TUNNEL_PROVISIONING_PROFILE_BASE64_BETA`: the
      same two for the beta app (`com.warrenbrowse.vpn.ios.beta`, App Group
      `group.com.warrenbrowse.vpn.beta`)
    - `APPSTORECONNECT_API_KEY_BASE64`: base64 of `.p8`
    - `APPSTORECONNECT_API_KEY_ID`: key id (e.g. `ABCD123XYZ`)
    - `APPSTORECONNECT_API_ISSUER_ID`: issuer id (UUID shown next to the key)
    - `APPLE_DEVELOPER_TEAM_ID`: 10-char team id

   The iOS release job runs once the repository variable `WARREN_ENABLE_IOS` is `true`. A beta tag
   whose certificate, team id or two beta profiles are missing skips the iOS build with a notice;
   a production tag missing its own set fails the iOS job (`ci/ios-signing-ready.sh`).

## What a production tag does in the stores

No console step is left per release:

- **App Store**: `build-ios` archives under the App Store version `ci/appstore-release.py
  marketing-version` picks (the in-flight version, or the next calendar number once the last one is
  released, since Apple closes a released version's build train), uploads to TestFlight, then
  `submit-ios` waits for Apple's processing, attaches the build (cancelling the review of an older
  build of the same version), sets the release to happen on approval, writes each locale's
  "What's New" from the changelogs (`ci/store-release-notes.py`, from the second version on),
  copies the App Review information (contact, reviewer voucher, the VPN data answers App Review
  asked for on 2026-12-19) from the latest version onto a new version that lacks it, and submits
  the version for review. A tag cut after a rejection resubmits the rejected version with the new
  build, marking its rejected item resolved. A question from App Review still needs a human: the
  reply goes in the submission's messages and, when Apple asks for it, in the App Review notes,
  which the next versions then inherit.
- **Google Play**: the bundle goes to the production track with its release notes, which Play
  reviews and publishes on approval. While the listing is not public yet (Google's first review),
  it goes to the internal track instead, and `play-promote.yml` (every six hours) moves the newest
  internal build to production once the listing is public. Managed publishing stays off: it would
  hold every approved release for a manual publish.

## Android: Upload keystore + Play Console

1. Subscribe to https://play.google.com/console (25 USD one-time, individual or organization).
2. Generate an upload keystore (RSA 4096, 25-year validity):

   ```sh
   keytool -genkey -v \
     -keystore warren-upload.keystore \
     -alias warren-upload \
     -keyalg RSA -keysize 4096 -validity 9125 \
     -storetype JKS
   ```

   Backup the `.keystore` file in **at least 2 encrypted offline locations**. Losing it means losing the ability to push updates to `com.warrenbrowse.vpn` on Play Store, forever.

3. In Play Console, create the app `com.warrenbrowse.vpn`:
    - Setup → App integrity → enable "Use Play App Signing" (Google holds the App Signing key, we keep the Upload key locally).
    - Setup → Testers → create email list (e.g. `warren-internal@warrenbrowse.com`) for internal-test track.
4. Create a service account in Google Cloud Console:
    - https://console.cloud.google.com/iam-admin/serviceaccounts → new service account
    - Role: "Service Account User"
    - Generate a JSON key, download it.
5. In Play Console, link this service account:
    - Settings → API access → link the service account
    - Grant role: "Release manager"
6. Base64-encode and add secrets:

   ```sh
   base64 -i warren-upload.keystore | pbcopy
   base64 -i google-play-service-account.json | pbcopy
   ```

7. Required secrets:
    - `ANDROID_KEYSTORE_BASE64`: base64 of `.keystore`
    - `ANDROID_KEYSTORE_PASSWORD`: keystore passphrase
    - `ANDROID_KEY_ALIAS`: `warren-upload`
    - `ANDROID_KEY_PASSWORD`: key passphrase (often same as keystore)
    - `GOOGLE_PLAY_SERVICE_ACCOUNT_JSON_BASE64`: base64 of service account JSON

## Warren-core read-only token

Already required for path-dep checkout in CI:

- `WARREN_CORE_RO_TOKEN`: GitHub PAT with `repo:read` scope on `WarrenBrowse/warren-core`. Generate at https://github.com/settings/tokens.

## Auto-update: signing key + manifest host

Powers in-app updates and the forced-update screen. Full setup and rationale in
`docs/AUTO-UPDATE.md`; this is the procurement summary.

1. Generate a dedicated, offline ed25519 key (NOT the relay/admin key):
   ```sh
   cargo run -p mullvad-release -- generate-key   # prints Secret key + Public key
   ```
   Put the **Public key** in `mullvad-update/warren-trusted-metadata-signing-pubkeys` (committed),
   as the line `ed25519_legacy <public key hex>`.
2. One-time prep of the update host (Hetzner/Caddy, Let's Encrypt): create
   `/srv/warren-updates/desktop` owned by `warren-deploy`, add a CI deploy SSH key, and
   `docker compose up -d caddy`. See `docs/AUTO-UPDATE.md`.
3. Required secrets:
    - `WARREN_UPDATE_SIGNING_KEY`: the ed25519 **secret** (hex), as a secret
      of the `update-signing` environment, whose required reviewer approves
      each signature (only the `sign` job of `update-metadata.yml` uses it)
    - `WARREN_UPDATES_SSH_KEY`: CI deploy private key for `warren-deploy@<host>`
    - `WARREN_UPDATES_SSH_USER`: `warren-deploy`
    - `WARREN_UPDATES_SSH_HOST`: the host that runs the update receiver
      (`warren-updates-receive`, warren-stack); its host key is pinned in
      `ci/update-host.known_hosts`, so a new host means a new pin
    - the three above are beta's; production has its own set,
      `WARREN_UPDATES_SSH_KEY_PROD`, `_HOST_PROD` and `_USER_PROD`, with a
      deploy key of its own and the pin `warren-updates-prod`
4. Optional repo **variable** (not a secret): `WARREN_UPDATE_MIN_VERSION` to
   hard-block clients below a version.

Without `WARREN_UPDATE_SIGNING_KEY` the manifests are not published (the job is
a no-op), so the app simply never detects updates.

## Verification after procurement

The release workflow has no dry run: it starts only from a release tag
(`ci/resolve-release-channel.sh` refuses a branch). After all secrets are wired,
the next beta tag is the first signed build: check its run logs at
https://github.com/WarrenBrowse/warren-app/actions. Every signing step that was
previously `::warning::` should now run the signed-build branch.

If a sign step still skips, double-check the secret name spelling (GitHub is case-sensitive).

## Publisher identity: warrenBrowse SRL

warrenBrowse SRL (Romanian trade register J2026061571004, CUI 55817592, D-U-N-S 303237989) is
the manufacturer of the client under the EU Cyber Resilience Act (decision of 2026-10-13, Lexter
compliance report). `warrenBrowse SRL` is the company's official casing (the trade register prints
the name in capitals, which carries no casing), and every place that names a publisher uses it:

- the Windows PE resources: `CompanyName` and `LegalCopyright` in the `winres` block of every
  binary crate and in `windows/winfw/src/winfw/winfw.rc`;
- the `author` of `desktop/package.json` and `desktop/packages/mullvad-vpn/package.json`, and
  the electron-builder `copyright`;
- the Linux package `maintainer`, `copyright` and `vendor` of `mullvad-daemon`;
- the iOS `ORGANIZATIONNAME` and `NSHumanReadableCopyright`.

`test/unit/publisher-identity.spec.ts` (desktop vitest suite) pins every one of them. The
prebuilt kernel drivers under `dist-assets/binaries/` (split tunnel, wireguard-nt) keep their
upstream resources: they are signed by their vendor, and rebuilding them is a separate
attestation-signing task. The code-signing identities above are issued in the company name.

## Total checklist before tagging beta

- [ ] Apple Developer Program active (warrenBrowse SRL)
- [ ] macOS `.p12` Developer ID Application + Installer + App Store Connect API key (notarization)
- [ ] Windows OV `.pfx` certificate
- [ ] iOS Distribution certificate + provisioning profile + App Store Connect API key
- [ ] Android upload keystore + Google Play service account
- [ ] Auto-update: dedicated ed25519 signing key (pubkey committed, secret in CI) + update-host SSH secrets (`docs/AUTO-UPDATE.md`)
- [ ] All required secrets configured on `WarrenBrowse/warren-app`
- [ ] The first beta tag after the secrets are wired builds signed on all 5 platforms
- [ ] Internal-test groups created in TestFlight + Play Console with at least 1 tester email

Once all checkboxes are green, follow `docs/RUNBOOK-RELEASE.md` to tag and publish.
