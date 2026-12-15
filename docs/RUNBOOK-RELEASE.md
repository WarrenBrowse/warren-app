# Warren VPN: release runbook

How a release is cut, what the pipeline does with it, and how to withdraw one.
Which channel is live and what is dormant is deployment state: the
`warren-release-channels` skill of the workspace has it. How the in-app update
works (signing, hosting, the forced-update floor): `docs/AUTO-UPDATE.md`.

## Channels and tags

The shape of the tag picks the channel, and nothing else does
(`ci/resolve-release-channel.sh`):

| tag | channel | artifacts | update host |
| --- | --- | --- | --- |
| `beta-vX.Y.Z` | beta | `WarrenVPN-Beta-*` | `api.beta.warrenbrowse.com` |
| `vX.Y.Z` | prod | `WarrenVPN-*` | `api.warrenbrowse.com` |

A run builds and publishes one channel. The two version series are independent,
and the app and the headless client (`daemon-v*`, `daemon-beta-v*`) share one
version space. A prod tag is refused while any signing identity is missing
(`ci/require-signing-identities.sh`).

## Before the tag

1. `main` is green: Warren checks, Android checks, iOS checks.
2. Bump the version with `scripts/release/bump-version.sh <X.Y.Z>` and commit
   the files it lists.
3. Write the version's notes in `CHANGELOG.md`, `CHANGELOG.fr.md` and
   `CHANGELOG.ro.md`, under `## [X.Y.Z] - <date>`. The release refuses a version
   missing from any of the three (`ci/require-release-notes.sh`): the GitHub
   release body, the in-app what's-new and the signed manifests all show them.
   Then `bash scripts/release/generate-changes-txt.sh` writes the bundled
   what's-new files from them, which `changes-txt.spec.ts` holds to the
   changelogs on every push.
4. Optional: `bash scripts/release/verify-beta.sh` runs locally what the release
   would catch.
5. Optional: to force clients below a version to update, set the channel's
   floor before tagging: `scripts/release/set-update-min-version.sh --beta
   <version>` (without `--beta` for prod).
6. Push to `main` and wait for its checks.
7. **Required: update while connected.** Dispatch the arm64 packaging smoke on
   the commit you will tag (`gh workflow run linux-arm64-smoke.yml --repo
   WarrenBrowse/warren-app --ref main -f channel=beta`), download its
   `warren-linux-arm64-*` artifact, and in a throwaway Debian 13 VM run
   `scripts/release/check-update-while-connected.sh --from <live release .deb>
   --to <candidate .deb> --runs 5` with a fresh test wallet. Its header has the
   VM commands. Every run must get egress back through the tunnel within the
   bound (120 s), with no packet outside the tunnel and the API. Run it from
   the live release, and from the release before it when that one is still in
   use. An in-app update while connected once left every Linux host offline
   until the user pressed Disconnect, and nothing else exercises that path.
   After the publish, run it again with `--to manifest` from the previous
   release: that path is the app's own Update button against the served
   channel.

## Tag and push

```sh
git tag -l 'beta-v[0-9]*' | sort -V | tail -1   # never a bare `git tag -l | tail`
git ls-remote --tags origin 'beta-v*'
git tag -a beta-vX.Y.Z -m "Warren VPN Beta X.Y.Z"
git push origin beta-vX.Y.Z
```

`tag-guard` then refuses, before anything is built:

- a ref that is not a release tag;
- a tagged commit that `origin/main` does not carry (`ci/require-tag-on-main.sh`);
- a version that is not strictly above every tag of its series
  (`ci/check-release-version.sh`);
- missing release notes, and on prod a missing signing identity.

A failed run is re-run from the Actions tab, or with `gh workflow run
release.yml --ref beta-vX.Y.Z`: the workflow only starts from the tag itself.

## What the pipeline does

`.github/workflows/release.yml`, in order:

1. `tests`: the whole Warren test scope (`warren-tests.yml`, the same suite as
   the push gate). Nothing is built if it fails.
