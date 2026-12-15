# Warren VPN: Auto-update and forced-update system

How Warren detects new versions, lets users update in-app, and can hard-block
clients that are too old. This covers the desktop app today and the design for
bringing Android and iOS into the same flow.

For the per-release operational steps, see `RUNBOOK-RELEASE.md`. This document
is the architecture and the why.

## Design decision

Warren is a fork of Mullvad, which already ships a complete, signed update
pipeline (the `mullvad-update` crate: signed metadata, staged rollout, in-app
download + verify + launch). The fork had **disabled** it ("Warren uses GitHub
Releases", updater never spawned). We **re-enabled and re-pointed** that
infrastructure instead of bolting on `electron-updater`, because:

- It updates the privileged daemon, not just the Electron GUI bundle.
- It already verifies the installer's SHA-256 against the signed metadata.
- It already has a forced-update primitive (the `supported` flag).
- It avoids a second, redundant update mechanism fighting the daemon-driven one.

`electron-updater` was rejected: it only updates the GUI, has no daemon
awareness, and no forced-update concept.

## How it works (desktop)

```
api.warrenbrowse.com/updates/desktop/{macos,windows,linux}.json   signed (ed25519)
        │   metadata_version (anti-rollback), metadata_expiry,
        │   minimum_supported_version, releases[]{ installers[arch]{url, sha256, size} }
        ▼  HTTPS, TLS pinned to ISRG Root X1 (Let's Encrypt)
warren-daemon  ── version updater (mullvad-daemon/src/version/check.rs) ──┐
        │   verify signature + anti-rollback, detect arch, build VersionCache
        ▼  gRPC AppVersionInfo { supported, suggested_upgrade }
GUI (Electron renderer)
        ├─ supported = true,  upgrade available → soft notification + /settings/app-upgrade
        └─ supported = false (running < minimum)  → BlockingUpdateGate replaces the whole UI
                 └─ "Update" runs the in-app download/verify/install; "Quit" exits.
                    The VPN tunnel is left untouched (the user stays protected).
```

### Components

| Concern | Location |
| --- | --- |
| Daemon version poller | `mullvad-daemon/src/version/check.rs` (`spawn_version_updater`, `check_once`, `current_version_is_supported`) |
| Daemon version router | `mullvad-daemon/src/version/router.rs` (`spawn_version_router`) |
| Signed metadata format | `mullvad-update/src/format/response.rs` (`Response`, incl. `minimum_supported_version`) |
| Fetch + verify | `mullvad-update/src/client/api.rs` (`HttpVersionInfoProvider`) |
| Trusted signing pubkey(s) | `mullvad-update/warren-trusted-metadata-signing-pubkeys` |
| Default endpoint | `mullvad-update/src/defaults.rs` (`WARREN_RELEASES_URL`) |
| In-app download/install | `mullvad-update` downloader + `desktop/.../views/app-upgrade/` |
| Soft notification | `desktop/.../shared/notifications/{update-available,unsupported-version}.ts` |
| Forced-update gate | `desktop/.../components/BlockingUpdateGate.tsx` + `views/blocked-update/BlockedUpdateView.tsx` |

### Detection

The daemon polls every 6 hours (5 min retry on error) and on demand when a
frontend asks. It fetches `{base}/{platform}.json`, verifies the ed25519
signature against the trusted pubkey(s), enforces the `metadata_version`
anti-rollback floor, picks the installer for the running CPU architecture, and
emits an `AppVersionInfo` to the GUI. Detection and the in-app install run on
macOS, Windows and Linux (`in_app_upgrade` cfg). On Linux the installer also
has to match the package format that owns the install; see "Linux" below.

### Forced update (the `minimum_supported_version` lever)

The manifest carries an optional `minimum_supported_version`. The daemon
computes:

```
supported = current_version >= minimum_supported_version      (if the field is set)
          = current_version is listed in releases[],
            or is newer than every release listed there        (fallback)
          = true                                               (always, for -dev builds)
```

`supported` rides the existing `AppVersionInfo.supported` gRPC field (no proto
change). In the renderer, `BlockingUpdateGate` replaces the entire UI with
`BlockedUpdateView` when `connectedToDaemon && consistent && !supported`. The
gate is non-escapable; the only actions are "Update" (runs the existing in-app
upgrade flow, or the download page for an install no published package fits)
and "Quit". The VPN is left running.

To force an update, set the repo variable `WARREN_UPDATE_MIN_VERSION` (see
below) so the next published manifest declares the new floor. It is graduated:
a normal release with no floor bump only shows the soft "update available"
notification. The beta channel has its own floor, `WARREN_UPDATE_MIN_VERSION_BETA`,
read only by a `beta-v*` release: the two version series are independent, so
a prod floor never reaches a beta manifest and the reverse. Manage both with
the helper:

```sh
scripts/release/set-update-min-version.sh            # show current value
scripts/release/set-update-min-version.sh 1.2.0      # block clients below 1.2.0
scripts/release/set-update-min-version.sh --unset    # back to optional updates
scripts/release/set-update-min-version.sh --beta 1.0.0   # the beta channel's floor
```

## Linux

A Linux release ships one package per format, and only the package manager
that owns the running install can upgrade it, as root. So the flow differs from
macOS and Windows after the download:

1. **Which package.** At startup the daemon asks `dpkg-query -S`, `rpm -qf` and
   `pacman -Qqo` which package owns its own binary, and accepts only its own
   product package (`warren-vpn`, `warren-vpn-beta`, or the `-sysvinit` repack):
   the headless daemon package ships the same binary and must never be
   "upgraded" into the desktop app. A Nix store path, a tarball or an unknown
   owner has no format (`mullvad-update/src/linux.rs`).
2. **Which installer.** `linux.json` lists each package with its
   `package_format`; the daemon picks the one matching its format and
   architecture. A release with none for this install (NixOS, a format a
   release stopped shipping) is still reported, with `manual_install_only` set
   on the suggested upgrade, so the GUI and `warren upgrade` send it to the
   download page and the forced-update gate keeps working.
3. **Download and verify.** Same downloader as macOS and Windows, into the
   root-owned cache, checked against the signed manifest's SHA-256. The file
   keeps its format's extension: apt and dnf only read an argument as a local
   file when it ends in `.deb` or `.rpm`.
4. **Install.** The GUI (or `warren upgrade`) calls `AppUpgradeInstall`. The
   request names no file: the daemon re-checks the checksum of the package it
   verified itself and hands it to the package manager (`apt-get install`,
   `dnf install`, `zypper install --allow-unsigned-rpm`, `yum`, `rpm -U` or
   `pacman -U`). The package's scripts stop the daemon halfway through, so the
   job cannot be the daemon's child: it runs as a transient systemd unit
   (`<product>-upgrade`, whose fixed name makes systemd refuse a second
   concurrent upgrade) or, without systemd, in a session of its own (`setsid
   -f`). It writes `running`, then `exit <code>`, to
   `/run/<product>-upgrade.status`, and the package manager's output to
   `app-upgrade.log` in the daemon's log directory
   (`mullvad-daemon/src/version/linux_upgrade.rs`).
5. **Relaunch.** The package scripts close the GUI (`before-remove.sh`), so
   before asking for the install the GUI starts a detached shell script that
   waits for the status file to leave `running` and then starts the new GUI,
   unless the old one is still alive because the upgrade failed before closing
   it (`desktop/.../src/main/linux-app-upgrade.ts`). A failed package manager
   reaches the GUI through the same file, as `INSTALLER_FAILED`.

What makes an update while connected come back on its own: the package's
preinstall seals the host (`warren-setup prepare-restart`, which arms the
temporary restart lockdown) before it stops the daemon, so the new daemon
starts behind the kill switch, where no name resolves. It reaches the API, and
mints the session tokens its tunnel needs, only through the address stored in
`api-ip-address.txt` in its cache directory. So no installer removes that file
(Linux, macOS, Windows), the Linux and macOS preinstalls resolve and store it
BEFORE the seal when it is missing, and a daemon that still started without
one learns and stores it the first time a name resolves without leaking
(connected, or disconnected without lockdown). If all of that fails, the
tunnel parks after 45 s on `[API_UNREACHABLE]`, still blocking, and dials
again by itself once a token refresh gets through. Every release checks this
path in a VM before its tag (`scripts/release/check-update-while-connected.sh`,
`docs/RUNBOOK-RELEASE.md`).

The first install has no app to do this, so the download page leads Linux
visitors with a command, `curl -fsSL https://<site>/install.sh | sh`. The site
serves a bootstrap that runs `dist-assets/linux/install.sh`, which every
release renders for its channel and publishes on the update host beside the
packages. It picks the format from the package manager present (not from the
distribution's name), the package from the signed `SHA256SUMS`, checks the
list's signature (`SHA256SUMS.sshsig`, namespace
`warren-desktop-sha256sums/1`, made by `ci/sign-headless-sums.sh`) and the
package's checksum, and installs it. Tests: `ci/test-linux-install.sh`.

What that signature covers, and what it does not: it binds the packages to
the release key, so a mirror or a tampered file on the update host cannot
substitute a package. The script itself is served by that same host, so
whoever controls the host can serve a script that skips the check; the trust
in the first install is the trust in the update host's TLS, as for any direct
download from it. Any signed list verifies, an older one included, so a first
install can land on an older release; the app then updates itself forward
through the manifest, whose `metadata_version` floor refuses a rollback.

## Signing key

The update key can ship a privileged installer to every user, so it is the
**highest-privilege key in the system**. It is a **dedicated ed25519 key** that
signs software we ship and nothing else: these update
manifests, and the `SHA256SUMS` of every headless (warren-cli) release, which
the warren-cli installers refuse to install without (`ci/sign-headless-sums.sh`,
an SSH signature in the namespace `warren-cli-sha256sums/1`, so neither kind of
signature can pass for the other). Do NOT reuse the relay/admin signing key
(it is online and its lineage was burned once:
`admin/admin-signing.key.BURNED-committed-do-not-use`).

- Generate it with `cargo run -p mullvad-release -- generate-key` (prints
  "Secret key:" and "Public key:").
- The **public** key goes in `mullvad-update/warren-trusted-metadata-signing-pubkeys`
  (committed) as `ed25519_legacy <hex>`. Manifests signed by any other key fail
  verification, fail-closed.
- A channel may also pin a composite key (`mldsa87_ecdsa_p384_sha512 <hex>`, the
  beta file does). The signer then adds a signature set entry by it, derived
  from the seed in `WARREN_UPDATE_SIGNING_SEED` (the CI secret
  `WARREN_UPDATE_SIGNING_SEED_BETA` for beta); `mullvad-version-metadata
  public-key` prints the line a seed pins. `update_policy` in
  `mullvad-update/src/defaults.rs` says whether a channel's clients accept either
  signature or require the composite one (warren-core doc 119, key class S5b).
- The **secret** key is the CI secret `WARREN_UPDATE_SIGNING_KEY`, so it is
  online. Only the `sign` job of `.github/workflows/update-metadata.yml` reads
  it, in a single step, on a fresh GitHub-hosted VM attached to the
  `update-signing` environment, with no compilation and no third-party action.
  The self-hosted runners and the build jobs never hold it.
- **Rotation:** add the new pubkey on its own line (both trusted during the
  overlap), ship a release so clients pick up the new trust file, then drop the
  retired line. The warren-cli installers pin the key as well
  (`scripts/install.sh`, `windows/install-windows.ps1`): move their pins before
  the first CLI release signed by the new key, or every CLI install refuses it.

## Hosting

Manifests are served from the **Hetzner/Caddy host** (the same VPS as
`api.warrenbrowse.com`) at `https://api.warrenbrowse.com/updates/desktop/`.

This host is used **on purpose**: Caddy issues a **Let's Encrypt** cert
(chains to **ISRG Root X1**), which is exactly what the client pins
(`mullvad-update/src/defaults.rs` → `PINNED_CERTIFICATE`, with system roots
disabled). The marketing site `warrenbrowse.com` is Cloudflare Pages and serves
a Cloudflare cert; serving manifests from there would fail the TLS pin. (The
manifests are ed25519-signed, and the release job checks the signature of the
manifest it extends before carrying its history forward, so TLS is
defense-in-depth for the manifests; a failed pin still means no updates at
all. The installer download itself is not pinned: its SHA-256 in the signed
manifest is what protects it.)

- Source of truth: `warren-core/infra/docker/Caddyfile` (the `{$WARREN_API_DOMAIN}`
  vhost gains `handle_path /updates/*` → `file_server` rooted at `/srv/updates`)
  and `docker-compose.yml` (mounts host `/srv/warren-updates` →
  `/srv/updates:ro`).
- The live host's address, login and directory layout are operational detail
  and are not recorded in this public document.
- Override at runtime with the `WARREN_UPDATE_URL` / `WARREN_METADATA_URL` env
  vars (staging mirrors, local testing), in development builds only (the
  `api-override` feature): a release build ignores them.

### One-time host setup

Run on the update host, as an administrator. A dedicated unprivileged
`warren-deploy` user owns the manifest dir so CI never logs in as root.
`<stack-dir>` is the directory the host's compose stack runs from.

```sh
# 1. Dedicated deploy user + the served directory.
adduser --system --group --home /srv/warren-updates --shell /usr/sbin/nologin warren-deploy
mkdir -p /srv/warren-updates/desktop
chown -R warren-deploy:warren-deploy /srv/warren-updates

# 2. Authorize a dedicated CI deploy key (generate it offline, NOT a personal key):
#    ssh-keygen -t ed25519 -f warren-updates-deploy -C ci-updates-deploy -N ""
mkdir -p /srv/warren-updates/.ssh
echo 'ssh-ed25519 AAAA...ci-updates-deploy' > /srv/warren-updates/.ssh/authorized_keys
chown -R warren-deploy:warren-deploy /srv/warren-updates/.ssh
chmod 700 /srv/warren-updates/.ssh && chmod 600 /srv/warren-updates/.ssh/authorized_keys
#    -> the private key goes into the WARREN_UPDATES_SSH_KEY secret.

# 3. Add the Caddy route + the mount, then recreate only caddy (~seconds blip).
cd <stack-dir>
cp Caddyfile Caddyfile.bak.$(date +%s)
cp compose.prod.yml compose.prod.yml.bak.$(date +%s)
#    - add `handle_path /updates/*` to the {$WARREN_API_DOMAIN} vhost
#      (wrap the existing `reverse_proxy warren-api:8080` in `handle { }`)
#    - add `- /srv/warren-updates:/srv/updates:ro` to the caddy service volumes
docker run --rm -v <stack-dir>/Caddyfile:/etc/caddy/Caddyfile:ro caddy:2.8-alpine \
    caddy validate --config /etc/caddy/Caddyfile      # sanity-check before applying
docker compose -f compose.prod.yml up -d caddy

# 4. Verify.
curl -fsS https://api.warrenbrowse.com/healthz                       # API still up
echo '{"ok":true}' > /srv/warren-updates/desktop/test.json
curl -fsS https://api.warrenbrowse.com/updates/desktop/test.json     # -> {"ok":true}
rm /srv/warren-updates/desktop/test.json
```

Rollback if anything is off: restore the `.bak.<ts>` files and
`docker compose -f compose.prod.yml up -d caddy` again.

## CI: publishing signed manifests

The `publish-update-metadata` job of `.github/workflows/release.yml` runs after
`publish-release` (which assembles the GitHub Release from the build jobs, then
publishes it non-draft once they are all green), and calls
`.github/workflows/update-metadata.yml`. `refresh-update-metadata.yml` calls the
same workflow, once per live channel, to re-sign the latest release with a
fresh expiry. Its jobs, each holding only what it needs:

1. `generate`, no secret: builds the signer
   (`cargo build -p mullvad-update --bin mullvad-version-metadata --features sign,client`),
   downloads the installers and `SHA256SUMS` from the release, and runs
   `ci/generate-update-metadata.sh`, which picks the channel's host, artifact
   prefix and forced-update floor (`ci/update-channel-env.sh`) and calls
   `ci/build-version-metadata.py`. The generator computes size + SHA-256 of
   each installer, fetches the previously published manifest, checks its
   signature with the signer's `verify`, bumps `metadata_version`
   monotonically (anti-rollback) and keeps older releases listed. Mapping:
   macOS `.pkg` is universal (listed for both arches), Windows `.exe` is
   per-arch, Linux lists one package per format and arch (`package_format`:
   `deb`, `deb-sysvinit`, `rpm`, `pacman`).
2. `sign`, the update key only: signs each `{platform}.json` and the
   checksum list with the signer built by `generate`. The signer reads the
   key from its environment and refuses it on its command line.
3. `publish`, the deploy key only: downloads the installers again, refuses
   any whose hash differs from the signed `SHA256SUMS`, and hands them and
   the signed JSON to the host's receiver (`ci/publish-to-update-host.sh`):
   the deploy key can only `list`, `put` a ustar stream into `desktop` or
   `desktop/beta`, and `prune` the installers of other versions, and the host
   key is pinned in `ci/update-host.known_hosts`. Each channel has its own
   host, deploy key and pinned host key (`warren-updates-beta`,
   `warren-updates-prod`), and a run reads only its own channel's secrets.
4. On a release, `attach-to-release` puts the torrents and
   `SHA256SUMS.sshsig` on the GitHub release, and `swarm` asks the tracker
   whether the release is seeded without being able to fail the run.

Every run of one channel is serialised (`concurrency: update-host-<channel>`),
since each reads the served manifest before it writes the next one. The
signed JSON stays a run artifact for 30 days, for audit and manual fallback.
The whole workflow is a graceful no-op when `WARREN_UPDATE_SIGNING_KEY` is
unset.

### Required configuration

GitHub repo **secrets**
(https://github.com/WarrenBrowse/warren-app/settings/secrets/actions):

| Secret | Value |
| --- | --- |
| `WARREN_UPDATE_SIGNING_KEY` | the dedicated ed25519 secret (hex) |
| `WARREN_UPDATES_SSH_USER` | `warren-deploy` (beta) |
| `WARREN_UPDATES_SSH_HOST` | the beta update host, `ro-buc-bvcf1` since 2026-11-17 |
| `WARREN_UPDATES_SSH_KEY` | the beta CI deploy private key (`ci-updates-deploy`) |
| `WARREN_UPDATES_SSH_USER_PROD` | `warren-deploy` (production) |
| `WARREN_UPDATES_SSH_HOST_PROD` | the production update host, `de-fsn-pvch1` (49.12.220.173) since 2026-12-15 |
| `WARREN_UPDATES_SSH_KEY_PROD` | the production CI deploy private key (`ci-updates-deploy-prod`), never the beta one |

GitHub repo **variable**
(https://github.com/WarrenBrowse/warren-app/settings/variables/actions):

| Variable | Value |
| --- | --- |
| `WARREN_UPDATE_MIN_VERSION` | e.g. `1.2.0`: prod clients below this are hard-blocked. Leave unset for no forced update. |
| `WARREN_UPDATE_MIN_VERSION_BETA` | The same floor for the beta channel, in the beta version series (`1.0.0` since 2026-09-03: the 0.0.x betas have no forum-login handler). |

### Ordering gotcha

The installer URLs inside a manifest point at the update host
(`--asset-base-url`, the same base as the manifests), where the job uploads
the installers together with the signed JSON. Without that option they would
point at the GitHub Release assets, which only resolve once the release is
**non-draft**. `publish-release` still publishes the release and verifies
`isDraft` is false BEFORE `publish-update-metadata` runs: keep that ordering,
so a manifest never goes live for a release that is still a draft.

## Per-platform capability

| Platform | Detection | In-app install | Forced-update gate |
| --- | --- | --- | --- |
| macOS | yes | yes (`.pkg` via `open`) | yes (blocking screen) |
| Windows | yes | yes (`.exe /inapp`) | yes (blocking screen) |
| Linux | yes | yes (the daemon hands the package to apt, dnf, zypper or pacman) | yes (blocking screen) |
| Android | planned | planned (direct APK) / store-managed (Play) | planned |
| iOS | planned | not possible (App Store only) | planned (version-check + store redirect) |

## Bringing Android and iOS into the same flow

The **server side is reused as-is** and is **already wired**: the CI emits and
signs `android.json` and `ios.json` next to the desktop manifests (same job,
same ed25519 key, same Caddy `/updates/` host). They use the same
`Response` shape with no installer, i.e. the latest version + changelog +
`minimum_supported_version` (mobile never self-downloads an installer; the store
performs the update). What remains is **client** work, and mobile stores
constrain what is possible.

### What already exists in the Warren mobile apps

**Android** is ~90% wired (inherited from Mullvad, intact) but the data source is
stubbed:

- Model `VersionInfo(currentVersion, isSupported)`:
  `android/lib/model/.../VersionInfo.kt`.
- Notification + UI: `InAppNotification.UnsupportedVersion`, the banner
  (`lib/ui/component/.../NotificationData.kt`) with an "open store" action, and
  `VersionNotificationUseCase` (emits when `!isSupported`). Gated by
  `ENABLE_IN_APP_VERSION_NOTIFICATIONS` (currently `true`).
- Store routing already done: `ResolveAppListingUseCaseImpl` →
  `market://details?id=...` when installed from a store, else
  `https://warrenbrowse.com/download`.
- **Stub to replace:** `AppVersionInfoRepository` hardcodes `isSupported = true`
  (its own comment: "poll warren-api `/v1/version` is planned").

**iOS** checks the same signed metadata:

- `WarrenAppVersionGate.swift` fetches `ios.json` at most once a day, verifies it
  in Rust (`WarrenVersionManifestVerifier`) and caches the verdict, so the
  forced-update gate is decided at launch. No manifest, or one that fails
  verification, means no gate.
- The gate and the "update available" notice send the user to
  `WarrenAppStoreListing.url`, the download page, since Warren has no App Store
  listing yet. iOS is not shipped.

### Android wiring (the testable one)

Point `AppVersionInfoRepository` at `https://api.warrenbrowse.com/updates/desktop/android.json`
(LE-pinned host), verify the ed25519 signature against the embedded update
pubkey (`0f684b…`), and compute `isSupported = current >= minimum_supported_version`.
That immediately lights up the existing banner + store deep-link. For the
**forced** case add a non-dismissible Compose gate (mirroring the desktop
`BlockingUpdateGate`) shown when `!isSupported`, with a single "Update" action
to the store. ed25519 verification in Kotlin via Tink/BouncyCastle, or a small
shared Rust verifier over JNI.

### iOS wiring

The signed version check and the forced-update gate are in place (see above). An
App Store listing, once it exists, replaces the download page in
`WarrenAppStoreListing.url`. No in-app install (Apple policy).

### Next steps

- [x] CI emits + signs `android.json` / `ios.json` (server side).
- [x] Android client wired (commit `ee8c0e6633`): `mullvad-update` gained the
      public `is_current_version_supported` + `MetaRepositoryPlatform::Android`;
      `warren-jni` exports `fetchVersionInfo` (one fetch + ed25519-verify,
      then the min-version rule, fail-open, and the newest stable release,
      fail-closed); `AppVersionInfoRepository` calls it off the main thread; a forced-update Compose gate (`UnsupportedVersionScreen`) replaces
      the UI in `WarrenApp` when unsupported. **Not yet build-tested** (android
      cross-compile needs the NDK; Kotlin needs a gradle build).
- [ ] Build + device-test the Android wiring; confirm the gate + banner with a
      manifest whose `minimum_supported_version` is above the installed version.
- [x] iOS: signed version check and forced-update gate
      (`WarrenAppVersionGate.swift`); the App Store redirect waits for a
      Warren listing.
- [ ] Optional: a direct-APK installer entry in `android.json` for sideloaded
      Android builds (full in-app update via `PackageInstaller`).

## Operational notes

- **Anti-rollback:** `metadata_version` must increase on every publish. The
  generator derives it from the previously published manifest; never hand-edit a
  manifest to a lower counter.
- **Expiry:** manifests carry `metadata_expiry` (default 6 months). A long-lived
  client that cannot reach the host past expiry stops trusting stale metadata;
  publishing any release refreshes it.
- **Rollout:** the format supports staged rollout per release; the client's
  position is its persisted `rollout_threshold_seed`. With no seed yet, only
  fully rolled-out releases are surfaced.
- **Fail-closed:** a bad signature, an expired manifest, or a rolled-back
  counter is rejected and logged; the app keeps running on the current version.
- **Pin fragility:** the client pins ISRG Root X1. Keep the update host on
  Let's Encrypt. If the CA chain ever changes, update the pinned cert in
  `mullvad-api/le_root_cert.pem` and ship a release before the host switches.

## Troubleshooting

- *No update ever detected:* check the daemon log for "Failed to check for app
  updates"; confirm `https://api.warrenbrowse.com/updates/desktop/<platform>.json`
  is reachable and serves a valid signature, and that the running version's CPU
  arch has an installer entry.
- *TLS / pin failure:* confirm the host serves a Let's Encrypt (ISRG Root X1)
  cert: `openssl s_client -connect api.warrenbrowse.com:443 -showcerts`.
- *Update available but download 404s:* the GitHub Release is still a draft;
  publish it. CI publishes it automatically on a green build, so a draft here
  means the release run failed or the manifests were published out of band.
- *Verification fails after a key change:* the shipped client trusts the old
  pubkey; sign with the matching key, or ship the new trust file first
  (rotation overlap).
