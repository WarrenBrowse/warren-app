# Client-rule fixtures

App-level rules that every Warren client implements once per platform, pinned
in one file each and replayed by every platform's own unit tests. The Rust
crates (`warren-forum`, `warren-product-env`) are the reference; the Kotlin,
TypeScript and Swift copies are fail-fast mirrors, and a mirror that disagrees
with a fixture fails its own platform's tests.

These files are app data, so unlike a `warren-vectors` vector they may name
the real product anchors (`connect.warrenbrowse.com`, the real deep-link
schemes). The wire itself (signed bytes, the broker's exact answers) is the
Tier A vector `vectors/forum_login_v1.json`, replayed by
`warren-forum/src/forum_login_vector_tests.rs` and by warren-connect.

A fixture is written against the behaviour at HEAD. Changing a rule means
changing the fixture and every reader in the same commit; a reader must never
be loosened to pass. Where a platform still diverges, the case carries a
`skip` list naming that platform, and the platform's reader skips the case;
every lot that closes a divergence removes its entry. An empty `skip`
everywhere is the definition of parity.

## Readers

| fixture | Rust | Android (JVM) | desktop (vitest) | iOS |
|---|---|---|---|---|
| `forum_link.json` login cases | `warren-forum/tests/client_rules.rs` (sid shape, host allowlist, status and cancel URLs; the URL-level classes have no Rust parser yet) | `ForumLoginLinkTest` (`classifyForumLoginLink`, the full class vocabulary) | `forum-login.spec.ts` (`parseForumLoginUrl`, accept or reject only: desktop has no rejection classes) | `WarrenForumLinkTests` (`WarrenForumLinks.classify`, the full class vocabulary; the scheme comes from the Rust table through `WarrenProductAnchors`) |
| `forum_link.json` attach cases | `warren-forum/tests/client_rules.rs` (sid/host/topic rules, status and cancel URLs, the pre-topic body; the URL-level classes have no Rust parser yet) | `ForumAttachLinkTest` (`classifyForumAttachLink`, the full class vocabulary) | `forum-login.spec.ts` (`parseForumAttachUrl`) | `WarrenForumLinkTests` (`WarrenForumLinks.classifyAttach`, the full class vocabulary) |
| `forum_link.json` sign-in codes | `warren-forum/tests/client_rules.rs` (`normalize_sign_in_code`; the crate has no code-to-link builder, so `sign_in_code_cross_device` has no Rust reader) | `ForumLoginLinkTest` (`normalizeForumSignInCode`, `forumLoginLinkFromCode` incl. `sign_in_code_cross_device`) | `forum-login.spec.ts` (`normalizeForumSignInCode`, `forumLoginRequestFromCode` incl. `sign_in_code_cross_device`) | `WarrenForumLinkTests` (`WarrenForumLinks.normalizeSignInCode`, `linkFromCode` incl. `sign_in_code_cross_device`) |
| `forum_link.json` `allowed_hosts`, `schemes`, `pending_ttl_secs` | `client_rules.rs` (hosts, schemes against `product_env.json`) | `ForumLoginLinkTest` (host, login TTL), `ProductEnvBuildConfigTest` (scheme) | `forum-login.spec.ts` (hosts, both TTLs), `product-env.spec.ts` (schemes) | `WarrenForumLinkTests` (hosts, schemes against `product_env.json` and the compiled table) |
| `forum_outcomes.json` login | `client_rules.rs` (`outcome_for_response`, `envelope`, the `completion` through its accessors); `forum_login_v2_vector_tests.rs` replays the vector's answers the cases are built from | `ForumLoginOutcomeTest` (decodes `envelope`; `terminal_kinds` through `isTerminalOutcome`) | `forum-login.spec.ts` (`resultForProviderResponse`, `parseForumIdentityResponse`; `terminal_kinds` through `isTerminalForumLoginResult`) | `WarrenForumLoginOutcomeTests` (decodes `envelope`, the client-side failures; `terminal_kinds` through `isTerminal`) |
| `forum_outcomes.json` login completion | none (how the sid reached the app is a platform fact the crate never sees; the crate's half is the `completion` of the login cases) | `ForumLoginCompletionTest` (every case's `envelope` through `parseForumLoginOutcome`, then `forumCompletionPlan`; `code_lifetime_secs` against `FORUM_LOGIN_CODE_LIFETIME_MILLIS`) | `forum-login.spec.ts` (`parseForumLoginCompletion` over every login case, `forumCompletionPlan` over every completion case from the answer's `body`, `code_lifetime_secs` against `FORUM_LOGIN_CODE_LIFETIME_MS`) | `WarrenForumLinkTests` (every case's `envelope` through `WarrenAccountClient.forumLoginOutcome`, then `WarrenForumLinks.completionPlan`; `code_lifetime_secs` against `codeLifetime`) |
| `forum_outcomes.json` report | `client_rules.rs` (`report_outcome_for_response`, `report_envelope`) | `ReportOutcomeTest` (decodes `envelope`) | `forum-report.spec.ts` (`forumReportResultForResponse`, the `expect` column: kind, topic, trusted URL, logs, identity) | none |
| `forum_outcomes.json` attach | `client_rules.rs` (`attach_outcome_for_response`, `attach_envelope`, the client-side failures, `max_log_gz_bytes` against `MAX_LOG_GZ_BYTES`) | `WarrenForumAttachUseCaseTest` (decodes `envelope`, the client-side failures; `terminal_kinds` through `isTerminalAttachOutcome`; `max_log_gz_bytes` against `WarrenSupportReporterImpl.MAX_LOG_GZ_BYTES`) | none (the desktop maps the answers in `main/forum-attach.ts`, which has no fixture reader yet; its `MAX_LOG_GZ_BYTES` is still its own copy) | `WarrenForumAttachOutcomeTests` (decodes `envelope`, the client-side failures; `terminal_kinds` through `isTerminal`), `WarrenForumAttachUploadTests` (`max_log_gz_bytes` against the FFI's `warren_forum_max_log_gz_bytes`); both run in the non-hosted bundle |
| `product_env.json` | `warren-product-env/tests/client_rules.rs` (every column, and `ProductEnv::anchors_json()` equals the row), `warren-product-env/tests/platform_lockstep.rs` (`product-env.ts`, `tasks/distribution.cjs`, `android/app/build.gradle.kts` and `ios/Configurations/ProductEnv.xcconfig` read as text and held to the crate, and the iOS `Info.plist` URL scheme held to the xcconfig selector), `warren-forum` `client_rules.rs` (connect host, forum origin) | `ProductEnvBuildConfigTest` (`BuildConfig` of the running flavor against the row, and against the row decoded as the native table `WarrenJni.productAnchorsJson()` returns; `testAllUnitTests` runs the **prod flavor only**, so the beta and staging rows are covered by `platform_lockstep.rs` alone); `ProductAnchorsJniTest` (instrumented, the real native table against `BuildConfig`) | `product-env.spec.ts` (`product-env.ts`, `tasks/distribution.cjs`, the `urls.forum` origin) | `WarrenProductAnchorsTests` (the live table `warren_product_anchors()` returns against the row of the compiled environment, and every row through the Swift decoder) |
| `forum_preflight.json` | none (the verdict reads a platform tunnel type, so the crate has no reader) | `ForumPreflightFixtureTest` (`ForumPreflight.of` over `WarrenConnectedInfo`), plus `ForumPreflightTest` for the states only this platform has | none (the desktop daemon owns its own connection state and files no forum request of its own) | `WarrenForumPreflightTests` (`WarrenForumPreflight.verdict(for:)` over `TunnelState`, plus its own platform-only states) |
| `incident_reports.json` | `mullvad-daemon` `warren_report_budget.rs` (the two budget constants, which the storm outcomes are a pure function of), `warren-jni` `incidents.rs` (every storm replayed through the Android copy of the bucket, and the exit-down reason code through the payload builder) | none (the reports are built and sent in Rust) | none (the daemon is the desktop's engine) | none (no incident reports on iOS yet) |
| `forum_activity.json` | none (the digest's signature and freshness are `warren-forum`'s; how one user's badge is read out of it is per platform) | `ForumActivityFixtureTest` (`unreadForSlot`, `unreadLabel`, `forumHeaderButton`, `showsForumActivity`, `forumActivityWording`, and every monitor storm through `ForumActivityMonitor`) | `forum-activity-client-rules.spec.ts` (the same six, and the storms through `main/forum-activity-monitor.ts`) | `WarrenForumActivityTests` (`WarrenForumActivity` and the storms through `WarrenForumActivityMonitor`) |
| `tall_script_languages.json` | none (text is laid out per platform) | `LineSpacingTest` (`WarrenLineSpacing.tallScriptLanguages` and `WarrenLineSpacing.of` over every case; the styles of `HomeTextStyles` and `warrenMaterial3Typography` in grown lines); the instrumented `TallScriptLinesTest` measures every shipped language on a device | none (the desktop sets CSS line boxes, which a mark overflows without moving the next line; Burmese measured clear on 2026-12-10) | `WarrenFontsTests` (`WarrenTextFace.tallScriptLanguages` and `WarrenTextFace.of` over every case; the shipped localizations measured against the system's own line pitch) |
| `store_website_links.json` | none (links are opened per platform) | `StoreWebsiteLinkTest` (`appendHideNavOnPlayBuild` over every case, on the Play build and off it); `WebsiteLinkTest` in `:test:arch` holds every link a screen opens to `MainActivity.startActivity`, which applies it | none (no store distributes the desktop app) | `WarrenWebsitePageTests` (`WarrenWebsitePage.link` over every case, on the App Store build and off it; every screen reaches the site through `WarrenWebsitePage`) |
| `scenery_framing.json` | none (the hero is drawn per platform, so no crate computes this) | `SceneryFramingFixtureTest` (`SceneryFraming.frame` over every case, the span bounds, `SceneryFraming.span` against the `skyFraming` column of the generated scenery table, `thumbnailTopRow`) | `scenery-framing.spec.ts` (`frameScenery` over every case, the span bounds, `framingSpan` against the `framing` column of `scenery.json`, `thumbnailTopRow`) | `SceneryFramingTests` (`SceneryFraming.frame` over every case in points, the span bounds, the `framings` rows and `feather_rows`, `SceneryViewController.framingSpan` against the generated `framing` column of `scenery.json`, `thumbnailTopRow`) |

The exit choice has its vector in the contract sibling rather than here:
`warren-contract/warren-discovery/tests/fixtures/exit_pick.json` pins
`pick_exit` (highest weight, ties on the smallest exit id) and `pick_entry`
(the client's continent first). Its readers in this repo: Rust
`mullvad-daemon` (`exit_vectors_replay_through_the_one_hop_selection`,
`entry_vectors_replay_through_the_pair_ranking`, the daemon's own selection
path) and `warren-jni` (`exit_vectors_replay_through_the_jni_contract`, the
JSON the `resolveExitPin` export carries); Android JVM
`JniExitPinResolverTest` (the request and answer bytes, twinned with the Rust
`the_json_contract_*` tests) and the instrumented `ExitPinJniTest` (the vector
through the real library, the file riding the test APK as an asset). Desktop
has no reader of its own: the daemon is its engine. iOS `select_one_hop`
calls the same `pick_exit`.

The vitest readers run on the Node-only desktop CI machine and must stay free
of cargo and Electron; the Rust readers run in `warren-checks.yml`; the JVM
readers in `android-checks.yml`. A change under `fixtures/client-rules/`
triggers all three. The Swift readers run in the `WarrenVPNCI` test plan
(`ios-checks.yml`, on push and PR) and read the fixture directory from
the checkout through the simulator; run them locally with
`xcodebuild -project ios/WarrenVPN.xcodeproj -scheme WarrenVPN -testPlan WarrenVPNCI -destination 'platform=iOS Simulator,name=iPhone 17' test`.

## Skip lists in force

| fixture | case | skipped | why |
|---|---|---|---|
| `forum_link.json` | `no_data` | desktop, ios | an Android intent can carry no data; the desktop is handed argv strings and iOS a URL, so the input does not exist there |
| `forum_preflight.json` | `failed_released` | ios | a tunnel that failed and released the traffic is an Android state; the iOS packet tunnel enters the blocked state instead, which is the `blocking` case |

## Schema

Every file carries a `_comment`, a `version` (bumped when a field changes
meaning, never when a case is added) and free-form `_comment` fields on cases,
which readers ignore. A case may carry `"skip": ["desktop", "android", "ios",
"rust"]`.

### `forum_link.json`

- `schemes`: `{env: scheme}`, the deep-link scheme per `WARREN_PRODUCT_ENV`,
  equal to `product_env.json`'s `deep_link_scheme` column.
- `allowed_hosts`: the connect hosts a deep link may name.
- `pending_ttl_secs`: `{login, attach}`, how long a received link stays
  answerable before the client drops it (the broker's own session lifetimes).
- `login_cases[]`: `{name, url, expected_scheme, expect, skip?}` where `url`
  is the raw link (or `null` for no data at all), `expected_scheme` the scheme
  the build under test registers, and `expect` one of
  `{"accepted": {sid, host, cross_device}}` or `{"rejected": <class>}`.
  A reader with rejection classes asserts the class; one without asserts the
  rejection. Classes: `no-data`, `not-a-uri`, `wrong-scheme:<scheme>`,
  `wrong-action`, `missing-sid`, `missing-host`, `bad-sid-shape`,
  `host-not-allowlisted`.
- `attach_cases[]`: same shape for `<scheme>://attach-logs?sid&topic&host`,
  with `accepted` carrying `{sid, host, topic_id}`; extra classes
  `missing-topic` and `bad-topic` (a topic id is a decimal integer that fits
  in a JavaScript safe integer, and `0` is the pre-topic variant).
- `sign_in_code_cases[]`: `{name, typed, expect}`, the sid a typed sign-in
  code stands for, or `null` when it is refused.
- `sign_in_code_cross_device`: whether the link a typed code stands for
  carries the cross-device consent prompt. `true`: a typed code arrives with
  no link and no `xd`, so the app cannot tell one the user read off this
  screen from one an attacker sent them, and only that prompt says approving
  signs in whoever sent the code.

### `forum_outcomes.json`

- `login.sid`: the session every login case answers. A reader passes it to its
  parser, which drops a handoff URL naming any other session and keeps the
  code (version 2).
- `login.cases[]`: `{name, status, body, expect, envelope, skip?}`. `status`
  and `body` are the broker's answer to `POST /v1/forum/login`; `expect` is
  `{kind, handle?, notify_slot?, completion?, reason?}` with `kind` in
  `login._kinds` (`failed` carries `reason`, `http-<status>` for an HTTP-born
  failure); `completion` is `{code, handoff_url?}`, what a bound approval
  hands back once validated (warren-connect `docs/FORUM-LOGIN-V2.md`: six
  ASCII digits, and a handoff URL of exactly
  `https://<connect host>/handoff#sid=<login.sid>&code=<the code>`, dropped on
  its own when it is anything else); `envelope` is the exact JSON
  the shared crate hands the mobile decoders.
- `login.terminal_kinds`: the outcomes after which the pending link is spent
  and the prompt must not offer a retry.
- `login.client_side_failures.cases[]`: `{name, reason, envelope}`, the
  failures that never reached the broker.
- `login.completion`: which screen an approved login leads to.
  `cases[]` are `{name, approach, answer, expect}`: `approach` in
  `approaches` (`same-device-link` a deep link without `xd`,
  `cross-device-link` the QR's `xd=1` link, `typed-code` a sign-in code typed
  under Settings), `answer` the name of a `login.cases` entry (its `body` for
  a reader of the HTTP answer, its `envelope` for a reader of the FFI
  envelope), `expect` `{screen, handoff}` with `screen` in `screens`
  (`returned-to-browser` without a completion, `finishing-in-browser`,
  `show-code`, and `show-code-relayed` for a same-device link answered
  without a handoff, which is the answer to a QR's id reaching the app with
  its `xd=1` stripped) and `handoff` in `handoffs` (`open-at-once`,
  `on-button`, `never`). `code_lifetime_secs` is how long after the answer a client may
  still show the code (the session's own lifetime).
- `report.cases[]`: same shape for `POST /v1/forum/report`; `expect` is
  `{kind, topic_id?, topic_url?, logs?, handle?, notify_slot?, reason?}` with
  `kind` in `report._kinds`. A `topic_url` of `null` means the topic is shown
  without a link (the envelope carries no `topic_url`; the Kotlin decoder reads
  it as the empty string).
- `report.client_side_failures.cases[]`: as for login.
- `attach.cases[]`: same shape for `POST /v1/forum/attach-logs`; `expect` is
  `{kind, reason?}` with `kind` in `attach._kinds`. The two successes
  (`attached` for a topic, `received` for a pre-topic session) are one kind:
  the client has nothing else to do either way.
- `attach.max_log_gz_bytes`: the largest gzipped report a client sends, the
  shared crate's `MAX_LOG_GZ_BYTES` (the broker's base64 field cap in bytes);
  every platform's size gate is held to it.
- `attach.terminal_kinds`: the outcomes after which Approve is disarmed. A
  terminal outcome other than `expired` leaves the session pending on the
  broker, so leaving the prompt still cancels it.
- `attach.client_side_failures.cases[]`: as for login.

### `forum_preflight.json`

Whether a wallet-signed forum request may leave the device now, from the
tunnel's state alone. The POST rides a socket that bypasses the tunnel, but
the broker's host name is still resolved by the system resolver, which no
protector covers, so a tunnel between states swallows the lookup.

- `_verdicts` and `_classes`: the vocabulary, `proceed` or `defer` with one of
  `connecting`, `reconnecting`, `disconnecting`, `blocking`. A deferral names
  the class and nothing else: it reaches a log and a bug report.
- `cases[]`: `{name, tunnel, expect, skip?}` where `tunnel` is the
  platform-neutral state name each reader maps onto its own type
  (`disconnected`, `connected`, `connecting`, `reconnecting`, `disconnecting`,
  `disconnecting_to_reconnect`, `blocking`, `failed_released`) and `expect` is
  `{verdict, class?}`. A state only one platform has stays out of the file and
  is covered by that platform's own test.

### `store_website_links.json`

The links a store build opens to the website (the Play build, the App Store
build) carry the marker the website reads in its `src/app.html` to paint none
of its chrome, which links the pricing page.

- `marker`: the query parameter, `hide_nav`.
- `cases[]`: `{name, url, store_build}`, where `store_build` is what a store
  build opens for `url`. Every reader also holds every `url` unchanged on a
  build outside the stores. A link is the website's when its scheme is http or
  https and its host is `warren.ro` or one of its subdomains; the marker ends
  the query, before any fragment, and is never added twice.

### `tall_script_languages.json`

The languages whose marks stack further above and below the letters than
the design's Instrument Sans leaves room for, and which every client sets on
lines as tall as their script. iOS sets them in the system text-style face,
the only one it grows the line for; Android drops the design's fixed line
heights so that its fallback line spacing applies.

- `languages`: the primary subtags, lowercase.
- `cases[]`: `{tag, tall}`, a BCP 47 tag and whether it is set on taller
  lines. A language is matched on its primary subtag, whatever region or
  script follows it.

### `product_env.json`

- `environments`: `{env: row}` for `prod`, `staging` and `beta`, each row
  `{name, api_url, api_host, desktop_update_url, display_name,
  unix_product_dir, application_id, deep_link_scheme, connect_host,
  forum_public_url, download_url}`. `application_id` is both the Electron
  `appId` and the Android `applicationId`; `connect_host` and
  `forum_public_url` are the same in every row today because one broker and
  one forum serve all three stacks. `download_url` is the download page of the
  channel's website, which the update banner opens: a beta build that sent its
  users to the production page offered them the other channel (forum topic
  204). Staging has no website and points at the beta page.
