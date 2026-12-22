# Changelog
All changes to the software that can be noticed from the users' perspective should have an entry in
this file. Except very minor things that will not affect functionality, such as log message changes
and minor GUI adjustments.

### Format

The format is based on [Keep a Changelog](http://keepachangelog.com/en/1.0.0/).

Entries should have the imperative form, just like commit messages. Start each entry with words like
add, fix, increase, force etc.. Not added, fixed, increased, forced etc.

Line wrap the file at 100 chars.                                              That is over here -> |

### Categories each change fall into

* **Added**: for new features.
* **Changed**: for changes in existing functionality.
* **Deprecated**: for soon-to-be removed features.
* **Removed**: for now removed features.
* **Fixed**: for any bug fixes.
* **Security**: in case of vulnerabilities.

## [1.1.83] - 2026-12-22
### Fixed
- [Windows, macOS, Linux] Connect in about a second when the Warren service has just started. The
  first connection could take more than fifteen seconds, or stay blocked until the next attempt.
- [Linux] Stop reconnecting a tunnel that works, about fifteen seconds after it came up. The service
  took the computer for offline while the tunnel's routes were being set.
- [Windows, macOS, Linux, Android] Stop refreshing the credentials of an account once another one is
  signed in.

## [1.1.81] - 2026-12-21
### Security
- [macOS] Keep the recovery phrase in the System Keychain, encrypted and handed only to the Warren
  service, instead of a file in the clear that any copy or backup of the disk carried as is. The
  update moves the phrase there by itself and erases the file, and the account stays signed in.

## [1.1.79] - 2026-12-21
### Changed
- [Windows] Say in the uninstaller, where it offers to delete the settings, that they hold this
  computer's copy of the account's recovery phrase, and that only a written-down phrase restores
  the account once they are gone.

### Fixed
- [Windows, macOS, Linux] Make `warren account get` say that the account has expired once its time
  has run out, and how to add time. It read "active" next to an expiry date already past.
- [macOS] Keep the account when the app is moved to the Trash, so that installing it again finds
  the same account. The uninstall that followed erased the recovery phrase stored on the Mac, and
  with it the account, unless the phrase had been written down.
- [Windows, macOS, Linux] Stop announcing "Account is out of time" for an account just created,
  which has not had any time yet. The notification came up in the middle of the setup wizard.
- [Windows, macOS, Linux] Grey out Connect and Reconnect in the tray menu once the account is out
  of time. A click there left the internet blocked by the kill switch instead of connecting.
- [Android] Resume the setup wizard at its plan step when the app is closed there and opened again.
  It went straight to the home screen, and the wizard was never offered again.

## [1.1.78] - 2026-12-20
### Changed
- [Windows, macOS, Linux, Android] No change since 1.1.77. This version brings the iOS fix below to
  the App Store.

### Fixed
- [iOS] Stop a connected tunnel as soon as the account runs out of time or a refund ends its time,
  and show that the account is out of time. The tunnel stayed up for as long as its session tokens
  lasted, up to two days.

## [1.1.77] - 2026-12-20
### Added
- [Windows, macOS, Linux, Android, iOS] Show Switzerland and Sweden on the connect screen with
  their own landscape once connected, instead of the plain with the cameras.

### Fixed
- [Windows, macOS, Linux] Keep a new account inside the onboarding wizard while it buys its first
  plan. After the purchase the app opened the wizard again at its first step and showed the
  recovery phrase a second time, as if another account were being created.
- [iOS] Go from the welcome step of the onboarding wizard straight to the subscription step after
  creating an account. The wizard showed the recovery phrase again right after it was backed up,
  as if another account were being created.
- [Windows, macOS, Linux, Android] Stop a connected tunnel as soon as the account runs out of time
  or a refund ends its time, and show that the account is out of time. The tunnel stayed up until
  its next reconnect.

## [1.1.76] - 2026-12-19
### Changed
- [Windows, macOS, Linux, Android] No change since 1.1.75. This version brings the iOS fix below to
  the App Store.

### Fixed
- [iOS] Close the voucher sheet opened from the out-of-time screen once the voucher is redeemed. It
  stayed open on its form, with no confirmation and a Cancel button that did nothing, until the app
  was restarted.

## [1.1.75] - 2026-12-19
### Added
- [Android] Add account deletion from the app: the account is deleted on the server first, then
  from the device.
- [iOS] Add a light theme for the connect screen, and a Theme setting: System, Dark or Light. System
  follows the appearance of the device, and stays dark when the device states none.
- [iOS] Show the warnings recorded against your account when a forwarded port is closed after an
  abuse report: a notification for each warning, a banner with its case reference that opens the
  page on contesting it, and the full list in the port forwarding screen with the address to write
  to. The warnings show up as soon as the matching server update is live.
- [iOS] Show an account's revocation, with the day it ends when there is one, instead of a plain
  disconnection, and stop the connection when the revocation is learned during a session.
- [iOS] Say when the server refuses a forwarded port for want of an entitlement, and ask again
  automatically instead of stopping on the first refusal.

### Changed
- [iOS] Confirm the deletion of an account with the last four characters of its wallet address, and
  call the account row the wallet address, as the desktop app does.
- [Android, iOS] Make the Google Play and App Store builds offer no purchase: they redeem vouchers,
  restore a wallet that already has time, show the remaining time, and update from their store
  listing only.
- [Android, iOS] Open the website pages from the store builds without the site's menu, install
  button and footer.

### Fixed
- [Windows, macOS, Linux, Android, iOS] Reconnect with the sealing keys the server certifies at that
  moment, so a reconnection after the server renewed its keys no longer fails.
- [iOS] Apply a change of the Force all apps setting made after the VPN started when an update is
  found.
- [iOS] Present a port entitlement with each forwarded port request, as the other platforms do, so
  the servers that require one grant the port instead of refusing it.
- [iOS] Sign the connection with the wallet shown in the app. It used a key derived from the same
  recovery phrase but different from the displayed address, so the servers did not see the
  subscription on it.
- [iOS] Show the revocation when a voucher or an App Store purchase is refused for a revoked
  account. No purchase starts, and a purchase already paid stays pending, to be credited once the
  revocation ends.
- [iOS] Say that the account already uses its maximum number of simultaneous devices when its other
  devices hold every connection it is entitled to, instead of showing a plain disconnection.
- [iOS] Disconnect and remove the VPN configuration when logging out or erasing the wallet, so the
  tunnel can neither stay up nor come back on demand for a wallet that left the device.
- [iOS] Keep port forwarding, session tokens and the account screen working on a device whose clock
  is more than a minute off: every signed request now takes the servers' clock from the first
  refusal any request meets.
- [iOS] Say that the clock of this device is off, by how many seconds and in which direction, when
  the servers refuse port forwarding for it, instead of saying that the port entitlements are used
  up.
- [iOS] Choose an entry server the network in use can reach, which on an IPv6-only network means one
  that answers on IPv6.
- [iOS] Keep the same session identity from one start of the VPN to the next, so the tunnel gets its
  address and its chosen forwarded port back after a restart.
- [iOS] Show the post-quantum protection the connection actually uses instead of the setting.
- [iOS] Start the VPN when the system starts it on demand, retry the server list at start and fall
  back to the last verified copy, and end the session when the VPN stops.
- [iOS] Report an error instead of closing when the tunnel engine or the wallet fails, and reveal
  the recovery phrase with Face ID.

### Security
- [iOS] Refuse third-party keyboards and hide the recovery phrase while the screen is recorded or
  mirrored.
- [iOS] Keep App Transport Security on, and share only the wallet seed with the VPN extension.
- [iOS] Keep the post-quantum key exchange required when the settings cannot be read.
- [Windows, macOS, Linux] Send the forum requests with a generic user agent and no language, instead
  of the app, Chrome, Electron and system versions.
- [iOS] Send the version check, the multi-hop directory and the location requests with a generic
  user agent, without the app, build or system version, the device language, cookies or cache
  validators.
- [Windows, macOS, Linux] Accept a production update only when it carries the signature of the
  production update key, which no other release channel holds.

## [1.1.73] - 2026-12-14
### Fixed
- [Windows, macOS, Linux] Draw the tray icon with smooth edges. 1.1.72 drew it with whole pixels
  only, which turned every diagonal and curve of the W into a staircase. Each size is now drawn with
  its edges smoothed for that size, the way the system draws its own icons, and the tray still gets
  the size it shows.

## [1.1.72] - 2026-12-14
### Fixed
- [Windows, macOS, Linux] Draw the tray icon sharp at every display scale. Each size from 16 to
  80 px is drawn pixel by pixel, with no half-covered pixel along its edges, and the app hands the
  tray the size it shows: on Windows at every scale from 100 to 500 %, custom ones included; on
  Linux at the icon size of the GNOME and Plasma panels. After a scale change made without signing
  out, Windows can leave its notification area half a pixel off, which blurs every icon in it, so
  the app takes its icon off the taskbar for a second once the change has settled, and Windows lays
  it out again on whole pixels.

## [1.1.71] - 2026-12-13
### Changed
- [Windows, macOS, Linux, Android] Ask for session tokens under the key of the account's bandwidth
  class, and as many of them as the account's device limit allows, so an exit applies the rate of
  the account without learning which account it serves.

## [1.1.70] - 2026-12-11
### Changed
- [Windows, macOS, Linux] Redraw the Warren W in the tray and the menu bar with an outline of even
  width that stays sharp at small sizes, one colour per connection state, both ears still visible
  once the W is filled, and a larger notification dot set apart from it.

### Fixed
- [Android, iOS] Set Burmese, Thai, Arabic and Persian on lines as tall as their script needs: the
  marks stacked above and below their letters touched the next line.

## [1.1.69] - 2026-12-10
### Fixed
- [Windows, macOS, Linux] Connect to a custom exit again. A self-hosted exit takes no Warren access
  token, and it refused every session since sessions carry one: such an exit is now shown no token,
  no route anchor and no port entitlement, and the session is signed with a key of its tunnel alone.
- [Windows, macOS, Linux] Name a custom exit, while connected to it, by the name given in its form,
  on the home screen and in the command line, instead of the country picked in the server list.
- [Windows, macOS, Linux] Ask for the beta access when the command line creates an account on a
  beta build, and add `account beta-access` to ask for it again. It pointed at buying credit, which
  the beta does not sell.
- [Windows, macOS, Linux, Android, iOS] Address the user in one register per language in the three
  apps: "je" in Dutch, "tú" in Spanish, "dumneavoastră" in Romanian, "您" in Chinese and "Sie" in
  German.
- [Linux] Reconnect within seconds after a `systemctl restart` of the service while connected. The
  restarted service kept the boot-time block, which lets nothing reach the Warren servers, until its
  first connection attempt, so its first request for access tokens failed and the tunnel waited
  about 20 seconds for the next one.
- [Android] Take the file lock when saving the record of the signed server documents the app has
  verified, as the other platforms do. Android saved it without the lock and logged a warning at
  each save.

## [1.1.68] - 2026-12-10
### Added
- Open a recovery phrase written in any of the ten BIP-39 wordlists (Chinese, Czech, French,
  Italian, Japanese, Korean, Portuguese or Spanish as well as English), as the other Warren clients
  read it. The wallet it opens is the one its text seeds; a new phrase is still drawn in English.
- Read the list of Warren servers in a version signed with a key that pairs a classical signature
  with a post-quantum one, offer first on every HTTPS connection to the Warren servers a key
  exchange built to resist quantum computers, and accept update information signed the same way
  beside its classical signature.

### Changed
- Draw the recovery phrase of a new wallet on 24 words instead of 12. A wallet created earlier keeps
  its 12-word phrase, and both lengths keep opening their wallet.
- [macOS] In include-only split tunneling, send through the tunnel the connections macOS itself
  makes to servers on the internet: SMB, NFS and AFP shares, and possibly Internet Sharing. A
  server that accepts only your own address will refuse them.
- [Windows, macOS, Linux] Say in the description of Local network sharing that devices on the
  local network are reached by their IP address: the names the router gives them do not resolve
  while connected, because DNS lookups stay in the tunnel.

### Fixed
- [Windows, macOS, Linux] Name TCP for the server in `warren status -v` and in the connection
  details when the network blocks UDP and the tunnel runs over TCP instead. Both said UDP.
- [Android, iOS] Name TCP for the server in the connection details when the network blocks UDP and
  the tunnel runs over TCP instead. It said UDP.
- [Windows, macOS, Linux] Reach the Warren server when the app starts behind its own kill switch
  with no server address stored, for example after an update on a machine where that address was
  lost: the app now carries the address and uses it there, instead of leaving the computer without
  internet until a click on Disconnect.
- [Windows, macOS, Linux] Tell an account that did not set Warren up on the computer that only the
  account that did can use it, and that signing out of Warren there frees it. The message said an
  administrator could use it too, and the app refuses an administrator account like any other.
- [Android] Say in a problem report whether Warren runs as the Always-on VPN with connections
  without VPN blocked, as the app recorded it when the tunnel last came up, and when. On Android 17
  the report said only that it could not read the system setting.

## [1.1.66] - 2026-12-06
### Changed
- [Windows, macOS, Linux] Show a 24-word recovery phrase whole on the login and recovery phrase
  screens (word grid, field and word counter), whose text no longer says 12 words. A new wallet
  still receives 12 words.

### Fixed
- Keep the tunnel address, with no packet lost, when a two-hop connection returns to its pinned
  entry in the first minute of an hour. Such a return was given another address by the server and
  rebuilt the tunnel, which cut connections for a moment.
- Recover faster from a network path that silently drops large packets, with the new release of
  the QUIC library the tunnel runs on.
- [Linux] Name the command the installed version really ships when a forwarded port is held by a
  program not started in the tunnel: `warren-include-beta` on the beta, not `warren-include`.
- [macOS] Keep the window open when typing a space in a text field. Once the window had been opened
  from the menu bar icon, the space bar clicked that icon and hid the window.
- [Linux] Stop looking up again which program holds a forwarded port on a status read that
  follows another within a second and a half. Such a read could still do the lookup, which walks
  every running program.
- [Windows, macOS, Linux] Show each notification once behind the notification dot. The update
  notice was listed again each time the window was opened.
- [Windows, macOS, Linux] Give the Warren service 20 seconds instead of 3 to send its logs into a
  problem report, and say in the report why they are missing when it could not send them.
- [Windows, macOS, Linux, Android] Leave out of the automatic and failover choices, and of the
  choice of a country or a city, a server that does not offer the post-quantum protection the
  connection requires, instead of trying it and failing.

### Security
- [Android] Always protect the tunnel with the post-quantum key exchange, and never fall back to
  the classical one, so traffic recorded today cannot be decrypted later by a quantum computer.
  Every server supports it.

## [1.1.65] - 2026-12-05
### Added
- [Linux] Port forwarding now says when its port is held by an app that cannot answer it.

### Fixed
- [Android] Leave a server that the signed server list takes out of service or marks as no longer
  answering: the app reads the list again when a connection is refused or lost and moves to another
  server. When every server of the chosen country is out of service, the connection goes through
  another country with a maintenance notice, and returns to the chosen country on its own once a
  server there is available again. A connection with no server available says so.
- [Linux, macOS] Keep the network when an update is installed while connected. The update removed
  the address of the Warren server that the new version needs to reconnect from behind its own
  kill switch, so the computer stayed without internet until Disconnect was pressed. An update now
  keeps that address, stores it first when it is missing, and the app stores it again as soon as
  it can.
- [Windows, macOS, Linux] Say that Warren cannot reach its server, and that Disconnect gives the
  internet back, when the connection has no session token and the server stays out of reach for
  45 seconds, instead of trying to connect in silence. The connection comes back by itself once
  the server answers.
- [Windows, macOS, Linux] When a multi-hop connection moves to another entry server, let the
  previous session's close reach the exit, which stops sending to it at once, and show in
  `warren status` the entry the connection uses.
- [Windows, macOS, Linux, Android] Show the subscription end date the server records after a
  voucher is redeemed, rather than the date in the redemption's answer, which could be wrong.

### Security
- [Linux] With Other apps go: Outside the VPN, a program left outside the tunnel can no longer be
  reached through a forwarded port (it could answer the sender from your real address), and a
  program started in the tunnel now answers forwarded TCP and UDP from the forwarded port.


## [1.1.63] - 2026-12-05
### Added
- [Windows, macOS, Linux] Say on the home screen, and in `warren status` and `warren doctor`, when
  the chosen location is under maintenance and the connection runs through another country.

### Fixed
- [Windows, macOS, Linux] Stop blocking the whole network when every server of the chosen country
  is taken out of service for maintenance or stops answering. The connection moves to another
  country for as long as the signed server list says so, and returns to the chosen country on its
  own once a server there is available again.
- [Windows, macOS, Linux] Leave the Connected state within about 40 seconds of the tunnel dying,
  where the app could stay Connected for close to three minutes.
- [Windows, macOS, Linux] Make `warren relay set multihop` and `warren relay set entry location`
  change the multi-hop setting the app connects with, and show that setting in `warren status` and
  `warren relay get`.
- [Windows, macOS, Linux] Keep the forwarded ports as they are when a setting is saved, instead of
  asking the server for each of them again.
- [Linux] Keep the service running when the system's stream of route changes ends, where the
  service used to stop.
- [Android] Stay disconnected when Disconnect is pressed while a reconnect is under way, instead of
  connecting again.
- [Android] Stop reporting a voucher as refused when its redemption lost its answer on the way and
  the retry finds it already used, since the lost attempt may have credited it.

### Security
- [Android] Keep the other apps' traffic and DNS queries inside the VPN while the connection is
  rebuilt after a change of location, the Reconnect button or a change of setting. For 0.6 to 3.4
  seconds each time, they left the phone outside the tunnel unless Android's "Block connections
  without VPN" was on. A reconnect and an automatic move to another server now also keep the same
  VPN interface, where swapping it let traffic out for a few milliseconds.
- [Android] Keep the apps you route through the VPN blocked when the account is banned while the
  other apps go outside the VPN and Lockdown mode is off, as every other blocking case does.
- [Android] Look up the address of the Warren servers on the phone's own network for the requests
  the app makes outside the tunnel. They used an address looked up through the tunnel, which the
  exit server of a two-hop connection could choose, and so learn the phone's own address.
- [Linux] Never send a packet carrying the tunnel's address outside the tunnel. An application
  excluded from the tunnel that answered a connection on a forwarded port sent its answer that way,
  and the answer is now dropped.
- [macOS, Linux] Take write access for other accounts off the settings directory, and keep the
  cache in the settings directory when another account of the computer keeps recreating the usual
  cache directory.
- [Windows] Create the service's directories with their final permissions, instead of under the
  permissions inherited from their parent for a moment.

## [1.1.61] - 2026-11-27
### Fixed
- [macOS] Fix the menu bar icon doing nothing when clicked after updating to 1.1.60 on macOS 27.
  A native module of the app was built in a shape macOS 27 refuses to load, and the window was
  never set up. The app now opens without that module, and the release refuses such a build.

## [1.1.60] - 2026-11-27
### Added
- [Windows, macOS, Linux] Report a problem from the lifebuoy on the home screen: describe it in a
  sentence and send. The app creates your forum account if needed, files the topic with your logs,
  and opens it in your browser already signed in. Where and how often it happens are optional,
  folded under "More details". Your reports stay listed on that screen, each with "Send new logs".

## [1.1.59] - 2026-11-18
### Added
- [Windows, macOS, Linux] Add a Licenses screen under Settings, App info: the GPL text the app ships
  with, the license of the tunnel engine, the credit to Mullvad VPN AB, and links to the source code
  of the installed version. Every desktop package now carries the GPL text.
- [Android] Add a Licenses screen with the GPL text, the license of the tunnel engine, the
  credit to Mullvad VPN AB, and the source code of the installed version.
- [Windows, macOS, Linux, Android] Ask for three words of a new recovery phrase before the new
  account is used, so a phrase that was not written down is caught while it can still be read.
- [Windows, macOS, Linux, Android] Show each server by its name on the home screen and in the
  location list. A server without a name keeps the label made from its key.
- [Windows, macOS, Linux, Android] Block the connection and say that the clock of this device
  is off when two servers refuse its time.
- [Android] Show the quantum-resistance chip while the connection is protected by the post-quantum
  key exchange.
- [Android] Advise turning on Always-on VPN and "Block connections without VPN" when either is off,
  so traffic stays blocked while Warren is updated or if it stops.
- [Windows, macOS, Linux] Link the privacy policy from the Support view, as on Android and iOS.
- [Windows, macOS, Linux] List include-only split tunneling and per-app exits among the active
  features in `warren status`.
- [Windows, macOS, Linux] Mark a public address range among the local networks shared with `warren
  lan`, and warn that traffic to it leaves outside the tunnel.
### Changed
- [Windows, macOS, Linux, Android] Redesign the home screen around a framed landscape under a
  floating toolbar, with the connection status, the controls, the feature chips and the account
  footer, in the dark and light themes. The location row shows the country's round flag and opens
  the connection details in place, the update and announcement banners are more compact, and the
  beta speed cap moves to the footer.
- [Windows, macOS, Linux, Android] Set the app's text in the Instrument Sans typeface.
- [Windows, macOS, Linux] Connect only through servers that offer the post-quantum key exchange
  while the Quantum-resistant setting is on, which is the default. With it off, the exchange is
  still used wherever a server offers it. Changing the setting reconnects.
- [Windows, macOS, Linux, Android] Open the website, the help pages and the checkout of the
  beta from the beta app, instead of those of the production release.
- [Windows, macOS, Linux, Android] Name warrenBrowse SRL as the publisher.
- Describe the subscription in the onboarding as prepaid time with an optional monthly renewal that
  can be turned off at no cost. It said there was no recurring billing.
- In French, give the recovery phrase one name in every app, keep the term kill switch in English,
  and drop the claim that the app leaves no trace.
- [Windows, macOS, Linux] Check the forum for replies every minute only while the window is on
  screen, every ten minutes while it is hidden, and not at all without a forum account or with forum
  notifications off.
- [Windows, macOS, Linux] Say when `warren unblock` turns lockdown mode off, and give the command
  that turns it back on.
- [Windows, macOS, Linux] Remove WireGuard and Mullvad from the CLI help, and hide the inherited
  custom relay command, which the Warren tunnel ignores. It still runs for existing scripts.
- [Android] Explain what the kill switch and lockdown mode block: when the connection keeps dropping
  or the account is refused, traffic goes back to the regular network unless lockdown mode is on,
  and only the Android setting "Block connections without VPN" keeps it blocked after a manual
  disconnection.
- [Android] Show blocking and connecting on the quick settings tile, and connect from it directly.
- [Linux] On NixOS, start the service before the network is online and block traffic during early
  boot by default, as the other Linux packages do.
### Removed
- [Windows, macOS, Linux] Remove the settings that changed nothing in the Warren tunnel: MTU, server
  IP override with its import, and Animate map in the app, and the `anti-censorship` command and the
  MTU, userspace and allowed IPs tunnel options in the CLI. Settings format updated to `v19`.
- Remove the "Warren bridges", "Encrypted DNS proxy" and "Domain fronting" API access methods, which
  depended on servers Warren does not run. Direct access and custom SOCKS5 and Shadowsocks proxies
  remain.
### Fixed
- Reach the content-blocking DNS resolvers at their new addresses inside the tunnel (10.66.255.x).
  With Tailscale running, their old addresses fell in Tailscale's range, and the queries could leave
  through Tailscale instead of the tunnel.
- [Windows, macOS, Linux] Show On or Off for Warren's obfuscation in the Anti-censorship row, as the
  service reports it. The row showed an inherited setting the Warren tunnel never read.
- [Windows, macOS, Linux] Stop asking for a service restart after turning multi-hop on or off, which
  applies at once, and open the multi-hop settings from the multi-hop indicator.
- [Windows, macOS, Linux] Open a new window once when the window crashes, instead of quitting the
  app and its tray icon.
- [Windows, macOS, Linux] Tell a refused account or a failed login apart from an invalid recovery
  phrase, and keep an account the service refuses on the launch view instead of the welcome screen.
- [Windows, macOS, Linux] Keep fetching the account data after the servers refused a request, so the
  account shows again once they answer.
- [Windows, macOS, Linux] Point the messages about a ban, a withdrawal or a forum refusal to the
  public help page.
- [Windows, macOS, Linux] Delete the problem report collected for a forum attach link when a newer
  link replaces it or when it expires unanswered.
- [Windows, macOS, Linux] Never report the VPN as connected while its routes are not in place.
- [Windows, macOS, Linux] Stop the service in a bounded time even when the tunnel does not finish
  disconnecting, instead of waiting for the system to kill it.
- [Windows, macOS, Linux] Run `warren unblock --deep` from the command on the PATH, which did not
  find its helper.
- [Linux] Start the app routing launchers of the installed edition, so opening an app outside or
  inside the VPN works in the beta too, and report a launcher that cannot start instead of
  announcing a launch.
- [Linux] Declare libdbus as a dependency of the .deb package, and point `warren-problem-report` at
  the binary the packages ship.
- [Linux] Keep the wallet when the .rpm package is removed and the AppArmor profile across an
  upgrade, and abort an upgrade of the sysvinit and headless packages whose service cannot be
  secured, as the systemd package does.
- [Linux] Refuse the systemd packages before unpacking on a system that does not run systemd, and
  name the package that fits.
- [Linux] Give the beta and the production release separate split tunneling groups, so they do not
  interfere when both are installed.
- [macOS] Keep split tunneling tracking apps on macOS 27.3.
- [macOS] Keep DNS working through a burst of queries: the service may open more files, and every
  forwarded query is bounded in time.
- [macOS] Accept only a program or an .app bundle when an app is added to app routing.
- [macOS] Abort an upgrade whose previous service stays loaded, and recognise this edition's
  installer when the app is replaced.
- [Windows] Wait for the service when it is busy at startup, instead of failing the check that the
  app talks to the real service.
- [Windows] Make the installer act only on the update files, program and firewall rules of its own
  edition, so installing the beta leaves the production release alone, and the reverse.
- [Windows] Fix memory errors in the exchange between the service and the split tunneling driver.
- [Android] Stop closing when Android starts the VPN without the app, for example through Always-on
  VPN.
- [Android] Bring the VPN back when Android restarts its service after the app's process died.
- [Android] Open the Language screen on Android 12 and older, where it closed the app.
- [Android] Attach a problem report to the forum on Android 9 and older, where collecting it closed
  the app, and report a link that no app can open instead of closing.
- [Android] Stop reporting a cancelled connection, refresh, logout or wallet read as a failure.
- [Android] Keep the VPN notification in step with the connection, and keep the app responsive by
  moving the notification, the reconnection and the revocation check off the main thread.
- [Android] Report the VPN as unmetered, so apps follow whether the network underneath is metered
  instead of treating every connection as metered.
- [Android] Tell a recovery phrase that could not be saved apart from an invalid one.
- [Android] Count the days left in the expiry banner with the plural forms of each language.
- [Android] Mark screen and section titles as headings for TalkBack, and let the home controls grow
  with the font size.
- [Android] Type in the location search without the whole list redrawing at each key.
### Security
- [Windows, macOS, Linux] Move to Electron 45.3.3 and its security fixes.
- [Windows, macOS, Linux, Android] Erase this device's recovery phrase on a disconnection from
  another device only when the account signed it. Otherwise the phrase stays on the device and the
  app says so.
- [Windows, macOS, Linux, Android] Bind each connection setup to the time it is made, so it
  cannot be used again later.
- [Windows, macOS, Linux] Use a server's post-quantum key only when the server's signature
  covers it.
- [Windows, macOS, Linux] Keep the window out of screen captures while the recovery phrase is shown,
  and wipe a copied phrase from the clipboard even after its screen closes.
- [Windows, macOS, Linux] Read the recovery phrase in the CLI without echo or from standard input,
  never as an argument, and print a phrase only to a terminal unless asked.
- [Android] Hide the recovery words until they are revealed, type the phrase on a keyboard that does
  not learn it, and wipe a copied phrase when the app comes back after its minute ran out.
- [Windows, macOS, Linux] Keep the internet blocked when the service crashes or its firewall rules
  are dropped: the block is lifted only by an explicit reset. On macOS the rules are applied again
  when the system loses them.
- [Windows, Linux] Reach DNS servers outside the local network only through the tunnel, and block
  private addresses inside the tunnel apart from the server's own range.
- [Windows, macOS, Linux] Keep the block when an update fails under lockdown mode, and keep the
  update guard across a reboot on Linux and Windows.
- [Windows, macOS, Linux, Android] Remember the newest version seen across restarts, so an older
  update is refused.
- [Windows, macOS, Linux] Check updates against the signing key of their own channel, download
  installers over HTTPS with TLS 1.2 or later only, and delete installers left by an earlier run.
- [Windows, macOS, Linux] Keep the service to its own users: its control socket sits in a private
  directory and the app connects only to one served by the system or by the same user, other
  accounts no longer see the forwarded ports or the API address, the logs and state files are
  readable by administrators only, and each connection to the service is bounded.
- [Windows, macOS, Linux] Make the service's HTTPS connections trust only the Let's Encrypt roots,
  follow no redirect and use no proxy, stop storing the API access method and its proxy credentials
  in the cache, and run system tools by their full path.
- [Linux] Confine the service and the early-boot blocker with the systemd restrictions their work
  allows.
- [Windows] Restrict the logs, crash dumps and secrets directory to administrators and SYSTEM, and
  refuse a directory reached through a junction.
- [Windows] Build the programs with Control Flow Guard and the installer with NSIS 3.12, and lock
  the unpacked universal installer until it runs.
- [macOS] Start the service only from the signed program the app ships, and run the previous setup
  tool from a copy only the system can change during an upgrade.
- [Windows, macOS, Linux] Restrict the window to the app's own page: a strict content security
  policy, messages accepted only from that page, Linux apps launched with the command of their own
  desktop entry, and the GUI settings written readable by the user alone.
- [Windows, macOS, Linux] Remove wallet addresses and key-sized values from problem reports,
  including the one a forum attach link collects.
- [Windows, macOS, Linux] Keep the address the tunnel receives out of the logs.
- [Android] Log engine errors by their kind only, and keep links and the apps or sites they name out
  of the log.
- [Android] Stop letting a computer connected over USB debugging profile the released app.

## [1.1.57] - 2026-11-09
### Changed
- [Windows, macOS, Linux, Android] Redraw the plain landscape shown while the VPN is disconnected,
  and the burrow in the foreground of the connect screen.

## [1.1.56] - 2026-11-03
### Fixed
- [Windows, macOS, Linux] Show the forwarded port as soon as the app opens when the VPN got it
  first, as it does when the computer starts. The port stayed hidden until it next changed, usually
  at a change of country, although it was open.
- [Windows] Give the forwarded port back to the server when changing country. The release never
  reached the server, which kept the port for about thirty seconds, and the next country refused it
  during that time.

## [1.1.55] - 2026-10-29
### Added
- [Windows, macOS, Linux, Android] See the devices signed in to your account under Account, Devices,
  rename one, and disconnect one from another. A disconnected device is signed out and needs the
  recovery phrase to sign in again.
- [Windows, macOS, Linux, Android] Open the device list from the blocking message when the account
  has too many connections or this device has no session credentials.
### Fixed
- [Windows, macOS, Linux, Android] Connect even when another device of the account still runs a
  Warren version older than 1.1.36. That device took the session credentials of each hour first and
  left the up-to-date devices blocked. The device list now shows it, with the advice to update it.
- [Windows, macOS, Linux, Android] Name the cause when the internet is blocked because this device
  has no session credentials, instead of a generic message.

## [1.1.54] - 2026-10-25
### Fixed
- [Windows, macOS, Linux] Announce the forwarded port, and write it into the linked torrent client,
  when the app opens after the VPN already got it, as it does when the computer starts. Both used
  to wait for the next change of port, usually a change of country.
- [Windows, macOS, Linux] Give the forwarded port back to the server when changing country, so the
  next country grants the same port at the first request instead of refusing it first, and coming
  back to the previous country gets it back at once.
- [Windows, macOS, Linux, Android] Ask again at once when a server refuses a port entitlement,
  instead of two seconds later.

## [1.1.53] - 2026-10-22
### Fixed
- [Windows, macOS, Linux, Android] Connect as soon as the network comes back when the app starts
  without one, instead of waiting for the next attempt about 15 seconds later.
### Security
- Take the certificate validation fixes that stop trusting intermediate certificates whose trust
  was withdrawn (rustls-webpki 0.103.16, webpki-roots 1.0.10).

## [1.1.52] - 2026-10-21
### Fixed
- [Windows, macOS, Linux, Android] Get the chosen forwarded port back as soon as the VPN connects
  after a restart of the computer or of the app, or after an update. The app introduced itself to
  the servers as a new client at each start, and the port stayed reserved to its previous session
  for several minutes.
- [Windows, macOS, Linux] Say that the clock of this device is off when the servers refuse the
  session tokens for it, instead of trying to connect without end.

## [1.1.51] - 2026-10-14
### Security
- Take the TLS library fix for a handshake downgrade: a server answer could make the key exchange
  fall back from the post-quantum hybrid to a classical one (rustls 0.23.46).

## [1.1.50] - 2026-10-14
### Added
- [Windows, macOS, Linux] Withdraw a cryptocurrency purchase within 14 days from the Account
  screen: the app keeps the purchases it redeemed, sends a declaration signed by your wallet, and
  shows its reference, date and refund amount.
- [Windows, macOS, Linux] Show the renewal notice 30 days before each renewal, with the amount and
  the best tariff, and keep it as a dated PDF in the Account screen. A price increase is announced
  a month ahead and is never charged without that notice.

### Changed
- Always connect with anonymous tokens: the exit server never learns which account is connected.
  A device that holds no token for the current period waits for new tokens instead of connecting
  with the wallet signature.
- [iOS] Deleting the account first unlinks the forum pseudonym from the wallet.
- Update the QUIC library to its latest release, with its security fixes.
- Remove the words "anonymous" and "untraceable" from the app where they overstated the service.

## [1.1.48] - 2026-10-13
### Fixed
- [Windows, macOS, Linux, Android] Fix port forwarding refused for several minutes after a fresh
  install or a start without network: a failed request for port entitlements is now retried
  within seconds instead of ten minutes.

## [1.1.47] - 2026-10-07
### Added
- [Windows] Add "Never without the VPN" to the route of an app in App routing: the app has no
  Internet whenever the VPN does not carry it, while disconnected and with Warren VPN closed or
  stopped included. Locked apps show a padlock, and the main screen says how many wait for the VPN.
- [Android] Add "Never without the VPN" to the route of an app. While Warren is the VPN app of the
  device, the locked apps have no Internet without the VPN, from boot, and every other app keeps
  its connection.
- [Linux] Add "Open never without the VPN" to the route of an app: the app opened this way has no
  Internet while the VPN is off, until it is closed.
- [Windows, macOS, Linux, Android] Show a landscape of France and one of Romania on the connect
  screen when the exit is in that country, and redraw the default plain landscape.

### Fixed
- [Windows] Fix the firewall reset run by the uninstaller and by the recovery tool, which removed
  the rules and then crashed, so the uninstaller recorded it as failed.

## [1.1.46] - 2026-09-30
### Fixed
- [Windows, macOS, Linux] Keep port forwarding, session tokens and the account screen working on a
  computer whose clock is more than a minute off: every signed request now takes the servers' clock
  from the first refusal, and the problem report says how far off the clock is.
- [Android] Keep port forwarding, session tokens and the account screen working on a device
  whose clock is more than a minute off: every signed request now takes the servers' clock from the
  first refusal any request meets.
- [Windows, macOS, Linux] Say that the clock of this computer is off, by how many seconds and in
  which direction, when the servers refuse port forwarding for it, instead of saying that the port
  entitlements are used up.
- [Android] Say that the clock of this device is off, by how many seconds and in which direction,
  when the servers refuse port forwarding for it, instead of saying that the port entitlements are
  used up.
- [Android] Connect on an IPv6-only mobile network through an entry server that answers on IPv6.
  The app took the first entry server of the list whatever the location chosen, and that server
  answers on IPv4 only, so the connection could never come up there.
- [Windows, macOS, Linux] Choose an entry server the network in use can reach, which on an
  IPv6-only network means one that answers on IPv6.
- [Android] Say that no entry server can be reached on this network when that is why the internet
  is blocked, with a notification title of its own. The message no longer claims that the entry
  servers answer on IPv4 only, and it now suggests another entry country or location.
- [Android] Keep the name of the entry server out of the problem report, where the system log
  lines of the secure connection showed it. The report now says which address types the entry
  servers offer, which ones the network carries, and how the last connection attempt failed.
- [Android, Windows, macOS, Linux] Open the download page of the beta website from the update
  notice of a beta build, and the production one only from a production build.
- [Windows, macOS, Linux, Android] Say in App routing that the network in use reaches no entry
  server when that is why an app's route cannot run.

## [1.1.45] - 2026-09-30
### Fixed
- [Linux] Keep a Tailscale network reachable while the VPN is connected, as on macOS. Tailnet
  traffic went into the VPN tunnel and was blocked there; Tailscale's own interface now carries it,
  including when Tailscale starts after the VPN, and other networks stay blocked.
- [Windows] Stop blocking the traffic of a Tailscale network on the Tailscale adapter while the VPN
  is connected. Tailscale's own connection to its relays still counts as traffic outside the VPN.

## [1.1.44] - 2026-09-29
### Added
- [Windows, macOS, Linux, Android] Add a light theme, and a Theme setting in User interface
  settings: System, Dark or Light. System follows the light or dark setting of the device, and stays
  dark when the device states none.

### Changed
- [Windows, macOS, Linux, Android] Redraw the connect screen. The connection card, the BETA banner
  and the feature labels are opaque instead of letting the scenery show through, the status reads in
  salmon while you are visible and in green once connected, Connect is dark green and Disconnect
  brick red, and the BETA banner always holds on one line.

## [1.1.43] - 2026-09-29
### Fixed
- [macOS] Keep a Tailscale network reachable while the VPN is connected. Every packet to a
  Tailscale device was blocked. Tailscale's own interface now gets through, including when
  Tailscale starts after the VPN; other networks stay blocked.

## [1.1.42] - 2026-09-29
### Fixed
- [Windows, macOS, Linux, Android] Make the connections an app opened before the VPN connected
  fail at once, so the app opens them again through the VPN. They hung without an error until the
  app gave up, so right after connecting the pages and calls already open stopped loading, as if
  there were no internet.

## [1.1.41] - 2026-09-29
### Changed
- [Windows, macOS, Linux, Android] Replace the three tabs of App routing with one list of rules:
  pick an app, then send it through the VPN, through the VPN from another country, or outside the
  VPN. A switch above the list sets what the other apps do, through the VPN or outside it (the
  former VPN only for). Nothing needs turning on: a route is in force as soon as an app uses it, and
  stops with its last app.
- [Windows, macOS, Linux] Show the Warren W in the tray and the menu bar instead of the lock. It
  fills as the VPN connects, and the notification dot sits between its ears.
- [Windows, macOS, Linux] Fold the network list of Local network sharing behind one row that says
  how many networks are shared, and the IP version options behind one row that shows the current
  choice.
- [Windows] Ship version 1.3.0.0 of the split tunneling driver.

### Fixed
- [Linux] Keep the traffic blocked when the daemon restarts, and when it stops with lockdown mode
  on. The block was lifted as the daemon exited, so `systemctl restart warren-daemon` let the
  traffic out unprotected and left the VPN disconnected. The blocker that runs at boot before the
  daemon now hands its block over the same way.
- [macOS] Keep the traffic blocked when the daemon stops with lockdown mode on, as on Linux.
- [macOS] Leave a Warren VPN installed beside Warren VPN Beta in place when the Beta app is
  deleted, and lift the block the deleted app left. The Mac stayed offline and the other install
  was removed with it.
- [Windows, macOS, Linux, Android] Connect about four seconds sooner after the app starts when
  another device of the same wallet, on an older version, already took the current connection
  tokens. The first connection waited for tokens the server had given to that device.
- [Android] Bring the VPN back after an app update when always-on VPN is off. The update stopped the
  VPN and it stayed down.
- [Windows] Block Hyper-V virtual machines and WSL while the VPN disconnects or reconnects. Their
  traffic could leave outside the VPN for that moment.
- [Windows] Give the DNS cache flush 10 seconds before giving up, so it no longer fails on a busy
  computer.

### Security
- [Windows, macOS, Linux] Stop resuming TLS sessions in the connections to the Warren servers, so a
  server cannot link one connection of the app to the next.
- [Windows] Refuse a connection to the daemon whose named pipe no administrator owns. The result of
  that check was ignored, so a program without privileges could pose as the daemon.
- [macOS] Run nothing from the app bundle in the uninstall the daemon starts as root when the app is
  deleted.
- [Linux] Make `warren-exclude` and `warren-include`, which run with elevated rights, ignore the
  cgroup paths set in the environment and refuse a path outside a cgroup filesystem.

## [1.1.40] - 2026-09-28
### Fixed
- [Windows, macOS, Linux] Keep blocking a revoked device when the app starts with auto-connect on
  or restores the tunnel after an unclean shutdown, as it does when the device is revoked while
  connected. It disconnected instead and let the traffic out unprotected. A block for a revoked
  device or a revoked access now shows as ACCESS REVOKED in the app and in `warren status`, with
  how to lift it.
- [Windows, macOS, Linux] Say in the app when a logout is refused because the VPN did not
  disconnect in time, and offer to try again. The app showed nothing and the account stayed logged
  in.

## [1.1.39] - 2026-09-28
### Fixed
- [Android] Disconnect when logging out. The tunnel stayed up after the wallet was erased and kept
  carrying traffic while the app showed the login screen. When the VPN does not come down within
  15 seconds, the wallet is kept and the app asks to try again.
- [Windows, macOS, Linux] Refuse to connect while no account is logged in, and say so in the CLI.
  After `warren account logout` the app could still connect with the recovery phrase it keeps.
  Logging out now also disconnects first and signs out only once the tunnel is down. When the
  tunnel does not come down in time, the account stays logged in and the CLI reports an error.
- [Windows, macOS, Linux] Close the connections to the server when disconnecting. They stayed open
  up to 15 seconds after the app showed Disconnected.
- [Windows, macOS, Linux] Refuse to connect while access to the account is revoked or the device is
  revoked, and say why in the app and the CLI, with the day the revocation ends. While access was
  revoked, a connect blocked all traffic until the user disconnected. Connecting works again as soon
  as the revocation ends.
- [Windows, macOS, Linux] Stop asking the servers for connection tokens, port entitlements, the
  account standing and campaign codes while no account is logged in. After `warren account logout`,
  which keeps the recovery phrase, these requests went on in the background. They resume at the next
  login.
- [Windows, macOS, Linux] Say in `warren account get` that the device is logged out and the recovery
  phrase kept, after a logout that keeps the phrase. It said there was no identity on the device.
- [Windows, macOS, Linux] Show the real connection state at once when a connect is refused, instead
  of showing the connection in progress for three seconds.
- [Windows, macOS, Linux, Android] Start a new estimate of the connection's speed when the device
  moves to another network, instead of reusing the one measured on the previous network.

## [1.1.38] - 2026-09-28
### Added
- [Android] Add Country per app to App routing, as on desktop: each app you choose goes to the
  Internet through an exit in its own country or city, while every other app keeps the main
  connection. Choose a country from the chip on an app's row; the row shows whether its connection
  is up and the address the app appears from. Countries change without reconnecting the VPN. As
  many run at once as the server admits, a country past that waits for a free route, and an app
  whose country cannot be reached is blocked rather than sent another way. The connect screen
  shows how many apps are in other countries. Needs Android 10 or newer.
- [Android] Ask before a country makes its app the only one in the VPN. While VPN only for is on
  and none of its apps is on the device, every app uses the VPN, and giving one app a country would
  take every other app out of it: App routing now says so and waits for your answer.

### Changed
- [Windows, macOS, Linux] Translate the network list of Local network sharing in all 23 languages.
- [Android] Name App routing in the privacy notice, in every language, where it still spoke of
  split tunneling.

### Fixed
- [Windows, macOS, Linux, Android] Say that the account already uses its maximum number of
  simultaneous devices when the server refuses another one, instead of calling the subscription
  expired.
- [Windows, macOS, Linux, Android] Say that the account already uses its maximum number of
  simultaneous devices when its other devices hold every connection it is entitled to, instead of
  calling the subscription expired. On a server not updated yet, the app says it when it knows the
  subscription is still active.
- [Windows, macOS, Linux, Android] Reset the open connections of an app whose country changes
  while connected, or whose country is set or removed, so it reconnects through its new route at
  once. Its connections used to hang: a browser kept waiting, name resolution included, until it
  was restarted.
- [Android] Keep every app's traffic moving while Country per app finds out which app opened a
  new connection. That lookup asks the system once per connection and used to hold the whole
  tunnel meanwhile, which a burst of new connections turned into pauses of up to a second.
- [Linux] Reach the local network while connected with Local network sharing on: the router,
  printers and other devices, and the networks added to its list that the computer reaches
  directly or by a static route, over IPv4 and IPv6. The firewall let that traffic through, but the
  routes sent it into the VPN, where nothing answered. Turning sharing off or editing the list
  applies without reconnecting, and the VPN's own addresses stay in the VPN whatever is shared.
- [Windows, macOS, Linux] Give the apps sent to another country their route from the first
  connection after a fresh install. The first token refresh failed while the VPN was connecting,
  so those apps stayed blocked until the next reconnect.
- [Windows, macOS, Linux] Route an app given a city while the connection uses two hops, as
  Android does. The city picks the exit only, and the connection may enter anywhere the main one
  can; the app used to stay blocked unless an entry server sat in that same city.
- [Android] Ask before turning on Country per app makes the apps with a country the only ones in
  the VPN. While VPN only for is on and none of its apps is on the device, every app uses the VPN,
  and turning on Country per app over saved countries narrowed it to those apps without a word.
- [Android] Give the apps sent to another country their route within a second or two of the first
  connection. The first token refresh could not reach the server while the VPN was connecting, so
  those apps waited up to a minute, and past two of them, until the next reconnect.
- [Android] Keep the VPN connected when the server moves the connection to another address inside
  the tunnel. The app dropped the connection and reconnected; a forwarded port is now asked for
  again on the new address.

## [1.1.37] - 2026-09-27
### Added
- [macOS, Linux] Choose the networks Local network sharing lets through, in its settings row as for
  custom DNS servers, or with `warren lan networks add`, `remove` and `reset`. The list starts with
  the usual private ranges. A network wider than a /8 in IPv4 or a /7 in IPv6, or one that would
  reach IPv4 around the VPN, is refused.

### Changed
- [Windows, macOS, Linux] Give every row of the location list the same layout, Recents and custom
  lists included: the round flag, the name, the load of a single exit, and a quiet button at the
  end, also opened by a right click, that adds the place to a list or takes it out, or starts a new
  list already holding it. The selected place shows as a coloured name and a ring around its flag,
  with no check mark pushing the name aside. A list with nothing in it is no longer shown.
- [Android] Give every row of the location picker the same shape, recents and custom lists included:
  the round flag, the name over its country, the load of a single exit, and a quiet menu button,
  also opened by a long press, that adds the location to a list or removes it at once, or starts a
  new list holding it. The selected location shows as a green name and a green ring around its flag.
  A list with nothing in it no longer shows in the picker.

### Fixed
- [macOS] Keep the Unpin app from taskbar switch in the interface settings while it is on, so an
  app unpinned by a development build can be pinned back.
- [Windows, macOS, Linux, Android] Keep a large upload flowing when the connection is saturated and
  lighter traffic runs beside it. The app sent some of its packets so far behind the others that
  the server discarded them as replays.

## [1.1.36] - 2026-09-27
### Added
- [Windows, macOS, Linux] Replace Split tunneling with App routing, in three tabs. Bypass VPN keeps
  the apps you choose outside the VPN, as before. Country per app sends each app you choose to the
  Internet through an exit in its own country or city, while every other app keeps the main
  connection. There is no set number of countries or cities: as many run at once as the server
  admits (routes spend no session token where the server offers it, and two run at once where it
  does not), a country past that waits for a free route, and an app whose country cannot be reached
  is blocked rather than sent another way. VPN only for puts only the apps you choose in the VPN and
  leaves the rest of the system on your normal connection. Bypass VPN and VPN only for replace each
  other; Country per app works with either. `warren app-routing` does the same from a terminal.
- [Windows] Offer VPN only for.
- [Linux] Offer VPN only for, for apps opened through `warren-include`, on systems with cgroup v2
  and nftables. A country per app works for apps whose program can be named, and the app list says
  why when one cannot take a country (a Flatpak or Snap app, or a script).
- [macOS] Make Bypass VPN and VPN only for available to an app signed with a Developer ID, on
  macOS 13 or later, once Full Disk Access is granted. The beta app is not signed that way, so both
  stay unavailable in it, and the App routing view says so. Country per app needs neither the
  signature nor Full Disk Access.
- [Android] Add VPN only for next to Bypass VPN: only the apps you choose use the VPN, and they stay
  blocked while the VPN is down. When none of the apps you chose is installed, every app uses the
  VPN until you choose one.
- [Android] Show the warnings recorded against your account when a forwarded port is closed after
  an abuse report: a notification for each warning, a banner with its case reference that opens
  the page on contesting it, and the full list in the port forwarding screen with the address to
  write to. The warnings show up as soon as the matching server update is live.
- [Android] Show an account's revocation, with the day it ends when there is one, as soon
  as the app learns of it, instead of trying exit after exit. The connection stops and does not
  retry until the revocation ends.
- [Android] Say why the server refused a forwarded port, no entitlement left or refused, and ask
  again automatically, instead of stopping on a generic failure.
- [Windows, macOS, Linux] Lay the app out right to left in Arabic and Persian: text, lists,
  switches, dialogs and navigation read from the right, and addresses keep their left-to-right
  order.
- [Windows, macOS, Linux] Offer Arabic, Persian and Ukrainian in the language list. They were only
  reachable through the system language.
- [Android] Show each exit's load in one line of small text on the connection card and in the
  location list: a ring, the percentage once the exit is busy enough to show it, the number of
  people on it and, in the location list, its download rate. The location list leads each location
  with its country's flag, and a country with a single exit is one row you select directly.

### Changed
- [Windows, macOS, Linux] Show each exit's load in one line of small text: a ring, the percentage
  once the exit is busy enough to show it, the number of people on it and, in the location list,
  its download rate. The location list shows each country's flag, opens a country only when it
  holds several exits, and hides its empty sections; custom lists are created from its menu. The
  Warren network view and the live panel of the connection details are gone, and the expanded
  connection card now scrolls instead of growing past the top of the window.
- Call the ban of an account a revocation, and each abuse report recorded against a forwarded
  port a warning, the words the published terms use.
- [Windows, macOS, Linux] Save the settings in format version 17, which holds app routing. The apps
  you excluded from the VPN move to Bypass VPN.
- [Windows, macOS, Linux] Translate every string of the app that was still in English, in all 23
  languages.
- [Android] Name the split tunneling screen App routing in every language, as on desktop.

### Fixed
- [Windows] Fix Bypass VPN in the beta app, which refused to turn on with "The sublayer does not
  exist".
- Keep forwarded ports working after the app restarts, updates or the computer reboots. Every
  device derives its port entitlements from the wallet, so a restart gets the same entitlements
  back instead of none for up to two days, and a rule the server refuses moves to a free
  entitlement.
- Share the anonymous session tokens between the devices of one wallet. Every device derives the
  same tokens from the wallet, so a second device connects on them instead of falling back to a
  login that identifies the wallet to the exit, and a reconnect no longer uses up a token.
- [Windows, macOS, Linux] Keep a purchased voucher that a revoked account could not redeem, say
  why, and do not ask the server again and again. The voucher stays valid for after the
  revocation. Other refusals that say nothing about the voucher (too many attempts) no longer
  discard it either.
- [Windows, macOS, Linux] Charge no automatic renewal while the account is revoked, and say so
  on the account view.
- [Android] Keep a purchased voucher that a revoked account could not redeem, show the
  revocation with the day it ends when known, and stop asking the server again. A server error no
  longer discards a purchased voucher.
- [Windows, macOS, Linux] Keep a purchased voucher that a revocation refused across restarts of
  the app and of the service, sealed by the system keychain, and redeem it by itself once the
  revocation ends, including when it simply runs out. It is erased only once redeemed or refused
  for good (unknown, used or expired). Without a keychain (Linux with no keyring) it is kept for
  the session only, never written in the clear.
- [Windows, macOS, Linux] Keep the text of a server refusal out of the service's error messages
  and logs.
- [Android] Keep a purchased voucher that a revocation refused across restarts of the app, sealed
  by a key of the Android Keystore, and redeem it by itself once the revocation ends or when the
  app starts again. It is erased only once redeemed or refused for good.
- [Windows, macOS, Linux] Show the real number of days, months and apps in Persian. Every duration
  read "1 day".

## [1.1.35] - 2026-09-25
### Added
- [Linux] Install updates from the app, as on Windows and macOS. The app downloads the new
  version, checks it against the signed update manifest, hands it to the package manager of the
  distribution (apt, dnf, zypper or pacman) and restarts on the new version. `warren upgrade`
  does the same from a terminal.
- [Windows, macOS, Linux] See how busy the Warren network is: a load ring and the number of people on
  each exit in the location list and on the connection card, and a new Warren network view with
  live totals. An exit's live figures appear once 20 people share it, so no one's traffic can be
  singled out. The figures show up as soon as the matching server update is live.
- [Windows, macOS, Linux] Show the warnings recorded against your account when a forwarded port
  is closed after an abuse report: a notification for each warning, a banner with its case
  reference and a link to contest it, and the full list in the port forwarding view. After a
  warning on its port, the torrent client stops following port changes until you apply a port
  again. `warren account standing` prints the warnings, and `warren port-forward status` lists
  them under the ports. The warnings show up as soon as the matching server update is live.
- [Windows, macOS, Linux] Show a suspended account's suspension without trying to connect first,
  with the day it ends when there is one.
- [Windows, macOS, Linux] Say why the server refused a forwarded port, no entitlement left or
  refused, and ask again automatically, instead of a generic failure.

### Fixed
- [Linux] Restart the app when an update is installed on Arch Linux and its derivatives, and on a
  system without the `which` command (minimal Fedora and openSUSE installs). The update left the
  previous version running until the next reboot.

## [1.1.34] - 2026-09-24
### Fixed
- [macOS] Fix updating the app from version 1.1.32, which stopped with "The installation failed".
  The installer asked the running app to prepare for the update from an account the app no longer
  accepts commands from, and stopped when it refused.

## [1.1.33] - 2026-09-24
### Fixed
- [macOS] Fix the VPN showing Connected with no internet on some Macs, in a loop of reconnects.
  On a Mac with another VPN or network tool installed, the connection to the server can stop
  leaving the computer as soon as the VPN takes over the traffic. The app checks for this right
  after connecting and switches to a route that works, but its check counted replies the server
  repeats on its own as proof that the connection worked, so it never switched.
- [Windows, macOS, Linux] Stop reconnecting about 18 seconds after connecting on a quiet network.
  The app took packets the exit refuses by design, and never answers, for traffic left without a
  reply: the packets the system sends on its own, or the last packets of connections opened before
  the VPN. With nothing else sent, it concluded the connection was dead and reconnected.
- [Windows, macOS, Linux] Mark fewer paths of a new connection as failing in `warren status -v`,
  `warren doctor` and the "Degraded bond" indicator, and keep traffic on them. Right after
  connecting, the exit can lose a test reply on its way back, and one lost reply was enough to mark
  the path the test went out on as failing. A path is now marked only when two test rounds in a row
  find it failing.

## [1.1.32] - 2026-09-24
### Added
- Ask for the voucher code when `warren account redeem` is run without one, or read it from
  standard input, so a script can pipe it in. A code typed on the command line is visible to every
  account on the computer while the command runs; the command still accepts one there, and says so.
- Warn after a forum sign-in when the link you opened was made for a sign-in on another device. The
  forum answers such a link with a code to type elsewhere, which is what a sign-in someone else
  started and sent you looks like: the app now says that whoever sent the link is trying to sign in
  as you, and not to give them the code.

### Changed
- Finish a forum sign-in with a one-time code. The browser that opened the sign-in now has to
  present a 6-digit code before the forum lets it in. When you approve on the same device, the app
  opens that browser to finish on its own; after a QR code or a sign-in code typed under Settings,
  the app shows the code to type on the other device. A link sent to you by someone else no longer
  signs them in.
- [Windows, macOS, Linux] Let only the account that set Warren up on this computer, and
  administrators, connect, disconnect, change settings or use the wallet. Other accounts on the same
  computer can still see whether the VPN is on. The desktop app says when Warren belongs to another
  account, and asks again every minute.
- [macOS] Install the command-line version under `/opt/warren` rather than `/usr/local`, which
  Homebrew hands to the account that installed it on Intel Macs. The installer refuses a folder
  that another account can change, and moves an existing installation.

### Fixed
- [Windows, macOS, Linux] Reconnect on its own once the location you picked has an exit again after
  maintenance. When the exit list the app last fetched had none there, the connection stayed blocked
  until you clicked; the app now fetches the list again and retries every minute.
- [Android] Move the connection to another exit as soon as the exit in use announces maintenance,
  and to another entry server when the entry of a multihop connection refuses new connections,
  instead of retrying the same server until it comes back.
- [Android] Say so when the connection kept dropping and the app stopped retrying and let your
  traffic through your regular network, outside the VPN, and name Lockdown mode as the way to keep
  it blocked instead. The app used to show a generic "network traffic might be leaking" message.
- [Windows, macOS, Linux] Move the connection off every exit that announces maintenance while you
  are on it. After a first move to another exit, maintenance on that exit left the connection in
  place until the exit closed it.
- [Windows, macOS, Linux] Apply a location or multihop change made while an entry server was
  refusing new connections. The connection could stay on its previous servers until it next
  reconnected.
- [Windows, macOS, Linux, Android] Keep the connection on an exit that announces maintenance when
  the location you picked has no other exit. The app used to drop it and retry that exit, which
  refused until it restarted: about two minutes without internet.
- [Windows, macOS, Linux] Move to another exit without a gap when the exit in use announces
  maintenance. The firewall blocked the new server, so the move only happened once the old exit
  closed the connection.
- [Windows, macOS, Linux] Fix connections that lost packets or stalled after connecting on a quiet
  network. When the computer sent nothing in its first seconds, some of the parallel paths a
  connection spreads its traffic over stopped delivering without any error: pings were lost and
  some new connections timed out, for up to half an hour.
- [Windows, macOS, Linux] Count a path of the connection as delivering only once a test packet got
  through it, in `warren status -v`, `warren doctor` and the "Degraded bond" indicator. They
  counted every path that received data, and a path that delivers nothing still receives the
  exit's acknowledgements.

### Security
- [macOS, Linux] Keep the settings file readable by administrators only, and create problem reports
  readable by their owner only.
- Harden the desktop app: it can no longer be started as a plain script interpreter, ignores
  debugging and Node options on its command line, loads its code from its own archive only, and on
  macOS and Windows refuses to start when that archive was modified.
- Update the desktop app to Electron 39.8.10, and its gRPC and XML components, past published
  advisories.
- [Windows, macOS, Android] Keep the forum sign-in code out of screenshots and screen sharing while
  it is on screen.
- Open no forum sign-in page that belongs to another sign-in than the one you approved.
- [Windows, macOS, Linux] Start the system tools the connection relies on from their fixed system
  location, never from the search path of whoever started the app.
- [Linux] Run a program outside the tunnel only for the account that owns Warren or an
  administrator.
- [Linux] Let only the account that owns Warren, and administrators, take down the VPN connection
  shown in the desktop network menu. Taking it down used to remove the tunnel's address.
- [Android] Connect the VPN only on a request from the app itself. Another app could send the same
  request and have the VPN connect.
- [Windows] Have the command line talk only to a management pipe served by an administrator, and
  drop a management connection that stays silent for thirty seconds.
- [macOS] Never run the previous version's setup tool as administrator during an update unless only
  administrators could have changed it.
- [Windows] Keep the update guard, which runs as administrator during an update, in a folder no
  other account can change.
- Sign the checksum list of every command-line release with the Warren release key. The install
  scripts refuse a download it does not vouch for, and the archives record every file as owned by
  the administrator account.
- [Windows, macOS, Linux] Keep the tunnel's inner address out of the app's logs.
- Collect a plan bought from the app with a secret the app keeps to itself and sends only in the
  request that collects the voucher, so a purchase link seen by someone else no longer gives them
  the voucher. While the purchase waits, the secret is sealed with the system keychain in a file of
  its own, and it is erased once the voucher is collected or after a day. On Linux without a
  keyring it stays in memory, so the purchase is collected only while the app runs. A purchase
  started from an earlier version and still waiting for payment is no longer collected
  automatically.
- [Windows, macOS, Linux] When the tunnel is rebuilt, ask for its previous inner address back only
  from the exit that assigned it.
- [Windows, macOS, Linux] Answer a server that refuses the connection by moving a multihop
  connection to another entry server for the same exit, and by retrying a single-server connection
  on its own server. Anyone on the network path can forge such a refusal, and acting on it for the
  exit let them walk the connection, one refusal at a time, onto an exit of their choosing. The
  exit still changes as soon as it announces maintenance itself, inside the encrypted connection.

## [1.1.31] - 2026-09-21
### Added
- Connect on a network that gives your device no IPv4 address. Four of the six exits now answer on
  IPv6 as well, the app picks the address family your network can actually reach before it dials,
  and it opens both of them in the firewall. A mobile network handing out IPv6 only used to leave
  the app dialling an address it could never reach, with the kill switch holding your traffic.
- Give the port forwarding command machine-readable output, so a script can drive a torrent
  client such as qBittorrent without reading the text meant for a human.
  `warren port-forward get --json` and `warren port-forward status --json` print one JSON object
  per line, `status --wait` blocks until the public port is granted and reports the outcome
  through its exit code, and `status --watch --exec` runs a command of your choice every time the
  granted public port changes.
- Copy the granted public port from the port forwarding screen. A copy button sits next to each
  open port and puts the port number alone on the clipboard, ready to paste into a torrent
  client's incoming port field.
- Tell you when a forwarded public port opens, moves or closes, with a system notification that
  names the new port and opens the port forwarding screen. A renewal that keeps the same port
  says nothing. The notification can be turned off from the port forwarding screen.
- Publish the granted public ports to a file a script can watch, one port per line, written next
  to the app settings as `forwarded_port` (`~/.config/Warren VPN/` on Linux,
  `~/Library/Application Support/Warren VPN/` on macOS, `%LOCALAPPDATA%\Warren VPN\` on
  Windows). The file empties while the tunnel is down, and is rewritten in place so a watcher
  keeps following it.
- Enter the forwarded public port into your torrent client, and keep it there. Pick qBittorrent,
  Transmission or Deluge on the port forwarding screen, give it the address of its web interface
  and its credentials, and the app writes the granted port into the client over that client's own
  API, every time the exit moves the port. It also turns the client's own port randomisation and
  UPnP off, which would otherwise take it straight back off the granted port. "Test connection"
  reports what the client answered and "Apply now" writes the current port without waiting. The
  password is kept in the operating system keychain, never in the settings file.
- Link the port forwarding screen to the website guide explaining how to set up a torrent client
  with a forwarded port.

### Fixed
- Tell you why your traffic is blocked when your network cannot reach Warren at all. The app used
  to wait silently for a network it could use, so a phone with working internet sat behind the kill
  switch with nothing on screen explaining it. It now names the missing address family and says the
  two ways out: disconnect, or move to another network.
- Stop a connection attempt from stalling for twenty seconds on a network that lets the tunnel start
  and then cuts it. The app asked the server for its address and waited for an answer that never
  came, spending the whole attempt on that single wait, so it never reached the point where it
  switches to TCP. It now gives up on a silent answer after six seconds, and sends the next attempt
  over TCP on port 443 straight away.
- Keep one more of the previous log files on Android. Reopening the app twice after a failed
  connection used to erase the record a bug report is read for.
- Stop the Android connect card from going back to green after the system took the VPN away. When
  another app claimed the VPN slot while a connection was still being dialled, the tunnel was torn
  down correctly but a status update already on its way put "Connected" back on the screen, over a
  session that no longer existed.
- Show the release notes of the installed version in the language the app runs in. The "What's new"
  screen read a single file, written in English, so an app running in French or Romanian announced
  its own changes in English. The notes offered along with an update were already translated.


## [1.1.30] - 2026-09-12
### Fixed
- Stop the tunnel piling seconds of queue on a slow upload link. The send buffer already shrank
  itself toward what the connection can actually carry, but it was never allowed below a floor
  sized for a fast line, so on an uplink around 1 Mbit/s the floor was the buffer and held about
  nine seconds of traffic. A connection now gets a floor sized for a home link, which removes the
  delay without changing anything on a faster one.


## [1.1.29] - 2026-09-09
### Added
- Attach the app's logs to a forum bug report on Android, from the same forum link the desktop app
  already handles. A consent prompt names the topic being reported, shows the exact redacted
  report on request, and sends only on approval. A session code from that page, typed where a
  forum sign-in code goes, opens the same prompt instead of reading as an expired sign-in.
### Fixed
- Show the app's own icon in the GNOME dock and window switcher on a Wayland session (Ubuntu 26.04).
  The Linux app never named its desktop entry to the compositor, so GNOME could not pair the window
  with the installed launcher entry and painted the generic icon.
- Let the app fall back to its TLS-over-TCP carrier while the tunnel is up. On a network that
  blocks or kills UDP, the app is meant to carry the tunnel over TCP instead, and on macOS the
  kill switch allowed only UDP to the relay, so the fallback could never be dialled and the app
  reconnected in a loop. It now reaches the same relay on the same port over either protocol.
- Reconnect at once when the macOS carrier bind is found black-holed right after connecting, instead
  of leaving the dead tunnel up for 30 seconds. The first connect on a network the app has not seen
  binds the carrier socket to the physical interface and checks within two seconds that packets
  come back; when none do, the check now ends the session immediately, and the reconnect that
  follows uses the host-route escape it already recorded. Until now the same finding waited on two
  15-second backstops, with the whole machine cut off from the internet in the meantime.


## [1.1.28] - 2026-09-07
### Changed
- Reach for the TLS-over-TCP carrier first on a network that lets the tunnel start and then kills
  it. Some networks pass the handshake and drop the session twenty seconds later, and the app kept
  racing UDP again on every attempt, so it reconnected in a loop and never carried traffic. After
  two such sessions in a row it now dials the carrier first for the next fifteen minutes, and
  returns to UDP as soon as a session survives.
### Fixed
- Activate the beta access the moment an account is created, instead of only at the end of the
  setup wizard. A first run that ended before that step left every screen saying the account had
  run out of time, on an account that had simply never been registered.
- Keep the app window on screen during the first run. It hid as soon as the focus moved elsewhere,
  taking the recovery phrase and the activation step away before they could be read.
- Stop warning that a beta account has run out of time when it was never activated. The message
  read as a dead account and sent first-run users to uninstall the app.


## [1.1.27] - 2026-09-05
### Added
- Publish every installer as a BitTorrent download as well. The download page now carries a
  .torrent file and a magnet link beside each file, permanently seeded and announced on
  tracker.opentrackr.org, so Warren stays reachable when the download server is blocked.


## [1.1.26] - 2026-09-04
### Changed
- Give the beta app its own tray colours, orchid while disconnected and azure while connected, so a
  computer running both the beta and the production app never shows two identical icons in its menu
  bar or its system tray.
### Fixed
- [Windows] Fix the tray icon vanishing in a remote desktop session that reduces the colour depth.
  The reduced-colour copies inside the monochrome icon files were empty.


## [1.1.20] - 2026-08-25
### Fixed
- [macOS] Fix name resolution lost on every disconnect when a stopped VPN app (Tailscale) leaves
  its DNS entry behind. The daemon restored that entry as the original DNS and its dead resolver
  outranked the network's own. A DNS entry whose service publishes no address is now removed,
  never restored.


## [1.1.17] - 2026-08-16
### Changed
- [macOS] Try another entry server when a connection carries nothing and the computer has been
  cleared of causing it. When traffic stops reaching the tunnel, two things can explain it: the
  computer is not sending, or that particular server cannot be reached from the network in use. The
  app only ever tried the first, retrying the same server forever. It now checks whether its own
  packets actually leave the computer, and when they do it asks for a different entry server instead
  of repeating an attempt that cannot succeed.
### Fixed
- [macOS] Record what a failed connection actually measured. When the app reports that traffic
  cannot leave the computer, the report it attaches now states how much it sent, how much came back,
  how many connections were in use, and whether the system would route the tunnel's own traffic out
  of the network interface or back into the tunnel. Without those, support could not tell a computer
  that stops sending from a network that stops carrying, and neither could the person reporting it.

## [1.1.16] - 2026-08-15
### Fixed
- [macOS] Stop leaving a computer with no name resolution after a disconnect. When another VPN was
  running, the app could record that VPN's private resolver address as the computer's original DNS
  setting, then restore it on disconnect. That address dies with the program that owned it, and the
  setting it was written into is permanent user configuration that no network change or reboot ever
  rewrites, so the computer was left pointing at nothing until someone reconfigured DNS by hand. The
  app now recognises such an address as a VPN's own override, never records it as an original, and
  clears any stale one it finds, whichever program left it.
- [macOS] Stop cutting a working connection a second and a half after it comes up. The app checks
  that traffic can leave the computer through the network interface it picked, and that check
  counted packets which the other end can never answer, so it declared healthy connections dead. It
  then swapped a route and rebuilt a socket underneath the running tunnel to repair them, and that
  swap is what killed the traffic: connected, carrying nothing, reconnecting every 15 seconds. The
  check now counts only what can be answered and looks at every connection of the tunnel, it never
  touches a running tunnel, and a computer that really does need the fallback route gets it prepared
  before the tunnel starts, where it works.
- Stop offering the new-account setup wizard to a user who just restored an existing account from
  their recovery phrase. That account already carries its wallet and its subscription, so the wizard
  has nothing to set up. Applies to the desktop app and to iOS.
- Stop bringing the setup wizard back once it has been finished or skipped. A couple of minutes
  after the window is hidden the app returns to its starting view, and that starting view stayed the
  wizard, so it reappeared every time the window was reopened.


## [1.1.14] - 2026-08-14
### Fixed
- [macOS] Install the app on a computer that never had it. Since 1.1.6 the installer refused every
  first installation with only "an error occurred while running the package scripts": a step that
  protects an update was looking for the previous version of the app, and stopped the installation
  when it could not find one. Updating an existing installation was never affected.
- [macOS] Restore internet access when the connection cannot leave the computer through the network
  interface the app picked. The app used to remember that a fallback route had been put in place
  without ever checking that it worked, and kept that verdict for a week, so a computer whose
  fallback was also dead stayed "Connected" while reaching nothing and reconnecting every 15
  seconds.
- Stop dropping a healthy connection that is still carrying traffic. The check that watches for a
  dead server counted its failures over a few seconds without looking at the data still arriving,
  so a saturated internet connection was enough to tear down a working tunnel and kill every
  request in flight.
- Say what actually went wrong when sending logs to the support forum fails. Every failure showed
  the same "try again" message, including the ones that retrying cannot fix.


## [1.1.11] - 2026-08-09
### Added
- Add the `warren-beta` command on Windows too. macOS and Linux already install the command line
  under the environment's own name, and Windows only knew plain `warren`, so no single command name
  worked on every system. `warren` keeps working on Windows.

### Fixed
- Give the version check that precedes every update a time limit, so the update screen can no
  longer sit on "Starting download..." at 0% forever. A check whose connection stalled never
  answered, and the download it gates, every update request and the background poll all waited on
  it until the app was restarted. The check now gives up after at most a minute and the update
  continues from the last known release information.
- Acknowledge a pause of the update download in the update screen even when the download itself has
  not started yet. Pausing at 0% cancelled the download without telling the screen, which kept
  showing "Starting download..." until the app was restarted.


## [1.1.10] - 2026-08-09
### Fixed
- Remove at startup any Warren firewall rules left on the machine by a product environment that is
  no longer installed. The Windows 1.1.9 build was produced with the wrong internal firewall
  identifiers, so the blocking rules its predecessor left in place during the update were invisible
  to it and the computer stayed cut off from the internet, even with the VPN off, until a manual
  repair. Machines updating from 1.1.9 heal themselves the first time the new version starts.
- Verify the firewall component of every Windows build byte for byte before release, so a build
  carrying another environment's firewall identifiers can never be published again.


## [1.1.9] - 2026-08-08
### Added
- Offer a way into the community forum from the app header before you have a forum account. The
  slot that later holds the activity bell now shows a lifebuoy that opens the forum. Once you sign
  in there, it becomes the bell. Turning forum notifications off removes both.
- Publish Warren VPN for 64-bit ARM Linux. The `.deb`, `.rpm` and Arch packages now come in an
  arm64 build alongside the x86_64 one, so a Raspberry Pi 4 or 5, an ARM laptop or an ARM cloud
  instance installs the app directly instead of having nothing to download.
- Publish the headless daemon and `warren` command line for 64-bit ARM Linux too, so the server
  install script works on an ARM machine.
- Say so when a forum sign-in request comes from a QR code: the browser being signed in is on
  another device, and the prompt tells you to approve only if you started that sign-in yourself.

### Changed
- Start an update from a version list fetched at that moment instead of the last poll's. The app
  only re-checks every six hours, so a release published in between was invisible: the update
  screen could offer, download and install a version the channel had already superseded.

### Fixed
- Never hang on "Starting installer...". When a release came out between the download and the
  installer launch, the app dropped the verified installer without telling anyone and the update
  screen waited forever; it now restarts the upgrade towards the newer version on its own. A
  failed installer launch now says so instead of saying nothing.
- Answer a version check that fails (offline, unreachable update host) with the last known
  versions instead of leaving the update screen waiting until the next successful check.
- Show "Download complete!" and the other download progress texts in your language. They were
  built before the translations were loaded and stayed English whatever the chosen language.
- Serve the French and Romanian release notes of 1.1.6 through 1.1.8, which were shown in English:
  the translated changelogs had silently stopped at 1.1.4. A release now refuses to publish notes
  that are not translated into every shipped language, and already-published English-only entries
  are repaired at the next publish.
- Attach the app's logs to a forum bug report again when the report is large. The app refused to
  sign any report over 1 MiB compressed while every other limit in the chain allowed 12, so a
  report fattened by a few days of logs failed with a generic "try again" error.


## [1.1.8] - 2026-08-08
### Added
- Mark every forum notification as read, from a button at the top of the forum panel. It marks them
  read on the forum too, so its own counter follows.

### Changed
- Close the forum panel and return to the main view when you open a notification, instead of
  leaving the list behind the browser.
- Leave badge awards out of the forum panel and out of its count. They were the most common
  notification and the only one nobody sends you.
- Update the forum count the moment you act on it, instead of when the app next checks. Opening the
  panel, opening a notification, or marking everything read now moves the bell and the dot at once.
- Check for new forum activity every minute instead of every five, so something read elsewhere
  stops showing here sooner.

### Fixed
- Count unread forum notifications exactly as the forum does, including dropping the ones whose
  topic has since been deleted.


## [1.1.7] - 2026-08-08
### Added
- Tell you when something new happens to you on the community forum, with a desktop notification
  and the same dot the app already puts on its icon in the system bar for an update. Both go out
  on their own once you have read the forum, wherever you read it.
- Add a "Forum notifications" setting, under user interface settings, to turn those off. It is on
  by default and appears only once you have a forum account.

### Changed
- Redraw the forum activity panel. Every notification is now its own card, with an icon telling a
  reply from a like at a glance, the topic and an extract of what was written, and how long ago it
  happened. Long text no longer runs off the side of the window.

### Fixed
- Show the same number of unread forum notifications as the forum itself. The app counted every
  notification you had not opened individually, while the forum stops counting them once you have
  looked at your list, so the app could claim three were waiting when there were none.
- Open a forum notification straight at the post. Clicking one used to run the whole sign-in
  handshake through the identity broker first, even when the browser was already signed in.
- Stop showing how long ago a forum notification arrived as a negative duration. In French it read
  "-2 h" for two hours ago.
- Say what actually happened for every kind of forum notification. Reactions, new topics in a
  category you follow and group message summaries all read "New forum activity" before.
- Translate the app into every language it ships. The forum panel, its notifications, the terms of
  use link and the port forwarding warnings were shown in English whatever the chosen language.


## [1.1.6] - 2026-08-08
### Added
- Show a forum activity bell in the app, with a panel listing what happened to you on the
  community forum. The count comes from a document identical for every client, so the server is
  never asked anything about your account to draw the badge.

### Fixed
- Open the app window again. 1.1.5 shipped an interface that crashed while loading, so the window
  stayed blank and clicking the icon did nothing. That build was withdrawn.
- Stop the tunnel reconnecting when the network stalls for a few seconds. A brief stall (a Wi-Fi
  roam, a saturated uplink, a weak signal) was enough for the app to decide the server had stopped
  forwarding and rebuild the tunnel, which dropped every request in flight. The app now checks
  whether anything at all is still reaching the server before blaming it. A server that really has
  stopped forwarding is still detected as fast as before.
- Do not leave the computer without internet after an app update. The update seals the network
  while the app is replaced, which is deliberate, but nothing used to undo that seal if the update
  failed halfway. A guard now frees the machine on its own, and the app no longer waits half a
  minute on a name lookup its own protection was blocking.
- Reconnect on your own after an update instead of staying blocked until you click.

## [1.1.5] - 2026-08-08 [WITHDRAWN]
This build was published and withdrawn the same day: its interface could not open. Everything it
contained ships in 1.1.6.

## [1.1.4] - 2026-08-08
### Fixed
- [macOS] Install on Intel Macs. The macOS package was built for Apple Silicon only while being
  published as universal, so Installer refused it on every Intel Mac with "Warren VPN Beta cannot
  be installed on this computer", whatever the macOS version.


## [1.1.2] - 2026-08-05
### Fixed
- [macOS] Reach the Warren API again while the tunnel is up. Since 1.1.0 the app could not check
  for updates, refresh your account or renew its access tokens once connected, and showed an
  active subscription as inactive.

## [1.1.1] - 2026-08-05
### Changed
- Refine the connect screen artwork: a new Bula pose, off-centre framing and a retuned ground
  line.

## [1.1.0] - 2026-08-05
### Added
- Show the release notes of an available update in the language the app runs in, when the release
  was published with a translation for it. English remains the fallback.

### Fixed
- [macOS] Stop websites stalling for the first minutes after connecting or switching server. The
  tunnel carries no IPv6 unless you enable it, but the Mac kept a working global IPv6 address, so
  it tried IPv6 first for every dual-stack site and only the firewall stopped it, late and
  unreliably. IPv6 is now declared unreachable while the tunnel carries none, so those sites go
  straight over IPv4.
- Render the release notes of an available update as formatted text. Headings, bullets and
  emphasis were shown as raw Markdown, and entries wrapped over several lines were broken into
  separate bullets.

## [1.0.0] - 2026-08-05
First public beta release. Free during the open beta.
### Added
- Tunnel all traffic through a QUIC transport indistinguishable from HTTP/3, with a TLS-over-TCP
  fallback carrier raced against UDP so the tunnel comes up even where UDP is blocked.
- Identify with a wallet recovery phrase instead of an account: no email, no password, nothing to
  leak. The phrase never leaves the device and every API request is signed.
- Hold traffic with a fail-closed kill switch whenever the tunnel is not up, on all platforms.
- Block ads, trackers, adult, gambling, malware and social domains per category, resolved on the
  exit with no query log.
- Route through two hops with a blind relay (HPKE-sealed setup), sealed post-quantum
  (X-Wing / ML-KEM-768) when the exit advertises a key.
- Offer DAITA traffic shaping and NAT-PMP port forwarding.
- Split tunneling: exclude chosen apps from the VPN on desktop and Android.
- Show the tunnel in the GNOME and KDE network indicators on Linux, and ship sysvinit and NixOS
  packages beside the .deb, .rpm and .pacman ones.
- Adapt to hostile last miles: FQ-CoDel queueing, BDP-sized buffers, TCP MSS clamping to the live
  path budget, and a Reduced MTU indicator when the path measures below the default packet size.

### Fixed
#### Windows
- Load the split tunnel driver reliably at boot: wait up to two minutes instead of eight seconds,
  and recover a driver stuck in a pending start.

### Security
#### Linux
- Plug a hole in the custom DNS firewall rules: only packets from established flows are accepted
  back from LAN resolvers.


## [Mullvad upstream history]
Entries below this line are inherited from the Mullvad VPN project, the upstream this fork
is based on. They are preserved verbatim for historical traceability of legacy code paths
that Warren still inherits (and that future rebases will continue to surface). New Warren
entries always go above the `## [Mullvad upstream history]` marker.

### Added
- Add port setting for LWO obfuscation.
- Add list of recent server selections in the select location view.
- GotaTun is now used as the userspace WireGuard implementation on all desktop platforms.
  It replaces wireguard-go.

### Changed
- Optimize LWO performance when using GotaTun. This gives a 1.5 to 3 times speedup in our
  benchmarks.
- Change [default retry connection attempts](docs/relay-selector.md). LWO is now the third default
  constraint. The relative order among the following constraints is preserved.

#### Linux
- GotaTun is now used as the userspace WireGuard implementation. It replaces wireguard-go.
- Switch memory allocator to jemalloc to reduce fragmentation.
- `mullvad-early-boot-blocking.service` now waits for local file system to be mounted
  (`After=local-fs.target`). This was assumed before, but not required (and is still not required).
- `mullvad-daemon` now installs the same shutdown handler for `SIGHUP` as `SIGINT` and `SIGTERM`.

#### macOS
- Restart the GUI after an update if it was running.
- `mullvad-daemon` now installs the same shutdown handler for `SIGHUP` as `SIGINT` and `SIGTERM`.

### Fixed
- Fix duplicate "Connected"/"Disconnected" desktop notifications caused by the daemon sending
  multiple consecutive tunnel state events for the same state.
- Fix GUI appearing stuck in "Disconnecting" state when daemon transitions directly from error to
  disconnected.
- Fix QUIC obfuscation not always being used if relays only had IPv6 addresses for QUIC.
- Fix a bug with Shadowsocks-based API access methods where some ciphers were configurable by
  Mullvad VPN clients while not being supported by the system service.
- Fix IPv6 addresses not being allowed as endpoints for Socks5 and Shadowsocks API access methods.

#### Linux
- Fix 'mullvad split-tunnel clear' getting stuck.

#### Windows
- Fix potential access violation during cleanup on ARM64.

### Security
- Remove ability for renderer process to execute arbitrary binaries. This is a defence-in-depth
  measure to ensure that the renderer process does not have any capabilities beyond that of a
  regular user of the app. Affects platforms with the in-app updates feature, i.e. macOS and
  Windows. Fixes `GHSA-h72f-j6r4-c3jc`


## [2026.2-beta1] - 2026-04-14
### Added
#### Linux
- Make it possible to build for RISC-V from source.
- Add `--daemon-only` build option for deb and rpm packages for CLI usage.

### Changed
- Location setting no longer defaults to Sweden, instead it uses your current location if it
  has available relays, and falls back to Sweden otherwise.
- `mullvad-daemon` now defaults to `ERROR` log level when `-v` is not specified.
  `mullvad-daemon -vv` is used in system services to maintain previous `DEBUG` log level.
- Update GotaTun from version `0.2.0` to `0.5.1`. This improves compliance with the
  WireGuard spec by adding handshake jitter and implementing padding to multiples of 16 bytes,
  fixes a minor vulnerability when generating peer indices, and fixes another when registering
  incoming decoy packets for DAITA.
- Disable SNI for Mullvad API traffic. This prevents DPI based on domain name when obfuscation is
  disabled.
- Redact other users' home paths in logs.

#### macOS
- GotaTun is now used as the WireGuard implementation. It replaces wireguard-go.

### Fixed
#### Windows
- Fix regression in 2026.1 that could cause split tunneling to become unavailable.

### Security
#### macOS
- Mitigate multiple local privilege escalation attacks from admin user to root in the `preinstall`
  and `postinstall` scripts.


## [2026.1] - 2026-03-13
This release is identical to 2026.1-beta2.


## [2026.1-beta2] - 2026-03-11
### Fixed
#### macOS
- Revert "Allow incoming connections to the `mullvad-daemon` service when Application Firewall is
  enabled." due to routing issues.


## [2026.1-beta1] - 2026-02-23
### Changed
- Change `WireGuard port` to no longer affect the port used for LWO.
- Change `Mullvad Bridges` access method to randomly pick any Mullvad-owned bridge.
  Previously the access method was constrained to the five bridges closest to the exit relay.
- Changed CLI command `mullvad obfuscation` to `mullvad anti-censorship`
- The tunnel setup will not error out if sending ICMP is prohibited by the operating system.

#### Linux
- Change "Go back" keyboard shortcut from `Esc` to `Alt + Left Arrow` or `Alt + [`.
- Use Wayland by default on Linux if available, otherwise fall back to X11.

#### macOS
- Change "Go back" keyboard shortcut from `Esc` to `Cmd + Left Arrow` or `Cmd + [`.

#### Windows
- Change "Go back" keyboard shortcut from `Esc` to `Alt + Left Arrow` or `Alt + [`.
- Make Mullvad service run in case the
  [split tunnel driver](https://github.com/mullvad/win-split-tunnel) fails to load.

### Fixed
- Fix "Time left" label in main view not updating when time passes.

#### Windows
- Update split tunnel driver to 1.2.5.0. This fixes audit issue `MLLVD-CR-24-102`,
  and a BSOD when the driver was improperly unloaded.
- Detect and kill processes preventing updates.

#### macOS
- Ignore utun interfaces when figuring out default routes. This prevents split tunneling from
  failing when running some other software.
- Allow incoming connections to the `mullvad-daemon` service when Application Firewall is
  enabled. This may unblock DNS requests to the local DNS resolver running in the daemon process.

### Security
#### Windows
- Warn user before clearing firewall rules during failed downgrades. This fix only applies to
  downgrades to this version and future versions.


## [2025.14] - 2025-12-09
This release is identical to 2025.14-beta3.


## [2025.14-beta3] - 2025-12-01
### Fixed
- Fix a regression introduced in 2025.14-beta1 where the WireGuard port selection was not respected.


## [2025.14-beta2] - 2025-11-26
### Added
- Add port 443 to list of valid UDP2TCP ports.

### Fixed
- Fix issues where the in-app updates view is not in sync with the daemon after system is suspended
  or daemon is restarted.


## [2025.14-beta1] - 2025-11-11
### Changed
- Change `mullvad reconnect` to print an error message and exit with a non-zero exit code if issued
  in the disconnected state.
- Move settings in `WireGuard settings` view into the `VPN settings` view.
  - Rename `Enable IpV6` setting to `In-tunnel IPv6`.
  - Rename `IP version` setting to `Device IP version`.
  - Merge `Obfuscation` settings and `WireGuard port` setting into new `Anti-censorship` view.

### Removed
- Remove OpenVPN support from the app.
  - See blog post for more info: https://mullvad.net/en/blog/removing-openvpn-15th-january-2026
- Remove "Automatic" as a setting for the "Quantum-resistant tunnel" option.


## [2025.13] - 2025-11-06
This release is identical to 2025.13-beta2.


## [2025.13-beta2] - 2025-10-28
### Fixed
- Fix bug introduced in 2025.13-beta1 with translations sometimes not being formatted
  correctly.


## [2025.13-beta1] - 2025-10-20
### Added
- Add settings reset command to the CLI ('mullvad reset-settings').
- Make feature indicators in connection panel navigate to the relevant setting when clicked.
- Add Lightweight WireGuard Obfuscation method (LWO). This is a cheap obfuscation method that
  prevents packets from being identified as standard WireGuard packets.
- Add possibility to manage devices from account view.

### Changed
- Add validation for API access methods to only allow unique names. Access methods with
  duplicated names will be renamed.
- Change how externally triggered navigation is handled in the UI. This could potentially reduce
  issues where users get stuck in the out-of-time view.
- Update Electron from 36.5.0 to 37.6.0.
- Run version check hourly and when interacting with the app instead of once per day.
- Add support for gradual rollouts of new app releases


### Fixed
#### macOS
- Fix high CPU usage on macOS 26 by updating Electron. This affected the app when it was visible.

#### Linux
- Install AppArmor profile on all Linux distributions that support AppArmor abi 4.0.


## [2025.12] - 2025-10-20
This release is identical to 2025.12-beta1.


## [2025.12-beta1] - 2025-10-13
### Fixed
#### Windows
- Mitigate BSOD caused by split tunnel driver during boot.


## [2025.11] - 2025-10-13
This release is for Windows only. This release reverts all functionality to how the app worked in
version 2025.9 to fix a BSOD (boot loop) bug. Only a few users experienced the issue, but we deemed
it critical enough to revert everything until we have a better understanding of the problem.


## [2025.10] - 2025-10-08
This release is identical to 2025.10-beta2.


## [2025.10-beta2] - 2025-10-01
### Fixed
- QUIC obfuscation only using one in-address when connecting. It will now randomly select one of
  the available in-addresses for each connection attempt.
- `quinn_udp` crate flooding `mullvad-daemon.log` with warnings.


## [2025.10-beta1] - 2025-09-16
### Added
- Add helpful warnings when clearing account history. This helps users not lose their account
  numbers.

#### Windows
- Add additional logging for tunnel devices and split tunneling to problem reports.
- Log WFP sessions when transaction lock timeout occurs.

### Changed
- Move placement of login button from inside the account number input to under account number.

#### Windows
- Implement UDP GSO for QUIC on client socket. This improves download speeds slightly.

### Security
#### Windows
- Block traffic to exit node from non-Mullvad processes. This fixes a leak where traffic could be
  encrypted once, but leave the entry node unencrypted, if and only if the destination were the exit
  node. E.g., this might occur if a browser tries to open a TCP connection to the exit node IP.

### Fixed
- Fix version being labeled unsupported unexpectedly. So far, this only an issue when using
  development builds.

#### macOS
- Fix apps attempting to use IPv6 with in-tunnel IPv6 disabled.
- Re-add missing loopback alias if removed. This fixes some issues with DNS resolution.


## [2025.9] - 2025-09-08
This release is identical to 2025.9-beta1.


## [2025.9-beta1] - 2025-08-25
### Added
- Add QUIC obfuscation (WireGuard only). It will be used automatically when connecting fails with
  other methods.

### Fixed
#### macOS
- Add support for parsing eslogger output version 10. This fixes split tunneling on macOS 26.
- Avoid interpreting negative numbers from eslogger as PIDs.


## [2025.8] - 2025-08-14
This release is identical to 2025.8-beta3.


## [2025.8-beta3] - 2025-08-11
### Fixed
#### Windows
- Fix issue with installer running in compatibility mode during update.


## [2025.8-beta2] - 2025-08-04
No changes since 2025.8-beta1. This update is done in preparation for upcoming features.


## [2025.8-beta1] - 2025-07-15
### Added
- Add in-app updates to Windows and macOS. This new feature lets you download, verify, and install
  new versions from within the app.

#### Linux
- Make it possible to run the app with cgroups v1 fully disabled. Note that split tunneling is
  currently unavailable when this is the case.

### Windows
- Add a button to start the Mullvad VPN system service if it's unavailable at launch

### Changed
#### macOS
- Use a local DNS resolver on the 127.0.0.0/8 network, regardless of macOS version.

#### Windows
- Make firewall rules applied while upgrading the app not persist on reboot, unless "Lockdown mode"
  or "Auto-connect along with "Launch app on start-up" is enabled. This serves as a safety fallback
  if the update fails and the user is left with blocking firewall rules and no app.

### Fixed
#### macOS
- Add grace period when best default route goes away to reduce frequency of random reconnects.

### Security
- Prevent unprivileged users from impersonating the gRPC server. This was relatively harmless
  previously but is required due to in-app updates.

#### Windows
- Enable control flow integrity checks (CFG) for some C++ code. This excludes `wintun`,
  `wireguard-nt`, and OpenVPN. This addresses `MLLVD-CR-24-101` to the extent that we found
  it valuable.


## [2025.7] - 2025-06-23
This release is identical to 2025.7-beta1.


## [2025.7-beta1] - 2025-06-04
### Added
- Add notification that shows when the user is connected to WireGuard with a port that is not
supported.

#### Linux
- The deb package repositores now have static codenames on top of the existing distro version
  specific codenames. The stable repository always has the "stable" codename,
  and the beta repository has the "beta" codename.

### Changed
- Replace Classic McEliece with HQC as one of the post-quantum safe key exchange
  mechanisms used for the quantum-resistant tunnels. The main benefits here are that HQC
  uses a lot less CPU to compute the keypair, and the public key sent to the server
  is drastically smaller.

### Fixed
- Automatically connect when IP version becomes available.

#### Linux
- Fix syntax error in Apparmor profile.
- Fix issue where settings were lost after an upgrade if `mullvad-daemon` was not restarted
  before `mullvad-early-boot-blocking.service`. That is, before a reboot.

#### Windows
- Fix issue where daemon got stuck trying to connect only over IPv4 (or only IPv6).

#### macOS
- Fully uninstall the app when it is removed by being dropped in the bin.

### Security
#### macOS
- Fix potential local privilege escalation when app was incorrectly removed by being dropped
  in the bin but still leaving behind a launch daemon. This fixes CVE-2025-46351 reported by
  Egor Filatov (Positive Technologies).


## [2025.6] - 2025-05-13
This release is identical to 2025.6-beta2.


## [2025.6-beta2] - 2025-05-07
### Fixed
- Fix "No OpenVPN servers" warning being displayed erroneously.


## [2025.6-beta1] - 2025-04-15
### Added
- Add a notification for notifying users about the sunsetting of OpenVPN.

### Changed
#### Windows
- Rename `win-shortcuts` native module to `windows-utils`.

### Removed
- Remove "Automatic" option for tunnel protocol. The default is now WireGuard.

### Fixed
- Fix `mullvad-cli` panicking if it tried to write to a closed pipe on Linux and macOS.
- Fix bug where new users are not forwarded to the main view after payment.
- Will no longer try to connect over IPv4 if IPv4 is not available.

#### Windows
- Fix error setting up tunnel when MTU was incorrectly set to a value below 1280 for IPv6.
- Fix node native module being unpacked to a temporary folder.
- Fix BSOD caused by routing loop in wireguard-nt.

#### macOS
- Fix bug in parsing of network services from SCDynamicStore.


## [2025.5] - 2025-03-26
This release is identical to 2025.5-beta1


## [2025.5-beta1] - 2025-03-11
### Added
#### Windows
- Add support for DAITA V2.
- Add back wireguard-go (userspace WireGuard) support.

### Removed
- Stop bundling https://github.com/mullvad/apisocks5 as a standalone binary.
- Remove Google's resolvers from encrypted DNS proxy.

### Fixed
#### macOS
- Fix daemon ending up in blocked state if the user toggled split tunneling without having granted
  Full Disk Access to `mullvad-daemon`. This could only ever be accomplished from the CLI.
- Fix routing issue caused by upgrading `tun`.


## [2025.4] - 2025-02-12
This release is identical to 2025.4-beta1


## [2025.4-beta1] - 2025-02-11
### Changed
#### Windows
- Replace the Electron API `shell.readShortcutLink` with a custom, native rust module
  `win-shortcuts`.

### Fixed
#### Windows
- Fix GUI crashing at launch on some systems by replacing Electron's shortcut parser.


## [2025.3] - 2025-02-07
### Changed
- Change order of items in settings view to show DAITA and multihop at the top.
- Update Electron from 33.2.1 to 33.4.0.


## [2025.3-beta1] - 2025-01-21
### Added
#### Windows
- Add support for Windows ARM64.

### Changed
- (Linux and macOS only) Update to DAITA v2. The main difference is that many different machines are
  provided by relays instead of a bundled list. The bundled `maybenot_machines` file was removed.
- Update Electron from 30.0.4 to 33.2.1.
- Move changelog from a dialog to a separate view.
- Reduce the setup time of PQ tunnels by pre-computing McEliece keys.

### Fixed
- (macOS and Windows only) Add the correct route when using obfuscation with Wireguard.


## [2025.2] - 2025-01-08
### Fixed
- Fix crash when Wireguard tunnel setup timed out.


## [2025.1] - 2025-01-02
### Fixed
#### macOS
- Fix GUI getting stuck when opening the split tunneling view.


## [2024.9-beta1] - 2024-12-05
### Added
- Add a new access method: Encrypted DNS Proxy. Encrypted DNS proxy is a way to reach the API via
  proxies. The access method is enabled by default.

#### macOS
- Detect whether full disk access is enabled in the split tunneling view.
- Add button to restart system service in split tunneling view. This can help mitigate edge-case
  issues when enabling full disk access.

### Changed
- Replace the draft key encapsulation mechanism Kyber (round 3) with the standardized
  ML-KEM (FIPS 203) dito in the handshake for Quantum-resistant tunnels.
- Make Smart Routing override multihop if both are enabled. To manually set the entry relay,
  explicitly enable the "Direct only" option in the DAITA settings.
- Update maybenot from 1.1.3 to 2.0.1.

#### Windows
- Enable quantum-resistant tunnels by default (when set to `auto`).

### Fixed
- Handle network switching better when using WG over Shadowsocks.
- Fix multihop entry location list sometimes being shown when multihop is disabled.

#### macOS
- Fix packets being duplicated on LAN when split tunneling is enabled.
- Fix DNS issues caused by forcibly using a local DNS resolver in all states.
  Note that this fix is not present on macOS versions between 14.6 and 15.1.

### Security
#### Windows
- Block WSL/Hyper-V traffic in secured states (except the connected state). The normal firewall
  (WFP) filters normally do not apply for VMs. This mitigates the issue by ensuring that it does not
  leak (as easily) when the VPN tunnel is up. Previously, WSL would leak while in the blocked or
  connecting state, or while lockdown mode was active.


## [2024.8] - 2024-12-04
### Security
- Remove invalidly set up alternative stack for fault signal handlers on unix based systems.
  This prevents potential stack overflow and heap memory corruption.
  Fixes audit issue [`MLLVD-CR-24-01`].
- Remove/disable not signal safe code from fault signal handler on unix based systems.
  Fixes audit issue [`MLLVD-CR-24-02`].

#### Windows
- Fix issue where the installer would allow any executable named `taskkill.exe` in the working
  directory to run as admin. This fixes audit issue [`MLLVD-CR-24-06`].

#### Linux
- Prevent attackers able to send ARP requests to the device running Mullvad from figuring out
  the in-tunnel IP. Fixes 2024 audit issue [`MLLVD-CR-24-03`].

[`MLLVD-CR-24-01`]: audits/2024-12-10-X41-D-Sec.md#MLLVD-CR-24-01
[`MLLVD-CR-24-02`]: audits/2024-12-10-X41-D-Sec.md#MLLVD-CR-24-02
[`MLLVD-CR-24-03`]: audits/2024-12-10-X41-D-Sec.md#MLLVD-CR-24-03
[`MLLVD-CR-24-06`]: audits/2024-12-10-X41-D-Sec.md#MLLVD-CR-24-06

## [2024.7] - 2024-10-30
This release is identical to 2024.7-beta1.


## [2024.7-beta1] - 2024-10-25
### Fixed
#### macOS
- Fix DNS not working due to broken PF redirect.


## [2024.6] - 2024-10-23
### Fixed
#### macOS
- Disable DNS redirect when custom DNS is set to localhost.


## [2024.6-beta2] - 2024-10-09
### Changed
- Move DAITA and multihop to the root settings view along with moving multihop into a dedicated
  view with more information.

#### macOS
- Enable IPv6 by default. This fixes DNS and routing being broken on some systems.
- Proxy DNS queries through a local resolver.

### Fixed
#### macOS
- Fix Apple services not working by forcing stray connections out through the VPN tunnel. This fix
  only applies to Wireguard, OpenVPN is still affected. The "bypass" toggle has been removed.


## [2024.6-beta1] - 2024-09-26
### Added
- Add WireGuard over Shadowsocks obfuscation. It can be enabled in "WireGuard settings". This will
  also be used automatically when connecting fails with other methods.
- Add feature indicators to the main view along with redesigning the connection details.
- Add "Smart Routing" feature which simplifies connecting to DAITA-enabled relays.

#### macOS
- Add "Apple services bypass" toggle that let's users unblock certain Apple-owned networks.
  This is a temporary fix to the MacOS 15 issues where some Apple services are being blocked.

### Changed
- Never use OpenVPN as a fallback protocol when any of the following features is enabled:
  multihop, quantum-resistant tunnels, or DAITA.
- Improved output format of `mullvad status` command, which now also prints feature indicators.

#### macOS
- Disable split tunnel interface when disconnected. This prevents traffic from being sent through
  the daemon when the VPN is disconnected.

### Fixed
#### Linux
- Set tunnel name to `wg0-mullvad` for userspace WireGuard.

#### macOS
- Exclude programs when executed using a relative path from a shell.
- Reduce packet loss when using split tunneling.
- Don't block fragmented packets in the PF firewall. Fixes various issues relating to connecting
  (and general instability) when IP fragmentation is present.

#### Windows
- Add potential fix for a rare error when creating the Mullvad Wintun-adapter for OpenVPN


## [2024.5] - 2024-09-03
### Fixed
- macOS and Linux: Fix potential crash when disconnecting with DAITA enabled.


## [2024.5-beta1] - 2024-08-20
### Added
- Add DAITA (Defence against AI-guided Traffic Analysis) setting for Linux and macOS.
- Add `--json` flag to `mullvad status` CLI.

### Changed
- Ignore obfuscation protocol constraints when the obfuscation mode is set to auto.

#### macOS
- Enable quantum-resistant tunnels by default (when set to `auto`).

### Fixed
- Fix mullvad cli bug causing `mullvad status listen` command to miss events if they occurred
  too quickly.
- Fix bug causing app to enter blocked state when toggling DAITA on and off.

#### macOS
- Fix intermittent failures to connect with PQ enabled.


## [2024.4] - 2024-07-23
This release is identical to 2024.4-beta1.


## [2024.4-beta1] - 2024-06-24
### Added
- Add custom bridge settings in GUI.
- Bundle https://github.com/mullvad/apisocks5 as a standalone binary.

#### macOS
- Add support for split tunneling (beta).

### Changed
- Update Electron from 28.1.3 to 30.0.4.

### Fixed
#### Windows
- Fix race condition that could result in crashes when DAITA was enabled during disconnects.


## [2024.3] - 2024-05-15
This release is identical to 2024.3-beta1.


## [2024.3-beta1] - 2024-05-07
### Added
#### Windows
- Add DAITA (Defence against AI-guided Traffic Analysis) setting. On supported servers, this makes
  website fingerprinting more difficult by sending random padding packets along with padding all
  packets to the same size.

### Changed
- Don't fail to start daemon when the offline monitor fails to be initialized.

### Fixed
#### Linux
- Fix GUI not working on Ubuntu 24.04 by adding an AppArmor profile.
- Service failed to start when IPv6 was disabled in the kernel.


## [2024.2] - 2024-04-29
### Fixed
- Fix bug where the app would fail to select an existing relay in some scenarios, causing the
  user to wrongly end up in a blocked state.

#### macOS
- DNS was not properly restored in some cases when using custom DNS.

### Security
#### macOS
- Flush states on tunnel state changes. Previously, pre-existing connections could leak when
  internet sharing was enabled on a device.

#### Windows
- Update electron-builder to 24.13.3 to fix CVE-2024-27303, which enabled privilege escelation when
  running the installer.


## [2024.2-beta1] - 2024-04-15
### Added
- Add automatic MTU detection for desktop platforms. This currently only uses information about
  dropped packets and does not take fragmentation into account.
- Add ability to import server IP overrides in GUI.

### Changed
- Change default obfuscation setting to `auto`.
- Migrate obfuscation settings for existing users from `off` to `auto`.
- Change [default retry connection attempts][`relay selector defaults`].

[`relay selector defaults`]: docs/relay-selector.md#default-constraints-for-tunnel-endpoints

### Fixed
- Continual excessive attempts to update the API IP were made after testing access methods.
- Fix pointless API access method rotations for concurrent requests.
- Fix daemon rotating logs on startup even if another daemon is already running.
- Fix missing redirect to out of time-view when running out of time.
- Fix incorrectly showing "App lost contact with system service" notification on suspend.


## [2024.1] - 2024-03-21
### Fixed
- Fix map scaling issues when changing display scale settings and when running under Wayland on
  Linux.

#### macOS
- Fix bug that caused high CPU usage.
- Fix bugs that caused the log to be filled with socket errors, by handling closed sockets
  gracefully.


## [2024.1-beta2] - 2024-02-19
### Added
- Add account UUID to verbose 'mullvad account get -v' output.
- Respect OS prefer-reduced-motion setting.
- Add CLI command for exporting settings patches: `mullvad export-settings`. Currently, it generates
  a patch containing all patchable settings, which only includes relay IP overrides.
- Make `mullvad status` prints if lockdown mode is enabled when disconnected.
- Add option to configure custom API access methods. Custom API access methods allows the user to
  circumvent censorship by proxying API traffic.
- Add confirmation dialog when deleting a custom list.
- Add support for custom SOCKS5 OpenVPN bridges running locally.

### Fixed
- Fix connectivity issues that would occur when using quantum-resistant tunnels with an incorrectly
  configured MTU.
- Fix custom list name validation by not allowing empty names.

#### Linux
- Fix Bash shell completions for subcommands in the CLI.
- Fix out IP missing forever when am.i.mullvad.net returns error.

#### macOS
- Fix default route not being restored when disconnecting when the gateway was a link-local IPv6
  address.
- Fix app sometimes getting stuck in error state when the connection is unstable. This occurred
  when the default route was removed while connecting.
- Improve multihop performance by preventing fragmentation in the tunnel. This is done by setting
  an MTU on the default route.

### Changed
- Remove `--location` flag from `mullvad status` CLI. Location and IP will now always
  be printed (if available). `mullvad status listen` no longer prints location info.
- Change CLI interface for custom SOCKS5 bridges as part of supporting bridges running locally.
- Upgrade the background map to a new WebGL 3D map. This should both look better and be more
  performant.
- Update Electron from 26.3.0 to 28.1.3.
- Improve the "Connecting to system service"-view with information about the situation and
  troubleshooting tips.
- Update support email address to new email address, support@warrenbrowse.com.

#### Linux
- Enable quantum-resistant tunnels by default (when set to `auto`). On other platforms, `auto` still
  always means the same thing as `off`.

#### Windows
- Add information to error notification about an error that is often caused by an incompatibility
  with VMWare.


## [2024.1-beta1] - 2023-12-14
### Added
- Add CLI support for applying patches to the settings with `mullvad import-settings`.

### Changed
- CLI command `mullvad relay set tunnel wireguard entry-location` changed to
  `mullvad relay set tunnel wireguard entry location`, as the `location` subcommand can now be
  swapped for `custom-list` to select entry relays using a custom list.

#### Linux
- Rename interface name from `wg-mullvad` to `wg0-mullvad`.

### Fixed
- Validate that hostname matches correct server type for CLI commands `mullvad relay set location`,
  `mullvad bridge set location`, and `mullvad relay set tunnel wireguard entry location`.

#### Linux
- Prevent fragmentation when multihop is enabled by setting a default route MTU.
- Fix stable releases being considered a downgrade from a beta version by `dnf`.


## [2023.6] - 2023-12-06
### Changed
- Update OpenVPN to 2.6.8 from 2.6.0.

### Security
- Update OpenVPN to 2.6.8 to fix CVE-2023-46850, which could cause freed memory to be sent to the
  peer.


## [2023.6-beta1] - 2023-11-23
### Added
- Add customizable relay lists to the CLI on desktop. Custom lists can be managed through
  `mullvad custom-lists` and can be selected through `mullvad relay set` and `mullvad bridge set`.
- Add custom lists to location selector in desktop app.
- Add custom API access methods to the CLI on desktop. Custom API access methods allow the user to
  proxy API traffic through a peer before connecting to a tunnel. They are managed through
  `mullvad api-access`, and the initially supported network protocols are `Shadowsocks` and
  `SOCKS5`.
- Add social media content blocker.
- Add ability to override server IPs to the CLI.

### Changed
- Update Electron from 25.2.0 to 26.3.0.

#### Linux
- Don't block forwarding of traffic when the split tunnel mark (ct mark) is set.

### Removed
#### Windows
- Remove wireguard-go (userspace WireGuard) support.

### Fixed
- Show correct endpoint in CLI for custom relays.
- Lower risk of being rate limited.
- Fix error dialog when failing to write to console by handling the thrown error.
- Fix error dialog displayed when the daemon was killed.
- Fix desktop app freezing when navigations occur in very quick succession.

#### Windows
- Correctly detect whether OS is Windows Server (primarily for logging in daemon.log).

### Security
#### Windows
- Fix possible privilege escalation by setting stricter permissions on mullvad directories such as
  the directory in ProgramData (CVE-2023-50446).


## [2023.5] - 2023-10-10
### Added
#### Linux
- Start signing the deb and rpm files (GPG)

### Fixed
#### macOS
- Fix connectivity issues when switching between networks or disconnecting.


## [2023.5-beta2] - 2023-09-20
### Fixed
#### macOS
- Ensure that the default tunnel route is added back after waking from hibernation. Previously, the
  tunnel became unusable despite the app appearing to be connected.
- Work around issue where the default route was lost after disconnecting after switching between
  networks.
- Fix slow offline detection.
- Fix inability to switch from a network to a higher-priority network without the tunnel timing out.


## [2023.5-beta1] - 2023-07-13
### Added
- Add `--help` and `--version` options to the desktop GUI application.
- Add creation date below device name in the device list screen.
- Add account view button in main view in the desktop app.
- Add time left and device name in the header bar in the desktop app.

### Changed
- In the CLI, update the `tunnel` subcommand to resemble `relay` more. For example, by adding a
  unified `mullvad tunnel get` command and removing individual `get` subcommands like
  `mullvad tunnel ipv6 get`.
- Update the CLI multihop settings to make it possible to set the entry location without toggling
  multihop on or off.
- In the CLI, the `mullvad account get` command will now print the account number (if there is one)
  after the device has been revoked.
- Update the CLI relay, multihop & bridge selection interface to accept a hostname as sole argument,
  inheriting the behavior of `mullvad relay set hostname`. This is in addition to accepting a
  geographical location as basis for filtering relays.
- Silence OpenVPN "replay attack" warnings.
- Update Electron from 23.2.0 to 25.2.0.

#### Windows
- In the CLI, add a unified `mullvad split-tunnel get` command to replace the old commands
  `mullvad split-tunnel pid list` and `mullvad split-tunnel get`.

### Fixed
- Update relay list after logging in. Previously, if the user wasn't logged in when the daemon
  started, the relay list would only be updated after attempting to connect to the VPN.

#### macOS
- Fix inability to sync iCloud and Safari bookmarks while connected to the VPN.

### Removed
- Remove the CLI subcommand `mullvad relay set hostname`.


## [2023.4] - 2023-06-27
### Fixed
- Fix misaligned read in `shadowsocks` leading to a panic on some platforms.


## [2023.4-beta1] - 2023-05-02
### Added
- Log select settings on each connection attempt.

### Changed
- Update Electron from 21.1.1 to 23.2.0.

#### macOS
- Change macOS app signing key and certificates. Replace those issued to Amagicom AB (the parent
  company of Mullvad VPN AB) with new certificates issued directly to Mullvad VPN AB.

### Deprecated
#### Linux
- Deprecated support for Debian 10. This also means dropping support for glibc older
  than 2.31 and Linux kernels older than 5.10.

### Fixed
- Fix location search in desktop app only searching for English location names.
- Fix automatic WireGuard key rotation not being initialized correctly when not running the GUI.
- Fix duplicated notifications in some situations.
- Fix notification setting being inverted. When non-important notifications were disabled it instead
  disabled important ones and showed non-important ones.
- Work around issues with PQ and multihop caused by fragmentation in the tunnel. The workaround
  doesn't fix fragmentation issues in general but prevents the PSK exchange packets from being
  fragmented by setting an explicit maximum segment size.

#### macOS
- Fix tray window behaviour when opening mission control and switching between full-screen
  workspaces.
- Fix issue where app stopped responding on ARM Macs.

#### Linux
- Fix RPM package containing unecessary files causing conflicts with other electron-builder based
  packages.


## [2023.3] - 2023-04-05
### Changed
- Change WireGuard key rotation interval to 14 days. It was 7 days on desktop and 4 days on
  Android.


## [2023.3-beta1] - 2023-03-23
### Added
- Add Kyber1024 KEM algorithm into the Post-Quantum secure key exchange algorithm. This means the
  Quantum-resistant-tunnels feature now mixes both Classic McEliece and Kyber for added protection.
- Add notification dot to tray icon and system notification throttling.
- Add troubleshooting information to some in-app notifications.
- Add setting for quantum-resistant tunnels to the desktop GUI.
- Enable `TCP_NODELAY` for the socket used by WireGuard over TCP. Improves latency and performance.

### Changed
- Update the Post-Quantum secure key exchange gRPC client to use the stabilized
  `PskExchangeV1` endpoint
- Add "auto" setting for the quantum-resistant tunnel feature, and make it the default. If it was
  previously set to off, it will now be set to auto instead. That currently means the same thing as
  "off", but this might change in the future.
- Update OpenVPN to 2.6.0 from 2.5.3.
- Update OpenSSL to 1.1.1t from 1.1.1j.
- Post-Quantum secure tunnels and multihop can now be used at the same time.

#### Windows
- Remove automatic fallback to wireguard-go. This is done as a first step before fully
  deprecating it on Windows.

### Removed
- Remove port 443 as valid port for WireGuard over TCP. Keep only port 80 and 5001. The reason is
  to free up port 443 for other TCP based obfuscation later.

### Fixed
- Fix close to expiry notification not showing unless app is opened once within the last three days
  in the desktop app.
- Retry if PQ PSK negotiation fails for any reason.
- Fix accumulated tunnel state notifications sometimes displayed after suspend.


## [2023.2] - 2023-03-06
### Fixed
#### Windows
- Fix desktop app not quitting properly after switching from unpinned to pinned window.
- Fix service not starting when LSA protection is enabled (which is the default on Windows 11 22H2).
- Fix some issues with setting system DNS by using SetInterfaceDnsSettings when it's available (on
  Windows 10, version 1809 and above).


## [2023.1] - 2023-02-20
### Fixed
#### Windows
- Don't fail to show the mullvad-daemon help text if some of the default paths cannot be obtained.


## [2023.1-beta2] - 2023-02-06
### Fixed
- Fix sorting of devices in the "too many devices"-view to properly sort on device creation time.

#### macOS
- Improved reliability of the connectivity check workaround by adding an extra captive portal check
  domain.
- Show "Mullvad VPN" in the Login Items UI instead of "Amagicom AB".
- Detect whether users need to approve the launch daemon in the Login Items UI.


## [2023.1-beta1] - 2023-01-26
### Added
- Add quit button to tray context menu on Linux and Window.
- Add search bar to location list in desktop app.

#### Windows
- Remove all settings when the app is uninstalled silently.

### Changed
- Update Electron from 19.0.13 to 21.1.1.

### Fixed
- When a country is selected, and the constraints only match relays that are not included on the
  country level, select those relays anyway.
- Fix regression where WireGuard relays were connected to over OpenVPN after a couple of failed
  attempts, when the tunnel type was set to `any`.
- Fix missing connect timeout when connecting to a WireGuard relay over TCP.
- Fix failure to apply firewall rules that could occur when connecting timed out.

#### macOS
- Fix fish shell completions when installed via Homebrew on Apple Silicon Macs.

#### Linux
- Remove last filesystem dependency of early boot blocking unit.
- Ensure RPM package removes all application directories when uninstalled.
- Fix architecture field for ARM RPM builds so the app installs on Fedora based distros.

#### Windows
- Ignore adapters that have no valid GUID when removing obsolete Wintun interfaces during install.
  Previously, the installer would abort.
- Revert to using netsh for DNS config, as some Windows builds did not deal with changes correctly.
  `TALPID_DNS_MODULE` can be used to override this.
- Fix deadlock that could occur when the default route changed while initializing split tunneling.

### Removed
#### macOS
- Remove ⌘Q shortcut.

### Security
#### Windows
- DNS loopback traffic is no longer blocked. Note that local resolvers are still unable to forward
  queries to servers that would normally be blocked.


## [2022.5] - 2022-10-14
### Fixed
#### Linux
- Don't prevent early boot service from running if logging to a file fails.


## [2022.5-beta2] - 2022-10-05
### Added
- Add custom option to WireGuard port selector.

#### Linux
- Add ARM64 (aarch64) builds. This is the first release with Linux ARM support.

### Changed
- Experimental: Upgrade the support for quantum-resistant WireGuard tunnels to a newer protocol.

### Fixed
- Reset known location when connecting to a custom relay.

#### Linux
- Fix app crashing immediately when using some icon themes.


## [2022.5-beta1] - 2022-09-26
### Added
- Add obfuscation settings under "WireGuard settings".

#### Windows
- The default VPN protocol is slowly being changed from OpenVPN to WireGuard.
  The app fetches the ratio between the protocols from the API.

#### Linux
- GUI: Add electron flags to run Wayland native if in a compositor/desktop known to work well
- Add support for Linux ARM64. No installers are produced yet. But the source code can now
  be built for ARM64.

### Changed
- Reject invalid WireGuard ports in the CLI.
- Reorganize settings into more logical categories.
- Upgrade wireguard-go to 20220703234212 (Windows: v0.5.3).
- Prune bridges far away from the selected relay.
- Stay connected when desktop app is killed or crashes. The only situation where the app now
  disconnects on quit is when the user presses the quit button.
- Update Electron from 18.0.3 to 19.0.13.
- Expand allowed range of multicast destinations to include all of `239.0.0.0/8` (administratively
  scoped addresses), when local network sharing is enabled.
- Default to selecting Sweden as the entry location when using WireGuard multihop. Previously,
  a random location was used.

#### Windows
- Remove dependency on `ipconfig.exe`. Call `DnsFlushResolverCache` to flush the DNS cache.
- Upgrade Wintun to 0.14.1.

#### Linux
- The daemon binary and systemd unit file will now be placed in `/usr/bin/` and
  `/usr/lib/systemd/system` respectively, to aid with starting the system service on systems where
  `/opt` isn't mounted during early boot.

### Fixed
- Connect to TCP endpoints over IPv6 if IPv6 is enabled for WireGuard.
- Fix udp2tcp not working when quantum-resistant tunnels are enabled.
- Quit app gracefully if renderer process is killed or crashes.
- Enable reconnect in blocked state in desktop app.
- Fix error handling during device removal in the desktop app.
- Enable interface settings when app is logged out
- Fix 'mullvad status -v' to include the port of the endpoint when connecting over TCP.
- Check whether the device is valid when reconnecting from the error state.
- Stop reconnecting when the account has run out of time.
- Show out of time view after failing to connect due to being out of time.

#### Windows
- Only use the most recent list of apps to split when resuming from hibernation/sleep if applying
  it was successful.
- Don't fail install if the device tree contains nameless callout driver devices.

### Security
- When the system service is being shut down and the target state is _secured_, maintain the
  blocking firewall rules. Unless it's possible to deduce that the system isn't shutting down and
  the system service is being stopped by the user intentionally. This is to prevent leaks that might
  occur during system shutdown. Fixes 2022 Mullvad app audit issue item `MUL22-02`.

#### Windows
- Upgrade win-split-tunnel driver to version 1.2.2.0. Fixes incomplete validation of input buffers
  that could result in out-of-bounds reads. Fixes 2022 Mullvad app audit issue item `MUL22-01`.

#### Linux
- Added traffic blocking during early boot, before the daemon starts, to prevent leaks in the case
  that the system service starts after a networking daemon has already configured a network
  interface.


## [2022.4] - 2022-08-19
### Added
#### Windows
- Windows daemon now looks up the MTU on the default interface and uses this MTU instead of the
  default 1500. The 1500 is still the fallback if this for some reason fails. This may stop
  fragmentation.

### Fixed
#### Linux
- Fix issue where MTU could not be manually set in the app.
- Lower the max MTU from the automatic MTU detection down to 1380,
  which was the hardcoded default before the automatic detection was implemented.
  This solves issues where the physical interface MTU was set higher than it could
  actually transport.


## [2022.3] - 2022-08-10
This release is for desktop only.

This release is identical to 2022.3-beta3.


## [2022.3-beta3] - 2022-07-28
### Fixed
- Fix showing incompatible relay filtering options in desktop app. The filtering options are now
  dependent on the other filters.

#### Windows
- Fix app occasionally getting stuck in the offline state after being suspended.

#### Linux
- Fixed incompatibility with newer kernel versions (5.19 and up).

### Security
#### Windows
- Fix potential leak window when stopping the service and auto-connect is enabled and always
  require VPN is disabled. When stopped, usually due to a reboot, the daemon would disconnect
  before entering a blocking state.


## [2022.3-beta2] - 2022-06-29
### Fixed
#### Windows
- Fix DNS issue on non-English Windows installations. Don't parse the output of ipconfig.exe
  to determine if the tool succeeded.


## [2022.3-beta1] - 2022-06-27
### Added
- Add option to filter relays by ownership in the desktop apps.
- Experimental: Add support for quantum-resistant PSK exchange to the CLI.

#### Linux
- Automatically attempt to detect and set the correct MTU for Wireguard tunnels.

#### Windows
- Add CLI command for listing excluded processes.

### Removed
#### Linux
- Remove upstart init configuration files

### Fixed
- Display consistent colors regardless of monitor color profile on desktop.
- Fix time added view displayed due to incorrect local clock.

#### Windows
- Be more scrupulous about removing temporary files used by the installer and uninstaller.
- Fix issue where local name resolution fails. This requires users to ensure that non-tunnel
  interfaces are configured correctly to use local custom DNS.
- Configure DNS correctly when the DNS client service is disabled or not responding.


## [2022.2] - 2022-06-13
This release is for desktop only.

This release is identical to 2022.2-beta2.


## [2022.2-beta2] - 2022-06-10
### Added
- Include creation timestamp for devices in the CLI.

### Changed
- List devices on an account sorted by creation date, oldest to newest, instead of alphabetically.

### Fixed
- Fix logout failing if the API cannot be reached in the GUI.


## [2022.2-beta1] - 2022-05-16
### Added
- Extend DNS blocking with the following new categories: "Adult content" and "gambling".
- Obfuscate traffic to the Mullvad API using bridges if it cannot be reached directly.
- Add device management to desktop app. This simplifies knowing which device is which and adds the
  option to log out other devices when there are already 5 connected when logging in.
- Add tray icon tooltip with connection info in desktop app.
- Add relay and bridge constraints for restricting relay selection to rented or Mullvad-owned
  relays. Allows filtering servers by ownership in the CLI.

#### Windows
- Detect mounting and dismounting of volumes, such as VeraCrypt volumes or USB drives,
  and exclude paths from the tunnel correctly when these occur. This sometimes only works
  when the GUI frontend is running.
- Add toggle for split tunneling state.

### Changed
- Update settings format to `v6`.
- Move WireGuard TCP obfuscation settings into `mullvad obfuscation` command in CLI.
- Decrease the size of fonts, some icons and other design elements in the desktop app. This makes it
  possible to fit more into the same area and makes text easier to read.
- Don't block the tunnel state machine while starting the tunnel monitor. This also means that
  the machine will not transition directly from the `disconnected` to the `disconnecting` state
  if an error occurs.
- Change behavior of escape key in the desktop app. It now navigates backwards one step instead of
  to the main view. To navigate back to the main view Shift+Escape can be used.
- Update Electron from 16.0.4 to 18.0.3.
- Randomize bridge selection with a bias in favor of close bridges.
- Make login field keep previous value when submitting an incorrect account number in desktop app.
- Decrease the time it takes to connect to WireGuard relays by sending an ICMP packet immediately.
- Pause API interactions when the daemon has not been used for 3 days.
- Simplified output of `mullvad status` command.

### Fixed
- Fix the sometimes incorrect time added text after adding time to the account.
- Fix scrollbar no longer responsive and usable when covered by other elements.
- Improve tunnel bypass for the API sometimes not working in the connecting state.
- Fix resource leak caused by location check.
- Fix issue where sockets didn't close after disconnecting from WireGuard servers over TCP
  by updating `udp-over-tcp` to 0.2.
- Parse old account history formats correctly when they are empty.
- Use suspend-aware timers for relay list updates and version checks on all platforms.
- Don't attempt to use bridges when using OpenVPN over UDP and bridge mode is set to auto.
- Use the entry endpoint when the relay selector fails to find a relay using the preferred
  constraints and the tunnel protocol is "any". Previously, the entry endpoint was ignored in this
  case.

#### Windows
- Fix "Open Mullvad VPN" tray context menu item not working after toggling unpinned window setting.
- Fix apps not always visible in split tunneling view after browsing for an app and then removing it
  from the excluded applications.
- Fix navigation resetting to main view when toggling the unpinned window setting.
- Log splitting event reason correctly.

#### macOS
- Fix thrashing due to DNS config monitoring.

### Security
#### Windows
- Update split tunnel driver to 1.2.1.0. This fixes potential DNS leaks seen when excluding at least
  one application.


## [2022.1] - 2022-03-01
This release is for desktop only.

This release is identical to 2022.1-beta2 except that it has translations for new texts in the UI.


## [2022.1-beta2] - 2022-02-22
### Added
- Show warning message when blocking internet while logged out, and make it possible to unblock the
  connection from the login view.

### Fixed
- Prevent settings file being truncated before being read. This caused the daemon to read an empty
  settings file, restore to default settings and log out.
- Improve performance for automatically scrolling text in desktop app.
- Increase availability of the API by allowing to issue requests to the API when connecting to the
  relay even if account data might be invalid.

### Security
- Enable "Always require VPN" by default if the settings cannot be parsed. This reduces the number
  of errors that lead to the daemon unexpectedly starting into non-blocking mode.


## [2022.1-beta1] - 2022-02-14
### Added
- Add information about the always on kill switch in the desktop app.
- Add WireGuard multihop setting and entry location selection to desktop app.
- Add malware blocking to the desktop app. Implemented via DNS on the relays.
- Add changes dialog which will include the most notable changes in each new version.

### Changed
- Keep unspecified constraints unchanged in the CLI when providing specific tunnel constraints
  instead of setting them to default values.
- Obscure account number in account view and add button for copying instead of copying when text is
  pressed.
- Disable logging of translation errors in production. This will among other things prevent error
  messages from translating the country in the disconnected state.
- Update Electron from 15.0.0 to 16.0.4.
- Stop preferring OpenVPN when bridge mode is enabled.
- CLI command for setting a specific server by hostname is no longer case sensitive.
  Example: `mullvad relay set hostname SE9-WIREGUARD` should now work.
- Update the default Shadowsocks password to `mullvad` and cipher to `aes-256-gcm` in the CLI
  when using it to configure a *custom Shadowsocks bridge*. The Mullvad bridges recently changed
  these parameters on port 443 (which is the default port).

#### Windows
- Update wireguard-nt to 0.10.1.
- Make wireguard-nt the default driver for WireGuard. This is used instead of wireguard-go and
  Wintun.
- Increase firewall transaction timeout from 2 to 5 seconds to lower the chance of errors when
  setting the firewall policy.
- Update split tunnel driver to 1.2.0.0. Notably, this driver release allows firewall filters
  added by other software to block excluded apps.

### Removed
#### Windows
- Drop support for pre-Windows 10 systems.

### Fixed
- Always kill `sslocal` if the tunnel monitor fails to start when using bridges.
- Show relay location constraint correctly in the CLI when it is set to `any`.
- Prevent gRPC from trying to run the app-daemon IPC communication through a HTTP proxy when the
  environment variable `http_proxy` is set. This caused the app to fail to connect to the daemon.
- Disable built-in DNS resolver in Electron. Prevents Electron from establishing connections to
  DNS servers set in system network preferences.
- Fix tray context menu showing or executing wrong actions, using wrong language or in other
  ways not update properly.

#### macOS
- Resolve issues with the app blocking internet connectivity after sleep or when connecting to new
  wireless networks.
- Fix issue where the app would get stuck in offline state after a reboot or a reinstall by using
  `route monitor` instead of relying on `SCNetworkReachability` API to infer whether the host is
  offline.

#### Windows
- Fix app size after changing display scale.
- Fix daemon not starting if all excluded app paths reside on non-existent/unmounted volumes.
- Remove tray icon of current running app version when upgrading.
- Allow Mullvad wireguard-nt tunnels to work simultaneously with other wg-nt tunnels.
- Fix notifications on Windows not showing if window is unpinned and hidden.
- Wait for IP interfaces to arrive before trying to configure them when using wireguard-nt.
- Fix panic that occurs in the split tunnel monitor when a path consisting only of a prefix,
  such as "C:", is excluded using the CLI.

#### Linux
- Remove auto-launch file, GUI settings and other files created by the app in user directories, when
  uninstalling/purging.

### Security
- Restrict which applications are allowed to communicate with the API while in a blocking state.
  This prevents malicious scripts on websites from trying to do so. On Windows, only
  `mullvad-problem-report.exe` and `mullvad-daemon.exe` executables are allowed to reach the API,
  whereas on Linux and macOS only root processes are able to reach the API.


## [2021.6] - 2021-11-17
### Fixed
- Fix the font for Russian. Issue introduced in 2021.6-beta1.
  Bundle a version of Source Sans Pro containing Cyrillic.


## [2021.6-beta1] - 2021-11-03
### Added
#### Windows
- Add black monochromatic tray icon for Windows when using light color for tray.

### Changed
- Update Electron from 11.4.9 to 15.0.0.
- Revamp main view with blurred background behind semi-transparent buttons and switch to
  correct font for logo. Also a slightly less bold font in other parts of the app.

### Removed
- Remove the old Let's encrypt root certificate from the API REST client. Only bundle and
  use the latest certificate.

### Fixed
- Fix desktop app showing a future date for when WireGuard key was generated.
- Fix desktop app split tunneling view to not overflow on very long application names.
- Prevent API requests from being made prior to the tunnel state machine being set up.
  Rarely, failed requests could result in a deadlock.
- Fix segmentation fault when closing app (the GUI).

#### Windows
- Fix detection of Windows 11. Problem reports will now correctly report Windows 11 instead
  of Windows 10.
- Fix race condition in split tunneling initialization. Listen to route changes before reading
  out the default route.
- Fix bug in split tunneling code that could make the kernel driver and mullvad-daemon out of
  sync around which programs should be excluded when the driver took longer to respond.
- Use route-based offline monitoring. Fixes issues where the daemon falsely entered the offline
  state, for example when using virtual switches in Hyper-V.
- Improve repositioning of app window after connecting/disconnecting external monitor.

#### macOS
- Prevent app from showing when dragging tray icon on macOS.
- Move window after dragging tray icon to new position.

#### Linux
- Greatly simplify behavior around custom DNS when using systemd-resolved, by not setting DNS config
  on interfaces other than our tunnel interface.


## [2021.5] - 2021-10-25
This release is for desktop only.

This release is identical to 2021.5-beta2 except that it has translations for new texts in the UI.


## [2021.5-beta2] - 2021-10-19
### Fixed
#### macOS
- Fix issue with getting PF status due to an ABI change on macOS 12 Beta 9.


## [2021.5-beta1] - 2021-10-12
### Added
- Added possibility to filter locations by provider in the desktop app.
- Add ability to use WireGuard over TCP towards all relays via the desktop CLI. However,
  this service is not yet available on all relays. At the time of writing, this only
  works towards `se6-wireguard`, `se9-wireguard` and `se17-wireguard`.
- Add GUI environment variable `MULLVAD_DISABLE_UPDATE_NOTIFICATION`. If set to `1`, GUI
  notification will be disabled when an update is available. This is not intended to be set by
  normal users.
- Add setting for changing between IPv4 and IPv6 for the connection to WireGuard servers on
  desktop.

#### Windows
- Resolve symbolic links and junctions for excluded apps.
- Add opt-in support for NT kernel WireGuard driver. It can be enabled in the CLI.
  Should give better performance. Especially over Wi-Fi.

### Changed
- Only use the account history file to store the last used account.
- Update the out of time-view and new account-view to make it more user friendly.
- Change the app update notification when the suggested version is a beta, to include that it's a
  beta.
- Upgrade OpenVPN from 2.5.1 to 2.5.3.
- Update Electron from 11.2.3 to 11.4.9.
- Move OpenVPN and WireGuard settings in the advanced settings view into separate settings views.
- Return to main view in desktop app after being hidden/closed for two minutes.
- Settings format updated from `v3` to `v5`.

#### Linux
- Always send DNS requests inside the tunnel for excluded processes when using public custom DNS.

#### Windows
- Upgrade Wintun from 0.10.4 to 0.13.
- Reduce tunnel setup time for OpenVPN by disabling DAD.

### Fixed
- Fix link to download page not always using the beta URL when it should.
- Fix deadlock that may occur when the API cannot be reached while entering the connecting state.
- Fix bug causing desktop app to log in if account number field was filled when removing account
  history.
- Fix lack of account expiry updates when using the app in unpinned mode and improve updating of
  account expiry overall.
- Fix incorrect WireGuard relay filtering when exit and entry locations overlap.
- Fix wrong translations when switching to/from unpinned window after changing language in the
  desktop app.
- Fix in-app notification button not working for some notifications.
- Fix incorrectly positioned navigation bar title when navigating back to a scrolled down view.
- Fix connectivity check for WireGuard multihop when the exit hop is down.
- Fix incorrect location and connection status while disconnecting and incorrect location in the
  beginning while connecting in the desktop app.
- Improve responsiveness of the controls and status text in the main view in the desktop app.
- Read macOS scrollbar visibility settings to decide whether or not the scrollbars should hide when
  not scrolling.
- Fix IPv6 connections to WireGuard servers by not dropping select neighbor advertisements and
  solicitations.

#### Linux
- Make offline monitor aware of routing table changes.
- Assign local DNS servers to more appropriate interfaces when using systemd-resolved.
- Disable DNS over TLS for tunnel's DNS config when using systemd-resolved.
- Fix DNS when combining a static resolv.conf with ad blocking DNS.
- Check connectivity correctly on IPv6-only networks.

#### Windows
- Fix failure to restart the daemon when resuming from "fast startup" hibernation.
- Fix OpenVPN not responding to shutdown signals when they are sent early on, causing it to close
  after 30 seconds.
- Disable notification actions for persistent notifications since they were called when pressing
  close.
- Remove deleted network devices from consideration in the offline monitor. Previously, the offline
  monitor may have falsely reported the machine to be online due to a race condition.
- Recover firewall state correctly when restarting the service after a crash. This would fail when
  paths were excluded.
- Fix daemon not starting when a path is excluded on a drive that has since been removed.
- Prefer WireGuard if the constraints preclude OpenVPN and the tunnel protocol is "auto", instead
  of failing due to "no matching relays".
- Retry tunnel device creation multiple times to work around issues early after boot or hibernation.


## [2021.4] - 2021-06-30
This release is for desktop only.

This release is identical to 2021.4-beta1 except that it has translations for new texts in the UI.


## [2021.4-beta1] - 2021-06-09
This release is for desktop only.

### Added
- When `MULLVAD_MANAGEMENT_SOCKET_GROUP` is set, only allow the specified group to access the
  management interface UDS socket. This means that only users in that group can use the CLI and GUI.
- Support WireGuard over TCP for custom VPN relays in the CLI. (Our relays don't support this yet).
- Make app native on Apple Silicon.
- Support WireGuard multihop using an entry endpoint constraint in the CLI.
- Add Ad and tracker blocking to the desktop app. Implemented via DNS on the relays.

#### Windows
- Add split tunneling as a beta feature. Allows excluding some applications from the VPN tunnel.

### Changed
- Upgrade OpenVPN from 2.5.0 to 2.5.1.
- Replace CLI command `mullvad custom-dns` with the new command `mullvad dns`.
- Upgrade wireguard-go to `20210521230051` (Windows: v0.3.14)

#### Linux
- Only allow packets with the mark set to `0x6d6f6c65` to communicate with the relay server.
  Previously, bridges were expected to run as root instead.
- Use an ICMP socket instead of relying on a `ping` binary in `$PATH` to establish if a tunnel is
  working.

#### macOS
- Update shape of macOS icon to be in line with Apple's guidelines.

### Fixed
- Fix relay selection failing to pick a WireGuard relay when no tunnel protocol is specified.
- Fix time left not always being translated in desktop app settings.
- Fix API address cache to use the supplied ports instead of always using port 443.
- Do not try to parse an empty account history.

#### Windows
- Prevent tray icons from being extracted to `%TEMP%` directory.
- Fix failure to create Wintun adapter due to a residual network interface by upgrading Wintun to
  0.10.4.
- Wait indefinitely for IP interfaces to attach to the tunnel device to prevent early timeouts,
  and errors setting interface metrics.
- Prevent Microsoft Store from dropping packets in WireGuard tunnels.

#### Linux
- Fix find `mullvad-vpn.desktop` in `XDG_DATA_DIRS` instead of using hardcoded path.

#### MacOS
- Set correct permissions for daemon's launch file in installer.
- Fix downgrades on macOS silently keeping previous version.
- Fix other menubar context menus not always closing when opening app on macOS 11.

### Security
#### Linux
- Drop packets being *forwarded* unless they are approved by the same rules as incoming or outgoing
  traffic.


## [2021.3] - 2021-04-28
This release is for desktop only.

This release is identical to 2021.3-beta2


## [2021.3-beta2] - 2021-04-22
This release is for Windows only.
This release has no functional changes compared to 2021.3-beta1. The only
difference is that the installer and the binaries are signed with our
new code signing certificate. The old one is expiring.

The new certificate is brand new and Windows does not really trust it yet.
So there might be warnings when installing this for a while.


## [2021.3-beta1] - 2021-04-13
This release is for desktop only.

### Added
- Enable isolation of the Electron renderer process to protect against potentially malicious third
  party dependencies.
- Preserve log of old daemon instance when upgrading on Desktop.
- Add 51820 to list of WireGuard ports in app settings.
- Add option to connect to WireGuard relays over IPv6.
- Add Burmese translations.

#### Linux
- Always enable `src_valid_mark` config option when connecting to allow policty based routing.

### Changed
- Update Electron from 11.0.2 to 11.2.1 which includes a newer Chromium version and
  security patches.
- Allow provider constraint to specify multiple hosting providers.
- Only download a new relay list if it has been modified.
- Connect to the API only via TLS 1.3
- Shrink account history capactity from 3 account entries to 1.
- Allow whitespace in account token in CLI.
- Read account token from standard input unless given as an argument in CLI.
- Make WireGuard automatic key rotation interval mandatory and between 1 and 7 days.
- Show default, minimum, and maximum key rotation intervals in CLI.
- Attempt to send problem reports using other endpoints if using the primary one fails.
- Upgrade wireguard-go to version 20210225140808 (Windows: v0.3.8)
- Settings format updated to `v3`.

#### Windows
- Upgrade Wintun from 0.9.2 to 0.10.1.

### Fixed
- Fix delay in showing/hiding update notification when toggling beta program.
- Improve responsiveness when reconnecting after some failed connection attempts.
- Fix GUI not showing correct view if disconnected from the daemon during app startup.
- Fix incorrectly displayed "inconsistent version" text in settings if disconnected from daemon on
  startup.

#### Windows
- Fix "cannot find the file" error while creating a Wintun adapter by upgrading Wintun.
- Retry when creating a WireGuard tunnel fails due to no default routes being found.

#### Linux
- Stop using NM for managing DNS if it's newer than 1.26.
- Fix DNS issues where NM would overwrite Mullvad tunnel's DNS config in systemd-resolved.
- Fix issues with hosts where the firewall is doing reverse path filtering.
- Further improve offline monitor to properly receive `ENETUNREACH`.

### Security
- Always reconnect appropriately after an upgrade. Previously, installing the app twice in
  succession, with auto-connect disabled, would cause it to re-launch in the disconnected state.


## [2021.2] - 2021-02-18
This release is for desktop only.

This release is identical to 2021.2-beta1

## [2021.2-beta1] - 2021-02-17
This release is for desktop only.

### Fixed
#### Linux
- Fix crash when trying to apply IPv6 routes for OpenVPN when IPv6 is disabled.
- Ignore failure to add IPv6 split-tunneling routing rules when they fail due to IPv6 being
  unavailable.

#### Windows
- Fix failure when Wintun adapter name conflicts with that of a non-Wintun adapter.
- Fix detection of SetupAPI patch when not installed by KB2921916.


## [2021.1] - 2021-02-10
This release is for desktop only.

### Fixed
- Fix crash on desktop when entering problem report view when using an outdated app version.


## [2021.1-beta2] - 2021-02-03
This release is for desktop only.

### Fixed
- Make it impossible to apply an empty list of custom DNS server IPs.
  Stops the daemon from getting stuck in the offline state on macOS.

#### Windows
- Only load and unload the Wintun driver once instead of on every connection.
  Will hopefully fix an issue where it gave an error


## [2021.1-beta1] - 2021-01-25
This release is for desktop only.

### Added
- Add header containing OS version to version-check API call to enable OS specific compatibility and
  vulnerability checks.
- Add `TALPID_DISABLE_OFFLINE_MONITOR` environment variable to allow users to disable offline
  detection.

#### Android
- Allow to configure the tunnel to use custom DNS servers.
- Show only applications that has INTERNET permission on split tunnel screen.

#### Linux
- Improved compatiblitiy with newer versions of systemd-resolved.
- Add version data to problem reports for the following software: the kernel, NetworkManager,
  WireGuard kernel module, SystemD.

### Changed
- Allow the API to be accessed while in a blocking state.
- Prefer the last used API endpoint when the service starts back up, as well as in other tools such
  as the problem report tool.
- Migrate cache to a directory readable by all users, consistent with Android and Linux.
- Change the default value of the GUI auto-connect setting to "off" and respect the setting when
  logging in.

#### Linux
- Improve offline check to query the routing table to allow users to use a bridged adapter as their
  primary interface.

### Fixed
- Fix Turkish translations for on/off in the bridge settings. They were inverted, so it was
  confusing to change the setting.
- Stop returning bogus version information when there is no version cache.

#### Linux
- Fix missing app window icon in Xfce.

#### Windows
- Resolve single-label hostnames correctly.

### Security
- Default to connecting when the daemon starts if the target state cache cannot be read or parsed.

#### Linux
- Prevent the private tunnel IPv6 address from being detectable on a local network when using
  OpenVPN by correctly applying the fix for
  [CVE-2019-14899](https://seclists.org/oss-sec/2019/q4/122).

#### Windows
- Deny network access to the OpenVPN plugin pipe, which allowed for anonymous write access when
  passwordless file sharing was enabled.


## [2020.8-beta2] - 2020-12-11
This release is for desktop only.

### Added
#### Android
- Add a screen to view the logs included in a problem report.

### Changed
- Upgrade wireguard-go to v0.0.20201118.
- Reduce logging about time outs when conneting to a WireGuard tunnel.

### Fixed
#### Android
- Fix login appearing to be cancelled after leaving the login screen while logging in.
- Fix login input area missing some times when opening the login screen.


## [2020.8-beta1] - 2020-11-30
This release is for Android only.

### Added
- Improve accessibility in the desktop app. UI elements now have the correct role
  and are labeled to allow usage of a screen reader.
- Add `--wait` flag to `connect`, `disconnect` and `reconnect` CLI subcommands to make the CLI wait
  for the target state to be reached before exiting.
- Navigate back to the main view when escape is pressed.
- Add support for custom DNS resolvers on Windows, macOS and Linux. For now only resolvers in the
  local network will work properly.

#### Windows
- Add setting that unpins the window from the tray icon to let the user move it around freely.

### Changed
- Never use DNS to get the IP to contact the Mullvad API over. Instead a list of IPs is bundled
  with the app, and updates are fetched from the API itself. This list is then shuffled and used
  to pick a way to reach the API. This avoids censored/fake DNS responses and increases the
  likelihood to be able to talk to the API.
- Remove WireGuard keys during uninstallation after the firewall is unlocked.
- Rename CLI subcommand `mullvad relay set relay` to `mullvad relay set hostname`.
- Upgrade OpenVPN from 2.4.9 to 2.5.0.
- Upgrade Electron from 8.5.2 to Electron 11.0.2.

#### Android
- Remove the Quit button.
- Add button to remove account and WireGuard key from history in the login screen.
- Improve navigation in the app using a keyboard, so that touchless devices (like TVs) can be used
  more smoothly.
- Run app in landscape mode on TVs.
- Try to connect even if VPN permission is denied, so that the app shows an error message saying
  that the VPN permission was denied.

#### Windows
- Fully uninstall the old app when performing a downgrade. This solves the problem of downgrades
  not being able to migrate from something newer. For example it fully removes any blocking
  firewall rules a newer app might have put in place.
- Use Wintun instead of the OpenVPN TAP driver for OpenVPN.

#### Linux
- Increase NetworkManager device readiness timeout to 15 seconds.
- Set up routes for OpenVPN using our route manager instead of relying on OpenVPN to do it.
- Use rule-based routing and static routes. Avoids monitoring and duplicating the main routing
  table into a separate table.

### Fixed
- Fix missing map animation after selecting a new location in the desktop app.
- Fix crash on older kernels which report a default route through the loopback interface.

#### Android
- Fix connect action button sometimes showing itself as "Cancel" instead of "Secure my connection"
  for a few seconds.
- Fix the notification sometimes leaving the foreground and becoming dismissable even if the UI was
  still visible.
- Fix crash if connection to service is lost while opening the Split Tunneling settings screen.
- Fix rare crash that could occur when the tunnel state changes when showing or hiding the quick
  settings tile.
- Fix app starting by itself sometimes.
- Fix apps not being excluded from the tunnel sometimes if auto-connect was enabled.
- Fix crash that happened sometimes when closing the app or when requesting from the notification
  or the quick-settings tile for the app to connect or disconnect.
- Fix app showing that it was blocking connections when it wasn't when VPN permission was denied.
- Fix internet not working for a minute or two after changing Allow LAN setting.

#### Windows
- Fix log output encoding for Windows modules.
- Fix app not appearing on top in some situations when pressing the tray icon.
- Fix memory leak in Windows firewall code.

#### Linux
- Stop reconnecting when using WireGuard and NetworkManager.
- Reset DNS config correctly when the tunnel monitor unexpectedly goes down.
- Set search domains in NetworkManager's DNS configuration, resolving issues where NetworkManager
  is used to manage DNS via systemd-resolved.
- Fix incorrect version string in .deb installer causing downgrade warnings when upgrading from beta
  to stable.
- Fix memory leak in firewall code via updating `nftnl` dependency.
- Handle IPv6 traffic correctly using `mullvad-exclude` when there is no default route to any
  non-tunnel interface.
- Fix issues managing DNS when dnsmasq is used with NetworkManager.
- Fix issues with managing kernel WireGuard device via NetworkManager.
- Disable NetworkManager's connectivity check before applying firewall rules to avoid triggering
  NetworkManager's
  [bug](https://gitlab.freedesktop.org/NetworkManager/NetworkManager/-/issues/312#note_453724)

### Security
- Restore the last target state if the daemon crashes. Previously, if auto-connect and
  "Always require VPN" were disabled, the service would reset the firewall upon starting back up,
  even if the tunnel was up when the crash occurred.
- Add firewall rules for `mullvad-exclude`, i.e. split tunneling, that disallow all traffic in the
  tunnel other than non-custom DNS traffic. This prevents leaks into the tunnel.
- Force OpenVPN to use TLS 1.3 or newer.

#### Windows
- Block all traffic received or sent before the BFE service and daemon service have started during
  boot, if "Always require VPN" or auto-connect is enabled.


## [2020.7] - 2020-11-18
This release is identical to 2020.7-beta2.
This release has no differences for Windows and macOS compared to 2020.6


## [2020.7-beta2] - 2020-11-16
This release is for desktop only. It only has changes for Linux

### Fixed
#### Linux
- Parse routes more permissively and log parsing errors less verbosely.


## [2020.7-beta1] - 2020-11-10
This release is for desktop only. It only has changes for Linux

### Fixed
#### Linux
- Order routes by prefix size in ascending order when applying them.
  Fixes an issue where seemingly manually added routes would be returned
  from the kernel in an order which can't be applied.
- If possible, use NetworkManager to create a WireGuard interface so that DNS can be managed
  via NetworkManager as well. This fixes the issue where the daemon will reconnect
  spuriously when using NetworkManager and WireGuard.
- Fix route parsing bug in route monitor by ignoring loopback routes.
- Apply DNS config quicker when managing DNS via NetworkManager.
- When NetworkManager is managing /etc/resolv.conf but ultimately using systemd-resolved, use
  systemd-resolved directly to manage DNS.
- Only use WireGuard kernel implementation if DNS isn't managed via NetworkManager.


## [2020.6] - 2020-10-20
This release is for desktop only.

This release is identical to 2020.6-beta3 except updated GUI translations


## [2020.6-beta3] - 2020-10-06
This release is for desktop only.

### Added
#### Linux
- Add support for WireGuard's kernel module if it's loaded.
- Add tray context menu with actions.

### Changed
#### Linux
- Open and focus app when opened from context menu instead of toggling the window.

### Fixed
- Start key rotation when WireGuard key is first created.
- Remove firewall filters (unblock internet access) when "Always require VPN" is enabled and the app
  is uninstalled.

#### Android
- Fix rare crash that could happen when starting the background service.
- Fix rare crash that happened with large text sizes and long location names on the main screen.
- Fix UI not updating in split screen mode when the window is unfocused.
- Fix split tunneling not being correctly configured after restarting the app.
- Fix app reopening after pressing the Quit button because app was running multiple tasks.
- Fix inconsistent behavior of the quick-settings tile when logged out. It would sometimes enter the
  blocking state and sometimes open the UI for the user to login. Now it always opens the UI.
- Mark the VPN connection as not metered, so that Android properly reports if the connection is or
  isn't metered based solely on the underlying network, and not on the VPN connection.

#### Linux
- Fix split tunneling rules preventing `systemd-resolved` from performing DNS lookups for excluded
  processes.
- Honor routes other than the default route with `mullvad-exclude`. This is mainly to improve
  routing within LANs.

### Security
- Stop resetting the firewall after an upgrade to not leak after an upgrade.


## [2020.6-beta2] - 2020-08-27
This release is for Android only.

### Added
- Add CLI command to set the location constraint via `mullvad relay set relay HOSTNAME`.
- Add a provider relay constraint, which restricts relay selection to a given hosting provider.
- Include hosting providers in the CLI for `mullvad relay list` and `mullvad bridge list`.

### Changed
- Use gRPC for communication between frontends and the backend instead of JSON-RPC.
- Show a warning in the CLI if the provided location constraints don't match any known relay.

### Fixed
- Fix high CPU usage in 2020.6-beta1. This was due to an incorrectly initialized stream in the
  relay list updater.
- Fix the relay list not being updated in 2020.6-beta1 after the daemon has started.

#### Android
- Fix possible crash when starting the app, caused by trying to use JNI functions before the library
  is loaded.
- Fix crash when selecting the whole text entered for the voucher code and then deleting it in the
  Redeem Voucher dialog.
- Show "Exclude applications" header if needed when entering the "Split tunneling" screen.
- Fix check for update versions and check for support for current version.
- Fix crash that could happen when leaving the Select Location screen.
- Don't show out-of-time notification for newly created accounts.


## [2020.6-beta1] - 2020-08-20
This release is for Android only.

### Added
- Show system notification when account has expired.
- Add fish shell completions for the mullvad CLI.
- Reconnect with a new key when WireGuard key is rotated automatically, previously the tunnel would
  time out before reconnecting.

#### Linux
- Add split tunneling menu under advanced settings in Linux app.

#### Android
- Add split-tunnelling, allowing apps to be configured to be excluded from the tunnel.
- Add localized app messages.

### Changed
- Upgrade from Electron 7 to Electron 8.
- Change version string parsing to never suggest the user to upgrade to an older version.
- Make connectivity checker more resilient to suspension.
- Make uninstaller on desktop platforms attempt to remove WireGuard keys from accounts.
- Make important notifications not timeout on macOS and remain in the notification list on Linux.
- Add exponential backoff to relay list downloader.
- Display the original block reason in the non-blocking error state, and why applying the blocking
  policy failed.
- Don't show account time expired notification for newly created accounts.

#### Android
- Show a system notification when the account time will soon run out.
- Changed how the Select Location screen scrolls so that more items can be viewed at the same time.

#### Windows
- Upgrade Wintun from 0.7 to 0.8.1.
- Display causes of firewall errors in the GUI.

#### Linux
- Allow users to specify `net_cls` controller mountpoint via `TALPID_NET_CLS_MOUNT_DIR`. The
  specified mountpoint will only be used if the controller isn't mounted already.

### Fixed
- Fix connectivity monitor for WireGuard not disconnecting from a relay when connectivity is lost.
- Forward firewall errors to the GUI in the connecting state, instead of showing a generic message
  about failing to start the tunnel.

#### Windows
- Fix window flickering by disabling window animations.
- Fix WireGuard not connecting if IPv6 is disabled in the adapter or OS. `libwg` would time out
  waiting for an IPv6 interface to become available.

#### Android
- Fix Connect screen sometimes becoming unusually tall. This ended up causing the screen to be
  scrolled up and made the UI elements unable to be seen until the user scrolled down.
- Fix connect action from quick-settings tile or notification sometimes opening the UI instead of
  connecting.
- Fix notification sometimes not being dismissible.
- Fix toggle switch sometimes getting stuck.

#### Linux
- Fix `systemd-resolved` DNS management by not parsing `/etc/resolv.conf`.
- Fix issue where DNS configuration would not be reset when NetworkManager was used and the daemon
  was stopped ungracefully. This persisted after reboots.


## [2020.5] - 2020-06-25
### Added
- Add Korean, Polish and Thai languages to the desktop app.


## [2020.5-beta2] - 2020-06-16
### Added
#### Android
- Add buttons to buy credit and redeem voucher in Account screen.
- Show a notification banner warning when the account time will soon run out.

### Changed
- Send an ICMP reject message or TCP reset packet when blocking outgoing packets to prevent
  timeouts.

#### macOS
- Use `SCNetworkReachability` to help determine connectivity of host. Helps bring the app online
  faster when the computer wakes up from sleep.

#### Android
- Show the remaining account time in the Settings screen in days if it's less than 3 months.
- Prevent commands to connect or disconnect to be sent when the device is locked.
- Make all screens scrollable to better handle small screens and split-screen mode.

### Fixed
- Show both WireGuard and OpenVPN servers in location list when protocol is set to automatic on
  Linux and macOS.
- Fix missing in app notification about unsupported version.
- Prevent auto-connect on login if the account is out of time.
- Fix race that caused WireGuard key upload to fail which could cause the "too many keys" error and
  the tunnel to invalidly fall back to OpenVPN.

#### Android
- Fix crash when that happened sometimes when the app tried to start the daemon service on recent
  Android versions.
- Fix quitting the app sometimes failing.
- Fix WireGuard key status events being lost by the UI, causing stale information to be shown.
- Fix time left in account not showing in settings screen.
- Fix attempt to connect when the app doesn't have the VPN permission.
- Fix crash that happened sometimes when the WireGuard key was loaded too quickly.
- Fix crash when entering split-screen mode whilst on the Report a Problem screen.
- Fix invalid back stack history when connection to service is lost and the app returns to the
  launch screen.
- Fix app leaving settings screen when entering split-screen mode.
- Fix app sometimes leaving Welcome screen prematurely after creating an account.

#### Windows
- Fix race in network adapter monitor that could result in data corruption and crashes.
- Upgrade `miow` dependency to stop daemon from crashing when the management interface named pipes
  were accessed with `accesschk.exe` and some web browsers.
- Fix race that may rarely occur during install when obtaining the GUID of a newly created TAP
  adapter.

### Security
- Tighten the firewall rules that were allowing traffic to the relay server over the physical
  network interface. On Linux and macOS now only processes running under root are allowed to send
  traffic to this port and IP. On Windows only the Mullvad VPN binaries are allowed to send.
  This fixes audit ticket [`MUL-02-002`].

#### Windows
- Tighten the firewall rule allowing traffic on port 53 to the relay server IP on the physical
  interfaces if the VPN tunnel is established on port 53 to only allow UDP. This fixes
  audit ticket [`MUL-02-004`].
- Deny access to the management interface named pipe for the `NT AUTHORITY\NETWORK` group.
  This makes the named pipe no longer accessible under the `IPC$` network share.
  This fixes audit ticket [`MUL-02-007`].

#### Android
- Ignore touch events when another view is shown on top of the app in order to prevent tapjacking
  attacks. Fixes audit ticket [`MUL-02-003`].
- Prevent screens showing potentially sensitive data from being recorded. Fixes audit
  ticket [`MUL-02-003`].

[`MUL-02-002`]: audits/2020-06-12-cure53.md#identified-vulnerabilities
[`MUL-02-003`]: audits/2020-06-12-cure53.md#miscellaneous-issues
[`MUL-02-004`]: audits/2020-06-12-cure53.md#miscellaneous-issues
[`MUL-02-007`]: audits/2020-06-12-cure53.md#identified-vulnerabilities

## [2020.5-beta1] - 2020-05-18
### Added
- Add a new Let's Encrypt root certificate.

#### Android
- Add possibility to create account from the login screen.
- Add welcome screen for newly created accounts.
- Allow submitting voucher codes to add time to the account.
- Add Out Of Time screen for user to add more time to account once it expires.

### Changed
- Move location of the account data (including the WireGuard keys), so that it isn't lost when the
  system cache is cleaned.
- Rename "Block when disconnected" setting to "Always require VPN" and add additional explanation
  of the setting.
- Embed TLS certificates used for HTTPS into the binary rather than loading them from disk at
  runtime.
- Ignore case when setting the relay or bridge location in the CLI.
- Upgrade OpenVPN from 2.4.8 to 2.4.9 and the OpenSSL version it uses from 1.1.1d to 1.1.1g.
- Upgrade shadowsocks-rust to version 1.8.10.
- Always enable the beta program when running a beta version.
- Increase relay list download failure retry interval from 5 to 15 minutes. And from 5 seconds
  to 15 minutes for the WireGuard key rotation retry interval.

#### Android
- Adjust the minimum supported Android version to correctly reflect the supported versions decided
  in 2020.4-beta2. The app will now only install on Android 7 and later (API level 24).

### Fixed
#### Android
- Fix crash when leaving WireGuard Key screen while key is still verifying.
- Fix crash that sometimes happens right after some other unrelated crash.
- Fix app not connecting when pressing the notification or quick-settings tile when the service
  isn't running. It would previously just open the app UI and stay in the disconnected state.
- Fix crash when requesting to connect from notification or quick-settings tile.
- Fix version update notifications not appearing.
- Fix UI losing any settings updates that happen after leaving the app and then coming back.
- Fix account expiration date disappearing in some circumstances.
- Fix notification reappearing after quitting the application.
- Retry when fetching account expiration fails.


## [2020.4] - 2020-05-12
This release is identical to 2020.4-beta4


## [2020.4-beta4] - 2020-05-06
### Fixed
- Fix bogus or absent update notifications on the desktop app due to incorrect deserialization of a
  struct sent from the daemon.

#### Android
- App will now use packaged relay list if it's newer than the cached one.
- Fix relay list sort order.

#### Windows
- Remove all log files on uninstall. Clear install.log on upgrades.


## [2020.4-beta3] - 2020-04-29
### Added
- Add shell completions for the mullvad CLI. Installed for bash and zsh on Linux and zsh on macOS.

### Changed
- Downgrade to Electron 7 due to issues with tray icon in Electron 8.
- Use rustls instead of OpenSSL for TLS encryption to the API and GeoIP location service.

#### Windows
- When required, attempt to enable IPv6 for network adapters instead of failing.

#### Android
- Update the WireGuard Key screen so that it looks the same as on the desktop app. It is now reached
  through the Advanced settings screen.

### Fixed
- Enable IPv6 in WireGuard regardless of the specified MTU value, previously IPv6 was disabled if
  the MTU was below 1380.

#### Windows
- Improve offline detection logic.
- Enable missing IPv6 interface on the WireGuard TUN adapter when it has been disabled.

#### Android
- Change button colors on problem report no email confirmation dialog to match the desktop version.
- Fix crash when attempting to run app from the non-default location, such as the SD card or from a
  different user profile.

### Security
#### macOS
- Ship native Node modules unpacked to prevent malware checks by macOS on each run. The malware
  checks delayed app startup when "block when disconnected" was enabled and performed system network
  requests to Apple.

#### Android
- Fix failure to create tunnel when app is started with auto-connect enabled. This would sometimes
  lead to a traffic leak.


## [2020.4-beta2] - 2020-04-08
### Added
- Add possibility to create account in the desktop app.
- Add possibility to pay with voucher in the desktop app.

#### Android
- Add WireGuard MTU setting.

### Changed
- Allow `fc00::/7` instead of `fd00::/8` in the firewall when local network sharing is enabled.
  Should unblock all unique local addresses.
- Upgrade from Electron 7 to Electron 8.
- Formalize what operating system versions we support in the [readme](README.md). In practice
  this means dropped support for Android 5 and 6 and Fedora 28 and 29 right away, Ubuntu 16.04
  support will end as soon as Ubuntu 20.04 comes out.

#### Windows
- Windows 7 only: Address packet loss issues with OpenVPN on some systems by reverting the TAP
  adapter driver to an older NDIS 5 driver.


## [2020.4-beta1] - 2020-03-30
### Added
- Add signal handlers on Linux, macOS and Android to better log critical faults with the daemon.
- Add WireGuard MTU setting to desktop app.
- Add option to receive notifications about new beta releases.

#### Android
- Add option to enable auto-connecting behavior
- Include an initial relay list in the APK so that the app can connect to the VPN even if it fails
  to connect to the API after it is installed.
- Add a reconnect button to disconnect and connect again without closing the tunnel device to avoid
  leaking any data during the reconnection.
- Add quick settings tile to control the tunnel state.
- Enable IPv6 traffic through the tunnel.

### Changed
- Prefer WireGuard when tunnel protocol is set to _auto_ on Linux and MacOS.
- Wait for tunnel state machine to properly shut down, cleaning up the firewall properly on Windows
  during the daemon shutdown.
- Switch to new logo.
- Show better message when the app failed to block all connections after an error.

### Fixed
- Fix bug that could lead to Javascript error dialog to appear upon the desktop app termination.
- Fix rendering glitch in the map and improve the map's resource usage.

#### macOS
- Fix firewall rules to properly handle DNS requests over TCP when "Local network sharing" is
  disabled. Previously DNS requests over TCP would timeout.

#### Android
- Fix notification action button not working when requesting to connect the tunnel after being
  disconnected for a long time.
- Make the settings screen scrollable, so that the quit button is reachable on small screens.
- Fix connectivity listener leak causing possible battery usage increase.
- Fix crash that could sometimes happen when restarting the background service.
- Fix incorrect location information sometimes shown in main screen.

#### Windows
- Fix bug where failing to initialize the route manager could cause the daemon to get stuck in a
  blocked state. This only affected WireGuard.

### Security
- When upgrading or reinstalling while connected, exit the daemon in a blocking state to prevent
  unintended leaks. This only affects upgrades from this release.

#### Windows
- Fix issue in daemon where the `block_when_disconnected` setting was sometimes not honored when
  stopping the daemon. I.e. traffic could flow freely after the daemon was stopped.

#### Android
- Fix issue where IPv6 traffic could leak outside of the tunnel.


## [2020.3] - 2020-02-20
This release is identical to 2020.3-beta1


## [2020.3-beta1] - 2020-02-20
### Security
- Fix stack overflow caused by WireGuard key rotation timers. When the daemon crashed it was
  restarted automatically. But it did not connect (depending on settings), leaving a leak.


## [2020.2] - 2020-02-13
This release is identical to 2020.2-beta1


## [2020.2-beta1] - 2020-02-13
### Added
- Add reconnect button to the desktop app.
- Add monochrome option for the tray icon on Windows and Linux.
- Show OS notification when account is close to expiry on desktop platforms.
- Warn users running old app versions when creating problem report.

#### Android
- Add option to enable or disable local network sharing.
- Show account history in login fragment

### Changed
- Change project copyright and company name from Amagicom AB to Mullvad VPN AB
- Only reconnect when settings change if a relevant tunnel protocol is used.
- Adjust padding of tray icon on Windows and Linux to better match other icons.
- Change the zoomlevel of the map in the desktop app to make it less zoomed in.
- Bundle new API IP with the app (Old: 193.138.218.73, new: 193.138.218.78)

### Removed
- Remove city/country labels on map in the desktop app.

### Fixed
- Fix app sometimes getting stuck in connecting state when using WireGuard.

#### Android
- Fix crash when removing the service from foreground on Android versions below API level 24.
- Fix crash that happened in certain situations when retrieving the relay list.
- Fix crash caused by initialization race condition.

#### Windows
- Fix "exhausted namespace" installation error on some non-English systems.

### Security
- Stop DNS leak that could happen on all desktop platforms if "Local network sharing" was enabled
  and the device had a default DNS resolver on the local private network. The leak could happen
  during these states: While connecting, when blocked due to an error happening and when
  disconnected if the "block when disconnected" setting was enabled.
  This issue has been present on all previous versions of the app.

#### Windows
- Prevent DNS leak that could happen while connected if "Local network sharing" was enabled
  and the device had a default DNS resolver on the local private network. This issue was
  only present in the 2020.1 release.


## [2020.1] - 2020-02-10
This release is identical to 2020.1-beta1


## [2020.1-beta1] - 2020-02-05
### Added
- Add translations for Finnish and Danish.
- Copy WireGuard key when clicking on it.

#### Windows
- Sign all binaries in the app instead of just the installer.

### Changed
- Increase OpenVPN ping timeout from 20 to 25 seconds. Might make working tunnels disconnect
  a bit less frequently.
- Use traffic data from WireGuard to infer connectivity, instead of continuously pinging.
  Should improve stability of the connection and reduce power use.
- Update `wireguard-go` to `v0.0.20200121`
- Remove WireGuard keys from accounts when they are removed from the local account history.
- Upgrade from Electron 6 to Electron 7.
- Disable WireGuard protocol option if there's no WireGuard key.

#### Android
- Wait for traffic to be routed through the tunnel device before advertising blocked state.
- Connect automatically if `MullvadVpnService` is started with an intent which
  has the `android.net.VpnService` action. Effectively, this should enable
  _Always On_ behavior on Android versions where it's supported.
- Allow notification to be dismissed when the UI is not shown and the tunnel is disconnected.

#### Windows
- Use a branded TAP driver for OpenVPN to prevent conflicts with other software and solve issues
  related to driver upgrades. Also use the NDIS 6 driver on Windows 7.
- Be more aggressive when installing routes, in effect taking ownership of existing duplicate route
  entries. This allows the daemon to initialize properly even if a previous instance did not have a
  clean shutdown.

### Fixed
- Don't try to replace WireGuard key if account has too many keys already.
- Fix bogus update notification caused by an outdated cache.
- Fix layout issues when showing messages in WireGuard key view.
- Fix translation of "System default" after selecting "System default" in language settings.

#### Windows
- Fix regression due to which a TAP adapter issue was not given as the specific block reason when
  the tunnel could not be started.
- Fix occasional failure to shut down the old daemon process during installation by killing it if
  necessary.
- Make WireGuard work with IPv6 enabled even if there is no functioning TAP adapter for OpenVPN.
- Restart daemon when coming back from system hibernation with terminated user session, since
  it's perceived as a cold boot from the user's perspective, so the app should act accordingly.
- Change the optimization level for releases from the default value to `s`, as a temporary fix for
  the system service crashing on Windows for newer CPU models.

#### Android
- Fix notification message to not show `null` version when version check cache is stale right
  after an update.
- Fix `null` pointer exception when connectivity event intent has no network info.
- Fix fast loop trying to fetch location and preventing the device from sleeping. This should
  improve battery life in some cases.
- Fix crash when starting the app right after quitting it.
- Restart background service if it stops responding.
- Fix crash when VPN permission is revoked, either manually or by starting another VPN app.
- Fix crash caused by local JNI reference table overflow after running for a long time.
- Dismiss notification after service has stopped.
- Don't show missing connectivity error message in WireGuard key management screen if a
  reconnection is expected to happen.
- Fix showing new key as invalid immediately after regeneration.

#### Linux
- DNS management with static `/etc/resolv.conf` will now work even when no
  `/etc/resolv.conf` exists.

### Security
- Add automatic key rotation for WireGuard (every 7 days by default). This limits the potential
  for an attacker to correlate traffic with a public key and identity, and reduces the harm of
  software that might leak the private tunnel IP (since it is no longer fixed).

#### Windows
- Stop OpenVPN from loading `C:\etc\ssl\openssl.cnf` on start. This file was being loaded when an
  OpenVPN tunnel was being created. Any user could create the file, and the process loading it runs
  as the SYSTEM user. Since the config file allows loading arbitrary code, it was an attack vector
  allowing local unprivileged users to run code as SYSTEM.

#### macOS
- Limit macOS firewall rules to only allow UDP packets in the rules meant to enable being a DHCPv4
  *server* when local network sharing is enabled.


## [2019.10] - 2019-12-12
### Fixed
- Fix improved WireGuard port selection.

#### Windows
- Register 'NSI' service as a dependency of the daemon service.
- Set daemon service SID type as 'unrestricted'.
- Properly tear down routes after disconnecting from WireGuard relays.
- Fix bug that prohibited WireGuard from working over port 53.

### Security
#### Linux
- Stop [CVE-2019-14899](https://seclists.org/oss-sec/2019/q4/122) by dropping all packets destined
  for the tunnel IP coming in on some other interface than the tunnel.


## [2019.10-beta2] - 2019-12-05
### Added
- Add `mullvad relay set tunnel-protocol` subcommand to the CLI to specify what tunnel protocol
  to use.
- Add `mullvad reconnect` subcommand to the CLI to make the app pick a new server and reconnect.

#### Windows
- Full WireGuard support, GUI and CLI.
- Install Wintun driver that provides the WireGuard TUN adapter.
- Remove Mullvad TAP adapter on uninstall. Also remove the TAP driver if there are no other TAP
  adapters in the system.

#### Android
- Add connectivity status check. Stopping the app from sitting in a reconnect loop while the
  device is offline.

### Changed
- Notifications shown when connecting to a server include its location.
- Upgrade OpenVPN from 2.4.7 to 2.4.8.
- Upgrade OpenSSL from 1.1.1c to 1.1.1d.
- When using WireGuard without specifying a specific relay port, port 53 will be used after 2
  failed connection attempts for 2 out of 4 each successive connection attempts

#### Windows
- Use a larger icon in notifications on Windows 10.
- Only update DNS settings if updating would change the effective settings. This is a work-around
  to avoid invoking `netsh` unnecessarily and getting stuck in associated hangs.
- Don't restart the service immediately if it aborts several times in a row. Leave a window of ten
  minutes to allow for addressing the issue.
- Upgrade libsodium from 1.0.17 to 1.0.18.
- Upgrade NDIS 6 TAP driver from 9.21.2 to 9.24.2.

### Fixed
#### Linux
- Improve stability on Linux by using the routing netlink socket in its own thread.
- When trying to use `resolvconf` for managing DNS, the daemon will check if
  `dnsmasq` is running and misconfigured.
- Improve stability on Linux by simplifying route management code.

#### Windows
- Detect removal of the OpenVPN TAP adapter on reconnection attempts.
- Improve robustness in path environment variable logic in Windows installer. Handle the case
  where the registry value type is incorrectly set to be a regular string rather than an expandable
  string.
- Fix suspend and resume issues with OpenVPN by upgrading the TAP driver.
- Minor adjustment in online/offline detection logic. This change addresses misbehaving drivers
  that report the adapter flags incorrectly.

#### Android
- Don't try to fetch location when the app knows that it has no connectivity. This should reduce
  wake-ups (improving battery life) and also fix very large log files consuming storage space.
- Fix crash when a new version event is received while the app is in the main screen.

### Security
- Force OpenVPN to use TLS 1.2 or newer, and limit the TLS 1.3 ciphers to only the strongest ones.
  The Mullvad servers have never allowed any insecure ciphers, so this was not really a problem.
  Just one extra safety precaution.


## [2019.10-beta1] - 2019-11-06
This release is for Android only.

### Added
#### Android
- Use authenticated URLs to go to wireguard key page on website.
- WireGuard key fragment has been made more similar to its desktop counterpart.

### Fixed
- Fix bad file descriptor errors caused by sending a file descriptor between the daemon and the
  `wireguard-go` library.
- Recreate tun device after a fixed number of connection attempts on the same tun device. Breaks
  infinite reconnection loops on broken tun devices.


## [2019.9] - 2019-10-11
### Added
- Add ability to submit vouchers from the CLI.

#### Linux
- Add a symlink for `mullvad-problem-report` directly in `/usr/bin`. So the tool is available.

#### Windows
- Install the OpenVPN certificate to avoid the TAP adapter driver installation warning on
  Windows 8 and newer.

### Changed
#### Windows
- Rename the `problem-report` tool to `mullvad-problem-report`.

### Fixed
- Fix Norwegian (Bokmal) language detection.
- Fix missing localizations when formatting date and time in Norwegian (Bokmal).
- Use authenticated URL to go to account page from expired account view.

#### macOS
- Remove `mullvad` and `mullvad-problem-report` symlinks from `/usr/local/bin` on uninstall.


## [2019.9-beta1] - 2019-10-08
### Added
- Add ability to change the desktop GUI language from within Settings.
- Add ability to create new accounts from the CLI.

#### Windows
- Add CLI tools (the resource/ directory) to the system PATH.

#### macOS
- Notarize release builds with Apple. Making them run without warning on 10.15 Catalina.

#### Android
- Add settings button in launch and login screens. Making it possible to reach the problem report.
- Add support for Android 5.x Lollipop.
- Allow logging in without connectivity.

### Changed
- Account and WireGuard keys links in the App will now log the user in automatically.
- Update FAQ URL to `https://mullvad.net/help/tag/mullvad-app/`.

### Removed
- Remove support for `MULLVAD_LOCALE` environment variable.

#### Android
- Remove connect action button in notification when logged out.

### Fixed
- Fix `mullvad relay update` to trigger a relay list download even if the existing cache is new.
- Don't include problem-report arguments in error logging. Stops user email from ending up in the
  log file on error.
- Fix handling of tunnel file descriptor for WireGuard. Duplicating and closing it correctly.

#### Android
- Show WireGuard key age in local timezone instead of UTC.
- Android 6 and older: Fix notification button icons.
- Fix collapsing tunnel information causing tunnel out IP address information to be lost.
- Various stability fixes.

#### Windows
- More adjustments in online/offline detection logic. Should prevent more users from being stuck
  in the offline state. Should also make the app notice network disconnects faster.


## [2019.8] - 2019-09-23
This release is identical to 2019.8-beta1


## [2019.8-beta1] - 2019-09-19
### Added
- Add ability to replace the WireGuard key with a new one. Allows manual key rotation.
- Show age of currently set WireGuard key.
- Add bridge selection under "Select location" view, when the bridge mode is set to "On".

#### Android
- Initial support for the Android platform.

### Changed
- Decreased default MTU for WireGuard to 1380 to improve performance over 4G
- WireGuard key page now shows a label explaining why buttons are disabled when in a blocked state
- WireGuard key generation will try to replace old key if one exists.
- Show banner about new app versions only if current platform has changes in latest release.
- Don't make a GeoIP lookup by default in CLI status command. Add --location flag for enabling it.
- Sort relay locations and hostnames with natural sorting. Meaning `se10` will show up after `se2`.
- Show inactive relays as disabled instead of hiding them completely from location selection list.
- Upgrade Electron from version 4 to version 6.

#### Windows
- Change uninstaller registry key name from `Mullvad VPN` to a generated GUID.

### Fixed
- Fix old settings deserialization to allow migrating settings from versions older than 2019.6.
- Fix various small issues in GUI<->daemon communication.
- Make GUI WireGuard key verification resilient to failure.
- Fix issue where daemon would try and connect with UDP when the tunnel protocol is set to OpenVPN
  and the bridge mode is set to "On".
- Don't start ping monitor loop if first ping fails when checking WireGuard connection.
- Respect localization when sorting the relay locations list.

#### macOS
- Unregister the app properly from the OS when running the bundled `uninstall.sh` script.

#### Linux
- Fix bug in netlink parsing in offline detection code.

### Removed
#### Windows
- Removed logic that implemented monitoring and enforcement of DNS settings.


## [2019.7] - 2019-08-12
### Added
- Add more details to the block reason shown in GUI when the daemon fails to generate tunnel
  parameters.

### Fixed
- Check and adjust relay and bridge constraints when they are updated, so no incompatible
  combinations are used.
- Fix panic when running CLI "mullvad relay set custom" without any more arguments.


## [2019.7-beta1] - 2019-08-08
### Added
- Add new settings page for generating and verifying wireguard keys.
- Automatically generate and upload WireGuard keys on Linux and macOS.
- Allow activating and using WireGuard from the GUI under advanced settings on Linux and macOS.
- Add `factory-reset` CLI command for removing settings, logs and clearing the cache.

### Changed
- Upgrade OpenVPN from 2.4.6 to 2.4.7.
- Upgrade OpenSSL from 1.1.0h to 1.1.1c.
- Upgrade wireguard-go library to v0.0.20190805.
- Settings format updated to `v2`.

### Fixed
- Mark CLI `bridge set state` argument as required to avoid a crash.
- The VPN service on Windows will now be restarted when it crashes.
- Retry to connect when WireGuard tunnel fails due to a bad file descriptor.

#### Linux
- Improve resolv.conf based DNS management to detect changes to file.


## [2019.6] - 2019-07-15
### Added
- Add simplified Chinese translations.


## [2019.6-beta1] - 2019-07-08
### Added
- Add a switch to turn off system notifications under Preferences in the GUI.

#### Windows
- Add migration logic to restore lost settings after major Windows update.

#### macOS
- Add the Mullvad CLI frontend and problem report CLI tool to the PATH, so it can be
  run directly from a terminal.

### Fixed
- Fix the mix of traditional and simplified Chinese. Separating them to two locales and fall back
  to English where translations are missing.

#### Windows
- Adjust network interface checks in offline detection logic. Prevents the app from being stuck
  in the offline state when the computer is in fact online.

#### Linux
- Fix some netlink packet parsing error in DNS handling.
- Improve offline check so if it fails, it always fails as online.


## [2019.5] - 2019-06-17
### Added
- Add Norwegian translations.


## [2019.5-beta1] - 2019-06-13
### Added
- Add support for roaming between connections when using wireguard.
- Allow mDNS/discover to 239.255.255.251 when local network sharing is enabled. This change fixes
  the Wi-Fi calling via iPhone when both devices are on the same network.
- Allow incoming DHCPv4 requests and outgoing responses if allow local network is enabled. Enables
  being a DHCPv4 server.
- Add GUI translations for Italian, Japanese, Dutch, Portuguese, Russian and Turkish.
- Add missing GUI translations for Czech Republic, USA and UK in the select location view.
- Add translations for the current location displayed on the main screen in the GUI.
- Allow a subset of NDP (Router solicitation, router advertisement and redirects) in the firewall.
- Add automatic Shadowsocks bridge usage. Will automatically try to obfuscate the tunnel via
  Shadowsocks after a number of failed connection attempts.
- Automatically include frontend logs in problem report when ran from CLI.

#### Linux
- Add standard window decorations to the application window.

### Changed
- Relax the allow local network rules slightly. only checking either source or destination IP field
  instead of both. They are still unroutable.
- CLI commands that are just intermediate commands, and require another level of subcommands, will
  automatically print the available subcommands, instead of an error if none is given.

### Removed
- Remove the `help` subcommand in the CLI. Instead get help with the `--help` long flag.

### Fixed
- Stop allowing the wrong IPv6 net fe02::/16 in the firewall when allow local network was enabled.
  Instead allow the correct multicast nets ff02::/16 and ff05::/16.
- Fix the regression that allowed to get past the login screen using the invalid account token.
- Fix the GUI crash caused by a dereference of the already released remote object in Electron.

#### macOS
- Raise max number of open files for the daemon to 1024. Should prevent threads from panicking.
- Fix the visual defect that resulted in a semi-transparent grey line rendered above the window.

#### Windows
- Add better offline detection.

#### Linux
- Fix `systemd-resolved` detection by better checking `/etc/resolv.conf` symlinks.
- Improve detection of whether NetworkManager is the preferred DNS solution.


## [2019.4] - 2019-05-08
This release is identical to 2019.4-beta1


## [2019.4-beta1] - 2019-05-02
### Added
- When IPv6 is enabled, get both exit IP versions from am.i.mullvad.net and show.
- Add translations for country and city names in the relay list and map.

### Fixed
- Reset the tray icon padlock to the unsecured state when losing connectivity with the daemon.

#### Windows
- Increase timeout when updating DNS settings. Should make the DNS management fail less often.
- Use dynamic naming of TAP adapter to avoid collisions with existing adapters.
- On Windows Surface devices the keyboard now shows up correctly when selecting the account
  token input field.

### Security
#### Windows
- Make the firewall rules permanent until reboot, or until the daemon removes them. Should make
  the kill switch active even if the daemon dies unexpectedly.


## [2019.3] - 2019-04-02
### Fixed
#### Windows
- Correct dependencies on installer logger plugin to resolve installation issues on Windows 7/8.


## [2019.2] - 2019-03-28
### Removed
- Remove the Mullvad OpenVPN intermediate transition CA. Used when transitioning from the old to
  the new root CA. Now the app only bundles and trust the new Mullvad root CA valid until 2028.

### Fixed
- Read the relay list from cache only if it's newer than the version bundled in the app.


## [2019.2-beta1] - 2019-03-21
### Added
- Integrate initial Shadowsocks proxy support. Accessible via CLI.
- Add initial Wireguard support on macOS and Linux. Accessible via CLI.
- Improve "Out of time" view button leading to the account website by unlocking internet access
  before opening the browser
- Add translations for German, Spanish, French, Swedish, Chinese languages

### Fixed
- Fix the potential reconnect loop in GUI, triggered by the timeout when receiving
  the initial state of the daemon.
- Fix the bug which caused the account token history to remain stale after logout.
- Fix some notifications not appearing depending on how the window is shown and hidden while the
  tunnel state changes.
- Fix DNS when using IPv6.
- Fix the bug when the "Out of time" view remained visible, even when the app managed to reconnect
  the VPN tunnel after a successful credit top-up.
- Sort the relay location list alphabetically in the GUI.

#### Linux
- Fix startup failure when network device with a hardware address that's not a MAC address is
  present.

#### Windows
- Improve error handling related to DNS management at the time of establishing the tunnel.

### Changed
- Increase the timeout to the Mullvad API from 5 to 10 seconds.

#### Linux
- Increase `NetworkManager` DBus RPC timeout from 1 second to 3 seconds.
- Improve notification look by adding application name and icon.


## [2019.1] - 2019-01-29
This release is identical to 2019.1-beta1


## [2019.1-beta1] - 2019-01-25
### Added
- Handle "block when disconnected" extra kill-switch level in the GUI, showing the disconnected
  state as blocked when appropriate and also having a toggle switch for the setting in the Advanced
  Settings screen.
- Add a drop-down warning to notify the user when the account credits are running low.
- Allow the 169.254.0.0/16 private network in addition to the other networks allowed when local
  network sharing is enabled.
- Improve the confirmation dialog when submitting a bug report without an email specified.

#### macOS
- Add a monochromatic tray icon option for the GUI.

#### Linux
- Detect if the computer is offline. If so, don't sit in a reconnect loop, instead block and show
  an error message.
- Add a toggle switch to allow the app to start minimized on Linux, so that only the tray icon is
  initially visible.

### Changed
- Disable buttons and menus that open external links when the app knows that there is no internet
  connection.
- The auto-start and auto-connect toggles in the GUI have been reworked so that auto-connect
  configures the GUI to automatically connect when it starts and so that it will only auto-connect
  on boot when both settings are set.

### Fixed
- Stop GUI from glitching during the short reconnect state.
- Dismiss notifications automatically after four seconds in all platforms.
- Fix error printed from the CLI when issuing `relay update`.
- Fix relay list update interval. Should now handle sleep better.
- Prevent GUI from sending connect commands to the daemon every time it establishes a connection to
  it. Only send connect once (if auto-connect is enabled.)
- Prevent possible reconnect loop where the GUI would indefinitely reconnect to the daemon.
- Fix the bug which enabled users to return to the login view if they went to settings while
  logging in.
- Handle in the GUI, if something external changes the account token in the daemon. I.e. triggered
  by CLI unsetting or resetting it.

#### Linux
- Fix Debian package not upgrading properly due to a bug in the post-remove script.
- Wait for NetworkManager and systemd-resolved services to start before daemon starts on platforms
  with systemd and those two services. Prevents the daemon from using the wrong DNS API.

#### Windows
- Gracefully block when TAP adapter is missing or disabled, instead of retrying to connect.

### Security
#### Linux
- Poll netfilter to verify firewall rules were added correctly. On Ubuntu 14.04 netfilter did not
  return any error, but it also ignored the rules the daemon tried to add.


## [2018.6] - 2018-12-12
This release is identical to 2018.6-beta1


## [2018.6-beta1] - 2018-12-05
### Added
- CLI command `relay update` that triggers an update of the relay list in the daemon.
- Add extra level of kill-switch called "block when disconnected". Blocks all network traffic even
  in the disconnected state. Not activated by default and can be changed via the CLI subcommand
  `block-when-disconnected`.

#### macOS
- Detect if the computer is offline. If so, don't sit in a reconnect loop, instead block and show
  an error message.
- Add ability to debug firewall rules with the `TALPID_FIREWALL_DEBUG` variable.

#### Windows
- Install tray icon in visible part of the notification area.

### Changed
- Split DNS management from Firewall management to allow restoring DNS earlier and showing more
  detailed errors to users.

### Fixed
- Cancel pending system notifications when the app becomes visible.
- Transition to connected state after all routes are configured. Avoids problems with reaching the
  internet directly after the app says it's connected.
- Disable keep alive on API RPC requests. Should stop reuse of invalid sockets after tunnel state
  changes.

#### macOS
- Fix permissions on log dir so problem-report tool has permission to read daemon logs.

#### Windows
- Use proper app id in the registry. This avoids false-positives with certain anti-virus software.
- Handle sleep/resume events to quickly restore the tunnel when the machine wakes up.
- Add default route to fix NLA issues (Microsoft Store/Office/etc say the machine is offline).
- Update installer to not rely on WMI when enumerating network adapters.
- Increase timeout waiting for OpenVPN to shut down cleanly.
- Sign the bundled openvpn.exe binary. Should make some anti-virus software complain less.


## [2018.5] - 2018-11-15
### Changed
- Replace OpenVPN root CA certificate bundled with the app to the new Mullvad root CA.

### Fixed
#### Linux
- Improve packaging on RPM based distros by re-enabling the daemon after an upgrade


## [2018.5-beta1] - 2018-11-12
### Added
- Fall back and try to connect over TCP port 443 if protocol is set to automatic and two attempts
  with UDP fail in a row. If that also fails, alternate between UDP and TCP with random ports.
- Add new system and in-app notifications to inform the user when the app becomes outdated,
  unsupported or may have security issues.
- Allow the user to view the relay in/out IP address in the GUI.
- Add OpenVPN proxy support via CLI.
- Allow DHCPv6 in the firewall.

### Fixed
- Pick new random relay for each reconnect attempt instead of just retrying with the same one.
- Make the `problem-report` tool fall back to the bundled API IP if DNS resolution fails.

#### macOS
- Correctly backup and restore search domains and other DNS settings.

#### Linux
- Disable GPU acceleration on Linux to fix App on Ubuntu 14.04 and other older distributions.
- Improve DNS management detection. Evaluates which way the system handles DNS before each new
  VPN tunnel is established instead of only on computer boot.
- Set DNS search domain when using the systemd-resolved. Makes it work on Ubuntu 18.10.

#### Windows
- Fix crash on Windows 7 when closing installer.

### Security
#### Linux
- Block all traffic to DNS servers other than the correct one in the tunnel. Stops potential DNS
  leaks when "Local network sharing" was enabled and DNS management failed.


## [2018.4] - 2018-10-16
### Fixed
- Fix so changing the OpenVPN mssfix setting triggers setting up a new tunnel with the new setting.


## [2018.4-beta3] - 2018-10-12
### Fixed
- Place Mssfix setting inside scrollable area.
- Fix so mssfix can be unset. Previously emptying the textbox did nothing.

#### Linux
- The app will have its window resized correctly when display scaling settings are changed. This
  should also fix bad window behaviour on startup.
- Fixed systemd-resolved DNS management. Skip using it as the DNS manager if it's running in
  consumer mode.


## [2018.4-beta2] - 2018-10-08
### Added
- Allow configuration of OpenVPN mssfix option with GUI (under Advanced Settings).

#### Windows
- Monitor and enforce IPv6 DNS settings on network interfaces (previously IPv4-only).

#### Linux
- Add support for DNS configuration using systemd-resolved and NetworkManager.

### Changed
- Auto-hide scrollbars on macOS only, leaving them visible on other platforms.
- Instead of showing the public IP of the device in the UI, we show the hostname of the VPN server
  the app is connected to. Or nothing if not connected anywhere.
- Passing `--connect-timeout 30` to OpenVPN to decrease the time the daemon
  will wait until it tries to reconnect again in the case of a broken TCP connection.
- Increase timeout parameter to OpenVPN from 15 to 20 seconds. Should make active VPN tunnels drop
  less frequent when on unstable networks.
- Reduce the transparency of "blocking internet" banner to increase the text readability.
- Make the quit button visible without needing to scroll down in the settings view.

#### Linux
- Move CLI binary to `/usr/bin/` as to have the CLI binary in the user's `PATH` by default.

### Removed
- Remove `--comp-lzo` argument to OpenVPN. Disables any possibility of establishing a VPN tunnel
  with compression.

### Fixed
#### Windows
- Use different method for identifying network interfaces during installation. Should solve some
  installation errors.
- Properly restore DNS settings on network interfaces. Fixes issue #352.


## [2018.4-beta1] - 2018-10-01
### Added
- Allow packets to the fe80::/10 and fe02::/16 IPv6 networks when local network sharing is enabled.
  Should allow IPv6 over the LAN, and mDNS host discovery which in turn should allow Apple AirDrop
  and Handover among other IPv6 based LAN discovery services.

#### Linux
- Add support for DNS configuration using resolvconf.

### Changed
- Logging in no longer requires a connection with the Mullvad API server.
- Replace repeated `Disconnecting` followed by `Connecting` notifications with a single
  `Reconnecting` notification.

### Fixed
- Don't temporarily show the unsecured state in the GUI when the app is reconnecting or blocking.
- Periodically update list of relays in the GUI.
- Redact IPv6 address that start or end with double colons in problem reports.
- Improve tray icon response time by disabling the double click handling.

### Security
- Prevent Electron from executing/navigating to files being drag-and-dropped onto the app GUI. This
  fixes [MUL-01-001](./audits/2018-09-24-assured-cure53.md#miscellaneous-issues)


## [2018.3] - 2018-09-17
### Changed
#### macOS
- Move the CLI binary (`mullvad`) back into the `Resources/` directory. A bug caused the app to not
  be signed if it was placed in the app root directory.

### Security
#### Windows
- Lock the installation directory to `C:\Program Files\Mullvad VPN`. This prevents potential local
  privilege escalation by ensuring all binaries executed by the `SYSTEM` user, as part of the
  Mullvad system service, are stored where unprivileged users can't modify them. This fixes
  [MUL-01-004](./audits/2018-09-24-assured-cure53.md#identified-vulnerabilities).


## [2018.3-beta1] - 2018-09-13
### Added
- Add option to enable or disable IPv6 on the tunnel interface. It's disabled by default.
- Log panics in the daemon to the log file.
- Warn in the Settings screen if a new version is available.
- Add a "blocked" state in the app that blocks the entire network and shows a message about what
  went wrong. Then it waits for user action.
- Add support for Ubuntu 14.04 and other distributions that use the Upstart init system.
- Make scrollbar thumb draggable.
- Ability to expand cities with multiple servers and configure the app to use a specific server.
- Add firewall rules allowing traffic to the SSDP/WS-discover multicast IP, 239.255.255.250, if
  local area network sharing is activated. This allows discovery of devices using these protocols.

#### macOS
- Add uninstall script that can uninstall and remove all the files installed by the app.

#### Windows
- Extend uninstaller to also remove logs, cache and optionally settings.
- Add installation log (%PROGRAMDATA%\Mullvad VPN\install.log).

### Changed
- The "Buy more credit" button is changed to open a dedicated account login page instead of one
  having a create account form first.
- The CLI command to list relays is now shorter, `mullvad relay list` instead of
  `mullvad relay list locations`.
- Replace WebSockets with Unix domain sockets/Named pipes for IPC. The location
  of the socket can be controlled with `MULLVAD_RPC_SOCKET_PATH`.
- Update the relay list if it's out of date when the daemon starts.
- Move the CLI binary (`mullvad`) on macOS and Linux up one level, so it's installed directly into
  the app installation directory instead of the `resource` directory.

### Fixed
- Fix incorrect window position when using external display.
- Don't auto-connect the daemon on start if no account token is set. This prevents the daemon from
  blocking all internet if logging out from the app.

#### Linux
- The app window is now shown in its previous location, instead of at the center of the screen.
- Remove daemon log, cache and configuration directories during full uninstallation of the app.
- Restart the daemon automatically on upgrade.
- Fix systemd unit file to support older versions of systemd (e.g., in Debian 8).

#### macOS
- Fix edge cases when window's arrow appeared misaligned and pointed to the wrong menubar item.
- Make the pkg installer kill any running GUI process after installation is done. Prevents
  accidentally running an old GUI with a newer daemon.

#### Windows
- Failing to restore DNS settings on daemon start does not make the daemon exit with an error, just
  log the error and continue.


## [2018.2] - 2018-08-13
This release is identical to 2018.2-beta3


## [2018.2-beta3] - 2018-08-09
### Added
- Create a new UI log file for every UI execution session, and preserve the log from the previous
  session.
- Account token can be copied to the clipboard by clicking on it in the account settings screen.
- Automatically scroll to selected country/city in locations view.
- Show system notifications when connection state changes and the window is not visible.
- Add launch view displayed when connecting to system service.

### Changed
- Format the expiry date and time using the system locale.
- Account tokens are now required to have at least ten digits.

#### macOS
- Rename directories for settings, logs and cache from `mullvad-daemon` to `mullvad-vpn`.

#### Windows
- Use local user directory to store system service settings and GUI electron cache, instead of the
  roaming user directory.
- Where the system service would use `%LOCALAPPDATA%\Mullvad\Mullvad VPN\` it now just uses
  `%LOCALAPPDATA%\Mullvad VPN\`

### Fixed
- Ignore empty strings as redaction requests in the problem report tool, to avoid adding redacted
  markers between every character of the log message.
- Previously logged in users won't be going through login view when restarting the app, instead
  will be taken straight to main view.


## [2018.2-beta2] - 2018-07-18
### Added
- Bundle the root CA signing the API and only trust that single one, limiting
  trust to a single root CA
- Add a unique UUID to problem reports. Makes it easier for Mullvad support staff to find reports.
- Add "auto-connect" setting in daemon, and make it configurable from CLI. Determines if the daemon
  should secure the network and start establishing a tunnel directly when it starts on boot.
- Add "auto-connect" and "auto-start" options to the application preferences view.

#### Windows
- Include version information (meta data) in executables and DLLs.
- Include manifest in daemon so it always runs with administrator privileges.
- Add sidebar graphic in installer/uninstaller.

### Changed
- App now uses statically linked OpenSSL on all platforms.
- Add OpenVPN logs at the top of the problem report instead of middle, to aid support work.
- Lower per log size limit in the problem report to 128 kiB.
- Relay list is now updated periodically automatically, not only when the daemon starts.

#### Windows
- Rename tunnel interface to "Mullvad".
- Change tunnel interface metric for both IPv4 and IPv6.

### Fixed
- Disable account input when logging in.
- Keep the user input in problem report form while the app runs, or until the report is successfully
  submitted.

#### Windows
- Hide the app icon from taskbar.
- Autohide the main window on focus loss.
- Loosen up firewall rules to allow incoming requests on tunnel interface.
- Properly stop the service, announcing errors to the system, in the event of initialization or
  runtime error.


## [2018.2-beta1] - 2018-07-02
### Added
- Refresh account expiration when account view becomes visible.
- Add `tunnel` subcommand to manage tunnel specific options in the CLI.
- Add support for passing the `--mssfix` argument to OpenVPN tunnels.
- Add details to mullvad CLI interface error for when it doesn't trust the RPC file.
- Include the last two OpenVPN logs in problem reports instead of only the last.
- Prevent two instances of the daemon to run at the same time.
- Add CLI command for fetching latest app versions and verifies whether the running version is
  supported.
- Add `version` subcommand in the CLI to show information about current versions.
- Add a flag to daemon to print log entries to standard output without timestamps.
- Filter out and ignore DNS lookup results for api.mullvad.net that are bogus (private etc.)
- Bundle the Mullvad API IP address with the app and introduce a disk cache fallback method for
  when DNS resolution fails.
- Automatic rotation of the daemon log. The existing log is renamed to `daemon.old.log` on daemon
  startup.
- Add `status listen` subcommand in the CLI to continuously monitor the tunnel state.
- Log errors present in initialization sequence to the log file.

#### macOS
- Add colors to terminal output.
- Warn if daemon is running as a non-root user.
- Make the pkg installer uninstall any `<=2018.1` version of the app before installing itself.

### Changed
- Changed "Contact support" label to "Report a problem" in settings menu
- Change all occurrences of "MullvadVPN" into "Mullvad VPN", this affects
  paths and window captions etc.
- Improve account token hint to be the same length as an expected token.
- Update `problem-report` binary to automatically collect log files in predefined known Mullvad log
  directories.
- Replaced previously bundled OpenVPN 2.4.4 with statically linked 2.4.6 version containing
  Mullvad patches for faster connect and other improvements.
- Increase the OpenVPN receive and send buffers from 524288 to 1048576 bytes (1MiB).
- Make the log, cache, settings and RPC address directories configurable via the following
  environment variables: `MULLVAD_LOG_DIR`, `MULLVAD_CACHE_DIR`, `MULLVAD_SETTINGS_DIR` and
  `MULLVAD_RPC_ADDRESS_PATH`.

#### macOS
- The installer changed from dmg to pkg format.
- The daemon is installed as a launchd daemon and started on install and on boot.
- Move daemon logs to `/var/log/mullvad-daemon/`, settings to `/etc/mullvad-daemon/` and cache to
  `/var/root/Library/Caches/mullvad-daemon/`.

### Removed
- Remove the `shutdown` command from the CLI.

### Fixed
- Fix scroll flickering.
- Fix bug in account input field that advanced the cursor to the end regardless its prior position.
- Redact all 16 digit numbers from problem report logs. Extra safety against accidentally sending
  account numbers.
- Fix OpenVPN plugin search directory to be the installation directory.
- Reduce RPC timeout to Mullvad API server.
- Fix OpenVPN warning about usage of AES-256-CBC cipher.
- Fix "Out of time" screen status icon position.
- If necessary, create parent directories for RPC connection info file and tunnel log.
- Fix error message when attempting to login when the daemon isn't running .


## [2018.1] - 2018-03-01
### Changed
- Redact all account numbers in the account number history from problem reports instead of only the
  currently logged in one.

### Fixed
- Increase a timeout for problem report collection to fix a timeout error on slower machines.
- Fix a memory leak in the problem report collection routine.
- Fix an issue when viewing a problem report brought up a dialog to choose the application to open
  the file.


## [2018.1-beta10] - 2018-02-13
### Added
- Show the app version in the settings view.

### Changed
- Require confirmation when sending problem reports without an email address.

### Fixed
- Fix erroneous styles in the settings view.

### Security
- Update the CRL with newly revoked server certificates.


## [2018.1-beta9] - 2018-01-30
### Added
- Uses the https://am.i.mullvad.net/ service to figure out location and public IP of the device.
  The app then shows this information in the unsecured state.
- Argument to the daemon, `--resource-dir <path>`, that allows customizing where it will look for
  needed resource files.
- A very stylish map now indicates where you are connecting through.

### Fixed
- Fixed a bug where the problem report tool would redact some things in the logs which were not
  IPv6 addresses, but looked like ones.
- Show a better error message when api.mullvad.net is unreachable.
- Fix bug getting daemon state on frontend start instead of assuming it.


## [2018.1-beta8] - 2018-01-09
### Added
- "Allow LAN" setting that configures if the app should allow communication to the LAN (private
  networks: 10/8, 192.168/16 and 172.16/12) while the app is in the secured state.
- The app can now be used to connect to all our servers rather than a smaller subset. The list
  of servers is automatically updated when the app starts.
- The location selector now shows if the country or city has any active servers.

### Changed
- The tray icon now indicates whether the app is allowing traffic outside the tunnel or not. If the
  app blocks traffic because the tunnel is not connected the tray icon will indicate this with a
  green lock with a red dot.
- While connecting, a message telling the user that internet access is blocked is shown.
- Default to selecting servers in Sweden to increase the likelihood of a fast and stable connection.
- Scrollbars will automatically hide when not scrolling.

### Removed
- Remove the unsafe Camellia and Seed ciphers from the list of allowed OpenVPN ciphers.


## [2017.1-beta7] - 2017-12-13
### Added
- Buffer size and fast-io parameters to OpenVPN. Can double the speed on high latency connections.
- Download a list of our current servers on startup, instead of having a bundled list of servers in
  the app that does not receive updates.
- Backup account numbers in a file so that they are harder to lose.
- Include the OpenVPN log in the problem report. IP addresses and MAC addresses are redacted before
  the logs are sent.

### Fixed
- Hold off notifying the frontend of the 'unsecure' state until the VPN tunnel is actually
  completely disconnected.
- Show the VPN GUI on all macOS workspaces, not only the one where it was started.

### Changed
- Renamed daemon binary from `mullvadd` to `mullvad-daemon`.

### Security
- DNS leak found when using redirect firewall rules and a custom DNS forwarder. Replaced all of that
  with strict DNS blocking firewall rules and SystemConfiguration integration where DNS settings are
  injected to the operating system settings and constantly monitored for external changes.


## [2017.1-beta6] - 2017-11-09
### Added
- Possibility to shut down the daemon via an RPC call.
- Problem reports, for collecting and sending app logs to Mullvad support. This is fully opt-in
  and must be triggered by the user.
- Possibility to change between UDP and TCP as well as select port for OpenVPN to use.
- Possibility to copy the account number in the field where it's displayed in the GUI.

### Changed
- Escape shell arguments better in both backend daemon and GUI.
- Rename the macOS PF firewall anchor created by the program to "mullvad".
- Change settings format from toml to json. To enable storing more advanced settings types.

### Fixed
- Shut down the backend daemon when quitting the app from the GUI. It was previously kept alive.
- Sign the macOS binaries with SHA1 in addition to SHA256. Enables running on 10.9 and 10.10.


## [2017.1-beta5] - 2017-10-17
### Changed
- Upgrade the OpenVPN plugin to reduce risk of panics

### Fixed
- Change log level to reduce log file size
- Introduce minimum delay between failed VPN tunnel connections, to reduce load on the computer in
  special cases

### Security
- Authenticate RPC connections towards the backend
- Reject revoked server certificates

## [2017.1-beta4] - 2017-10-05
Nothing of interest

## [2017.1-beta3] - 2017-10-05
### Added
- Automatically secure connection on login

### Changed
- Upgrade JSON-RPC library for more stable communication to our account server
- Remove the auto-secure setting
- Show the destination country while securing the connection
- Clean up the server list

### Fixed
- No longer clear the account token input field when navigating to and from the settings
- Show the main UI window on start when the user is not logged in

## [2017.1-beta2] - 2017-09-27
### Added
- Support for removing the account number from the CLI.

### Changed
- Improved logging in the frontend in case of backend communication failure.

### Fixed
- Fix logout bug not removing the account number correctly.
- Don't show city and country in the frontend when tunnel is not connected.
- Don't try to automatically establish a tunnel from the frontend if the login failed.


## [2017.1-beta1] - 2017-09-27
### Added
- Initial closed beta release. Can set up a tunnel and protect against leaks on macOS.