2. Builds, each uploading to a draft release and recording the hashes of what
   it uploads:
   - `build-macos`: universal `.pkg`, on the self-hosted macOS pool, or on
     `macos-26` when `WARREN_RELEASE_RUNNERS` is `hosted` (below);
   - `build-linux`, `build-linux-arm64`: `.deb`, `.rpm`, `.pacman`, on
     `ubuntu-24.04` and `ubuntu-24.04-arm` inside the Debian 11 build image;
   - `build-linux-sysvinit`, `build-nixos`: repackage the amd64 `.deb` and
     install-test it;
   - `build-windows`: the NSIS installer, on `windows-2025`;
   - `build-android`: the APK (and the AAB on prod), on the self-hosted macOS
     pool, or on `ubuntu-24.04` when `WARREN_RELEASE_RUNNERS` is `hosted`;
   - `build-ios`: dormant until the repository variable `WARREN_ENABLE_IOS` is
     `true`.
   Signing is per platform and only happens when its secrets exist
   (`docs/RELEASE-PROCUREMENT.md`).
3. `release-headless` (`release-daemon.yml`): the warren-cli release of the same
   version.
4. `publish-release`, once every build and the headless release succeeded:
   refuses a draft that does not hold exactly the bytes the builds recorded
   (`ci/release-asset-sums.sh`), writes `SHA256SUMS` from those hashes, sets the
   notes and publishes. A beta is a pre-release and never becomes `latest`.
5. `publish-update-metadata` (`update-metadata.yml`): generates the update
   manifests, signs them in a job that holds only the update key, uploads
   installers and manifests to the update host through its receiver, attaches
   the torrents and `SHA256SUMS.sshsig` to the release, and asks the tracker
   whether the release is seeded (a warning, never a failure). The download
   page reads `downloads.json` from the update host: nothing to edit by hand.

## When the Mac cannot build: hosted runners

The macOS pkg, the headless macOS bundle and the Android APK build on the
self-hosted Mac, whose memory guard kills the largest process once its
compressed memory passes its threshold: a release's fat-LTO `warren-daemon`
link or its Gradle daemon (beta 1.1.62 and 1.1.64). The repository variable
`WARREN_RELEASE_RUNNERS=hosted` moves those three legs to GitHub-hosted
runners (`ci/release-runners.sh`); unset, they stay on the Mac. A tag push reads
it, so set it before pushing the tag, and delete it afterwards unless the Mac
should stay out of releases:

```sh
gh variable set WARREN_RELEASE_RUNNERS --repo WarrenBrowse/warren-app --body hosted
git push origin beta-vX.Y.Z
gh variable delete WARREN_RELEASE_RUNNERS --repo WarrenBrowse/warren-app
```

What differs from a Mac-built release: the macOS binaries are linked by the
image's Xcode instead of the Mac's command line tools, and the APK is signed
with the same debug key, installed from the secret
`ANDROID_FALLBACK_KEYSTORE_BASE64` (the signer check still compares it with
`android/fallback-signer.sha256`). A signed macOS build notarizes there with
the App Store Connect API key (`APPSTORECONNECT_API_KEY_BASE64`,
`APPSTORECONNECT_API_KEY_ID`, `APPSTORECONNECT_API_ISSUER_ID`), and is
refused while that key is incomplete, since the fallback notarytool keychain
profile exists on the Mac only.

To prove a change to the pipeline without releasing anything, dispatch it with
publish off, from a branch or from `main`:

```sh
gh workflow run release.yml --repo WarrenBrowse/warren-app --ref <branch> \
  -f publish=false -f release-runners=hosted
```

That run is named `Build-only release run of <branch>`, builds every leg of the
beta channel at the checkout's version (a `-dev-` build), keeps the installers
as run artifacts, and writes to no GitHub release, no update host and no
warren-cli release: every draft upload, `publish-release` and the warren-cli
`finalise` require `publish`, and `refresh-update-metadata.yml` ignores its
failure.

A failed Release run triggers `refresh-update-metadata.yml`, which re-signs the
latest published release of each live channel, so a run that died after
publishing never leaves the served manifests behind. The same workflow runs on
the first of every month to renew the manifests' expiry.

## Withdrawing a release

Clients take the highest version listed in the signed manifest, and the
history is carried from one manifest to the next, so withdrawing a version is
re-signing the release below it without it:

```sh
gh workflow run refresh-update-metadata.yml --repo WarrenBrowse/warren-app \
  -f tag=beta-v<previous good version> -f drop_version=<bad version>
```

Several versions are comma-separated. Then fix on `main` and cut the next
version; the withdrawn version stays out of every later manifest. Leave the
GitHub release and its tag in place: the tag guard refuses to reuse a version
anyway.

## Versioning

- Desktop and Android share the version (`bump-version.sh`); iOS keeps its
  calendar version in `ios/Configurations/Version.xcconfig`.
- The beta Android `versionCode` is computed from the tag
  (`major * 10000 + minor * 100 + patch`), so it only grows along the beta
  line.
