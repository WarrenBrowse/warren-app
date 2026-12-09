package com.warrenbrowse.vpn.jni

import android.net.VpnService

// Kotlin facade over the `warren-jni` Rust library.
//
// All external functions resolve to symbols of the form
// `Java_com_warrenbrowse_vpn_jni_WarrenJni_<name>` exported by
// `libwarren_jni.so` (cf. `warren-jni/src/lib.rs`).
object WarrenJni {
    init {
        System.loadLibrary("warren_jni")
    }

    /**
     * Initialise the Rust-side logger + shared tokio runtime. Must be called once during process
     * startup (typically from `WarrenApplication.onCreate`).
     */
    external fun initLogger(filesDirectory: String)

    /**
     * The per-environment product anchors compiled into the native library (the Rust
     * `warren-product-env` crate) as one JSON object, decoded by
     * [com.warrenbrowse.vpn.app.product.ProductAnchors]: the scheme, the application id, the API
     * host, the connect host and the forum origin of the environment `libwarren_jni.so` was built
     * for. Pure: needs neither [initLogger] nor the runtime.
     */
    external fun productAnchorsJson(): String

    // -- BIP39 mnemonic + Ed25519 wallet -----------------------------------
    //
    // Backed by warren-identity (`warren-jni/src/wallet.rs`). The three
    // primitives are stateless: the mnemonic is passed in per signing call
    // rather than cached in JNI memory, so the secret never lives in the
    // Rust process beyond the call boundary. Kotlin owns the
    // Keystore-encrypted persistence (wallet feature module).

    /** Draw the English BIP39 phrase of a new wallet, at the engine's new-wallet length. */
    external fun generateMnemonic(): String

    /**
     * Parse `mnemonic` and return the derived Ed25519 public key (32 raw bytes). Throws a Java
     * exception if the mnemonic is malformed.
     */
    external fun importMnemonic(mnemonic: String): ByteArray

    /**
     * Convenience wrapper: return the wallet identity directly as a Warren SS58 address (a `wb…`
     * string, 47-49 chars), ready for the `X-Warren-PubKey` header. Saves Kotlin from a
     * bytes-to-address round-trip when only the SS58 form is needed.
     */
    external fun mnemonicPubkeySs58(mnemonic: String): String

    /**
     * Whether [word] is a word of any of the ten BIP-39 wordlists after NFKD, the rule the
     * engine's phrase reader applies. An import screen asks it for each completed word, so a
     * misspelling shows before the phrase is sent. Never log the word.
     */
    external fun isPhraseWord(word: String): Boolean

    /**
     * Ed25519-sign `canonicalMessage` with the key derived from `mnemonic`. Returns a 64-byte
     * signature suitable for the `X-Warren-Signature` header (cf. warren-identity
     * `auth::canonical_message`).
     *
     * Prefer [signCanonicalRequest] for actual API authentication: it builds the canonical byte
     * format from the 5 `X-Warren-*` fields in Rust, keeping wire-format ownership single-source.
     */
    external fun signRequest(mnemonic: String, canonicalMessage: ByteArray): ByteArray

    /**
     * Build the canonical message from the 5 `X-Warren-*` request fields and Ed25519-sign it with
     * the key derived from `mnemonic`. Returns a 64-byte signature.
     *
     * @param method HTTP verb, uppercase (`"GET"`, `"POST"`, ...)
     * @param path URL path with leading `/` (no host)
     * @param timestamp Unix epoch seconds (rejected if negative)
     * @param nonceHex 16-byte random nonce, hex-encoded (no `0x`)
     * @param bodyHashHex SHA-256 of the request body, hex-encoded (empty-string SHA-256 for GET /
     *   empty body)
     */
    external fun signCanonicalRequest(
        mnemonic: String,
        method: String,
        path: String,
        timestamp: Long,
        nonceHex: String,
        bodyHashHex: String,
    ): ByteArray

    /**
     * Sign and submit a forum-login challenge for `sid` to the connect `host` (`POST
     * /v1/forum/login`), mirroring the desktop daemon's SignForumLogin plus its POST. Everything
     * wire-sensitive happens in Rust: the canonical body `{"sid":"<sid>"}`, the four `X-Warren-*`
     * headers, a fresh timestamp and random nonce, and the HTTPS POST itself. Only `sid` and `host`
     * cross the boundary, so the wallet signature never surfaces to Kotlin. `host` is checked
     * against a hard allowlist in Rust so a hostile deep link cannot redirect the signed request.
     *
     * Before signing, Rust reads the session's status once: the `Date` of that answer corrects a
     * device clock the server would otherwise refuse, and a session already gone is reported
     * without spending a signature.
     *
     * Returns a JSON string (`warren_forum::envelope`):
     * - `{"ok":true}` when the provider accepted the login, with `handle` and `notify_slot` when
     *   the body carried the forum identity
     * - `{"ok":false,"error":"subscription-required"}` when the wallet has never subscribed
     *   (HTTP 403)
     * - `{"ok":false,"error":"clock-skew"}` when the provider refused the signature for a device
     *   clock outside its window
     * - `{"ok":false,"error":"expired"}` when the session is gone
     * - `{"ok":false,"error":"error","reason":"<class>"}` on any other failure (`runtime`, `build`,
     *   `transport`, `http-<status>`)
     *
     * Blocks on a network POST, so it must be invoked off the main thread. Never log the mnemonic
     * or the sid (no-log).
     *
     * @param sid 32 lowercase hex chars (validated in Rust; rejected otherwise)
     * @param host connect host from the deep link (allowlisted in Rust)
     */
    external fun forumLogin(mnemonic: String, sid: String, host: String): String

    /**
     * Best-effort notify the connect `host` that the user declined the forum login for `sid` (`POST
     * /v1/session/<sid>/cancel`), so the waiting browser page unblocks instead of polling to
     * timeout. Unsigned (no wallet material); failures are ignored (the server session expires in 5
     * min). Blocks on a network POST, so it must be invoked off the main thread.
     */
    external fun forumLoginCancel(sid: String, host: String)

    /**
     * Sign and submit the attach-logs upload (`POST /v1/forum/attach-logs`) for the forum's
     * "attach your logs" page in Rust: `sid` and `host` from the deep link, `topicId` the topic the
     * logs join (0 for a pre-topic session, where the report is still being composed), `logGz` the
     * gzipped redacted problem report. The body is serialised once in Rust, signed, and sent under
     * the body-sized upload deadline; only the link and the gzip cross the boundary. Returns the
     * envelope of `warren_jni::forum::attach_envelope`: `{"ok":true}` when attached or parked,
     * `{"ok":false,"error":"not-author"|"expired"|"too-large"|"clock-skew"|"server-error"}`, or
     * `{"ok":false,"error":"error","reason":"<class>"}`. Blocks on a network POST, so it must be
     * invoked off the main thread. Never log the mnemonic or the sid (no-log).
     */
    external fun forumAttachLogs(
        mnemonic: String,
        sid: String,
        topicId: Long,
        host: String,
        logGz: ByteArray,
    ): String

    /**
     * Best-effort notify the connect `host` that the user declined to attach the logs for `sid`
     * (`POST /v1/attach/<sid>/cancel`), so the waiting forum page shows "cancelled" instead of
     * polling to its timeout. Unsigned; failures are ignored (the session expires in 30 min).
     * Blocks on a network POST, so it must be invoked off the main thread.
     */
    external fun forumAttachCancel(sid: String, host: String)

    /**
     * Places a session id typed by hand before any consent is raised: the login status read
     * first, the attach status read only when the login one answers 404, the attach meta only
     * when that one is pending (it names the topic the code cannot carry). Returns
     * `{"kind":"login"|"gone"|"unknown"}` or `{"kind":"attach","topic_id":N}` with 0 for a
     * pre-topic session. The reads share `budgetMillis`, each taking what is left of it, so the
     * call returns within it. Unsigned; blocks for at most the budget, so it must be invoked off
     * the main thread.
     */
    external fun forumCodeProbe(sid: String, host: String, budgetMillis: Long): String

    /**
     * Sign and submit an in-app bug report (`POST /v1/forum/report`) in Rust: `reportJson` is one
     * JSON object with the connect contract's field names, `logGz` the gzipped redacted problem
     * report or null. The body is serialised once in Rust, signed, and sent; only the form and the
     * gzip cross the boundary. Returns the envelope of `warren_forum::report_envelope`
     * (`{"ok":true,"topic_id":..,"topic_url":.., "logs":..,"handle":..,"notify_slot":..}` or
     * `{"ok":false,"error":..}`). Blocks on a network POST, so it must be invoked off the main
     * thread.
     */
    external fun forumReport(mnemonic: String, reportJson: String, logGz: ByteArray?): String

    /**
     * One conditional fetch of the broadcast forum activity digest (`GET /v1/forum/digest` on the
     * API host), verified in Rust against the pinned server key with the daemon's anti-rollback and
     * freshness rules. Returns `{"counts":"<hex>"|null,"fetch":"ok"|"not-modified"|"rejected"|
     * "transport"}`: `counts` is the whole anonymous document while a fresh one is held, `fetch`
     * sizes the next delay. The document is identical for every client, so the request carries no
     * account. Blocks on a network GET: invoke off the main thread.
     */
    external fun forumDigestFetch(): String

    /**
     * One fetch of the operator broadcast notices (`GET /v1/notices` on the API host), verified in
     * Rust against the pinned server key with the daemon's anti-rollback and freshness rules.
     * Returns `{"notices":[{"id":..,"message":..,"level":"info"|"warning"|"error"}],
     * "fetch":"ok"|"rejected"|"transport"}`: the list is what the banner must show right now,
     * already filtered for the signed envelope expiry, each notice's own TTL and [currentVersion]
     * (`BuildConfig.VERSION_NAME`). The route is public and unauthenticated, and the request
     * carries nothing about the caller. Blocks on a network GET: invoke off the main thread.
     */
    external fun noticesFetch(currentVersion: String): String

    /**
     * One fetch of the launch announcements (`GET /v1/announcements` on the API host), verified in
     * Rust against the pinned server key with the daemon's anti-rollback and freshness rules.
     * Returns `{"announcements":[{"id":..,"headline":..,"body":..,"level":..,
     * "cta":{"label":..,"url":..}|null,"voucher_campaign_id":..|null}],
     * "fetch":"ok"|"rejected"|"transport"}`: the list is what the card must show right now, already
     * filtered for the signed envelope expiry, each announcement's own TTL and [currentVersion]
     * (`BuildConfig.VERSION_NAME`), with a call to action whose URL was refused already withheld.
     * The route is public and unauthenticated, the document is byte-identical for every caller, and
     * the request carries nothing about the account. Blocks on a network GET: invoke off the main
     * thread.
     */
    external fun announcementsFetch(currentVersion: String): String

    /**
     * This account's code for the campaign an announcement offers
     * (`GET /v1/campaign/{campaignId}/voucher`), signed with the wallet key and sent in Rust.
     * Returns `{"ok":true,"code":".."}`, `{"ok":true,"code":null}` when the account is outside the
     * cohort, or `{"ok":false,"code":null}` when the lookup failed. A per-account value cannot ride
     * the broadcast document, which is byte-identical for every caller; this is the one request the
     * offer makes that is tied to an account, and it is made only when an announcement carries a
     * campaign. Blocks on a network GET: invoke off the main thread. Never log the mnemonic, and
     * never log the code: it is a bearer token worth a month of service.
     */
    external fun campaignVoucher(mnemonic: String, campaignId: String): String

    /**
     * The wallet's own forum notifications (`POST /v1/forum/notifications`), signed with the wallet
     * key and sent in Rust; the rows are validated there (kinds, pinned paths, bounded text) and
     * come back as `{"ok":true,"notifications":[{id,kind,unread,created_at,title,actor,excerpt,
     * path}]}` or `{"ok":false,"error":"error","reason":"<class>"}`. Blocks on a network POST:
     * invoke off the main thread. Never log the mnemonic.
     */
    external fun forumNotifications(mnemonic: String): String

    /**
     * Marks the wallet's forum notification list seen (`POST /v1/forum/notifications/seen`), what
     * opening the forum bell does there; signed over its own path so the read's signature cannot
     * be replayed as this write. Returns `{"ok":true}` or the classed failure. Blocks on a network
     * POST: invoke off the main thread.
     */
    external fun forumNotificationsSeen(mnemonic: String): String

    /**
     * Report an exit this client gave up on (`POST /v1/incidents/exit-down`), so an outage only
     * this client can see reaches the operator's exit-health feed. Signed with the wallet key in
     * Rust; the server records the exit and the count, never the signer. Fire and forget, and
     * budgeted there (three back to back, then one per 20 minutes) so a client stuck in a failover
     * loop cannot drown the feed. Returns `{"ok":true}` or
     * `{"ok":false,"reason":"<class>"}`; nothing about the connection depends on the answer.
     * Blocks on a network POST: invoke off the main thread. Never log the mnemonic.
     */
    external fun reportExitDown(mnemonic: String, exitPubkeyHex: String): String

    /**
     * Report a pinned exit key that changed (`POST /v1/incidents/pubkey-mismatch`), what the
     * "Report to Warren" choice on the key-mismatch dialog sends. Every field is already public
     * through the signed relay list and the server records no signer, so the report says what
     * changed and not who saw it. Returns `{"ok":true}` or `{"ok":false,"reason":"<class>"}`.
     * Blocks on a network POST: invoke off the main thread. Never log the mnemonic.
     */
    external fun reportPubkeyMismatch(
        mnemonic: String,
        exitIdHex: String,
        oldPubkeyHex: String,
        newPubkeyHex: String,
        countryCode: String,
        city: String,
    ): String

    /**
     * Collect the redacted problem report into `outputPath` with the shared desktop collector: Rust
     * log files, the Kotlin log directory, a logcat dump, plus the `metadataJson` facts in the
     * header and the strings of `redactJson` redacted. `forSend` runs the live network probes,
     * which a report collected only to be read must not (`WarrenJniBridge`). Returns
     * `{"ok":true,"bytes":N}` or `{"ok":false,"error":..}`. Reads files and runs `logcat`: invoke
     * off the main thread.
     */
    external fun collectProblemReport(
        metadataJson: String,
        redactJson: String,
        appLogDir: String,
        outputPath: String,
        forSend: Boolean,
    ): String

    // -- Tunnel lifecycle --------------------------------------------------

    /**
     * Start a Warren Quinn tunnel on the supplied TUN file descriptor.
     *
     * @param vpnService the owning `VpnService`. Its `protect(int)` is called on the tunnel's own
     *   UDP socket so that socket bypasses the VPN routes (binds to the underlying physical
     *   network). Without it the handshake packets loop back into the TUN and never reach the exit.
     * @param tunFd raw fd duplicated from `VpnService.Builder.establish()`
     * @param mnemonic BIP39 mnemonic used to derive the wallet `SigningKey` that authenticates the
     *   QUIC handshake. Passed per-call so the secret never lives in JNI memory beyond the spawned
     *   session task.
     * @param configJson serde-encoded `WarrenTunnelConfig` (exit pubkey, optional multi-hop entry,
     *   optional DAITA spec, bypass CIDRs, NAT-PMP toggle, wallet pubkey).
     * @return 0 on success, negative on synchronous error (exception also thrown). Long-running
     *   connect + handshake happens asynchronously; wait on [awaitStatusChange] and read
     *   [getTunnelStatus] for transitions.
     */
    /**
     * Closes the app's own API pool, its connections and the requests under way on it, while the
     * session that carries them still runs: called before a reconnect or a move stops the session.
     */
    external fun retireApiPool()

    external fun connectTunnel(
        vpnService: VpnService,
        tunFd: Int,
        mnemonic: String,
        configJson: String,
    ): Int

    /** Stop the active tunnel. No-op if none is running. */
    external fun disconnectTunnel()

    /**
     * Waits up to [timeoutMs] for the session [disconnectTunnel] wound down to actually finish. `1`
     * = gone (or nothing to wait for), `0` = timed out.
     *
     * Dialling the next session before this returns registers it on the exit while the previous one
     * still holds the sticky inner IP, and the exit then has two live claims on one downlink route.
     */
    external fun awaitTunnelClosed(timeoutMs: Int): Int

    /**
     * Report an underlying-network handover (Wi-Fi to cellular and back) to the native migration
     * watchdog. It rebinds the live QUIC endpoint onto a fresh `VpnService.protect`-ed socket and
     * revalidates the path in about one RTT, so the session survives the handover instead of being
     * torn down for a full re-handshake.
     *
     * Never blocks and never throws: it hands one event to a channel. When the path cannot be
     * recovered the watchdog ends the session, so [getTunnelStatus] reports disconnected and the
     * Kotlin fail-closed policy runs the handover fallback. A no-op when no tunnel is running.
     */
    external fun notifyNetworkChanged()

    /**
     * Blocks until the native status generation differs from [lastSeen] (a tunnel state edge, a
     * datapath verdict, a NAT-PMP transition or a landed redial), or [timeoutMs] elapsed, and
     * returns the generation now seen. Passing back the value received sleeps until the next
     * change; passing a stale one returns at once, so no change is ever missed between two reads.
     * Read [getTunnelStatus], [getPathHealth], [getNatPmpStatus] and [getAutoRecoveryCount] on
     * every return.
     *
     * Parks the calling thread on the engine runtime: call it from a thread that may block, never
     * from the main thread.
     */
    external fun awaitStatusChange(lastSeen: Long, timeoutMs: Int): Long

    /**
     * Returns the current tunnel state:
     * - 0: disconnected
     * - 1: connecting
     * - 2: connected
     * - 3: reconnecting (transparent native redial in flight; expected to land within seconds,
     *   escalated to 0 after 15 s of continuous loss, see `warren-jni/src/redial.rs`)
     * - 4: unauthorized (subscription lapsed / revoked; terminal)
     */
    external fun getTunnelStatus(): Int

    /**
     * Returns the number of automatic in-session recoveries (a native redial that landed after a
     * session loss) since process start. Monotonic; read on every [awaitStatusChange] wake and
     * summed with the Kotlin-side retry-loop accounting for the "Reconnections" row.
     */
    external fun getAutoRecoveryCount(): Int

    /**
     * Returns the engine's current datapath verdict: `0` healthy, `1` large frames dying (a
     * last-mile shrink, handled by the MSS/PMTU machinery), `2` both probe sizes dying, which is a
     * wedged datapath: the transport is up and nothing crosses it. Read on every
     * [awaitStatusChange] wake.
     */
    external fun getPathHealth(): Int

    /**
     * Returns the engine's "Reduced MTU" verdict: the usable inner payload in bytes once the live
     * path measured below the TUN MTU, `0` while it carries full-size packets. The desktop reads
     * the same post-connect sample off `connectedEndpoint.effectiveMtu`; it is about the path,
     * never about the MTU the user set. Read on every [awaitStatusChange] wake.
     */
    external fun getEffectiveMtu(): Int

    /**
     * Whether the running session seals post-quantum (X-Wing). The dial prefers the seal and falls
     * back to X25519 when the exit publishes no signed ML-KEM key, so this is the outcome of the
     * negotiation, never the setting. Read on every [awaitStatusChange] wake.
     */
    external fun isPostQuantumSealed(): Boolean

    /**
     * Whether the running session reaches its first hop over the TLS-over-TCP carrier instead of
     * UDP, as on a network that drops UDP. Read on every [awaitStatusChange] wake.
     */
    external fun isOverCarrier(): Boolean

    /**
     * Returns the live NAT-PMP port-forwarding status as a JSON object: `{"state":
     * "idle"|"requesting"|"mapped"|"rate_limited"|"failed"|"refused", "external_port": Int?,
     * "lifetime_secs": Int?, "retry_after_secs": Int?, "reason": String?}`. `refused` is an exit
     * refusing the request as not authorized, with
     * `"refusal":"no_entitlement"|"entitlement_refused"|"clock_skew"` and `"retry_in_secs"` until
     * the native side asks again on its own; `clock_skew` adds `"clock_offset_secs"` (the servers'
     * clock minus the device's) when the refusal said by how much.
     *
     * Read on every [awaitStatusChange] wake. `idle` when port forwarding is off or no mapping is
     * active.
     */
    external fun getNatPmpStatus(): String

    // -- Country per app (docs/app-routing.md section 3.5) --------------------

    /**
     * Registers the platform lookup the engine attributes a flow to its app with, or clears it
     * when null. Needs Android 10 (API 29); below that nothing is registered and no app is routed.
     */
    external fun setFlowOwnerResolver(resolver: Any?)

    /**
     * Hands the engine the countries in force, the JSON array
     * `[{"app":..,"country":..,"city":..}]`. A running tunnel follows it without a reconnect of
     * its main session.
     */
    external fun setAppRoutes(json: String)

    /**
     * The route statuses, `{"routes":[{"country":..,"city":..,"state":..,"reason":..,
     * "public_ip":..,"apps":[..]}]}`, read on every status wake. Empty routes while no tunnel runs.
     */
    external fun getAppRoutesStatus(): String

    /** Tells the engine the installed packages changed, so a reused uid is attributed again. */
    external fun notifyPackagesChanged()

    /**
     * What the last session ended on with status `Banned` (6) was blocked for:
     * `{"reason":"[BANNED_PORT_FORWARDING] ...","lapses_at_unix_secs":N|null}`, or `{}`.
     */
    external fun getBanVerdict(): String

    /**
     * The wallet's port-forward abuse standing (`GET /v1/account/standing`), signed with the wallet
     * key and sent in Rust over the VpnService-protected transport. Returns
     * `{"ok":..,"reported":..,"standing":..,"new_strikes":[..]}`: `reported` is false on an API
     * that does not serve the standing yet, and `new_strikes` lists each strike this device has not
     * warned about, exactly once. Blocks on a network GET: invoke off the main thread. Never log the
     * mnemonic, nor a case reference or port the answer carries.
     */
    external fun accountStanding(mnemonic: String): String

    /** Forgets the standing of the wallet that left the device, the strike ledger on disk too. */
    external fun forgetAccountStanding()

    /**
     * The account's devices, this one marked, as the envelope
     * `WarrenDeviceBridge.listDevices` documents. Signed with the wallet derived from [mnemonic]
     * in Rust, over the VpnService-protected transport. Blocks on a network call: invoke off the
     * main thread. Never log the mnemonic nor a listed device.
     */
    external fun listDevices(mnemonic: String): String

    /** Renames the account's device [deviceId]: `{"ok":true,"this_device":bool}` or a refusal. */
    external fun renameDevice(mnemonic: String, deviceId: String, name: String): String

    /** Revokes the account's device [deviceId]: `{"ok":true,"this_device":bool}` or a refusal. */
    external fun revokeDevice(mnemonic: String, deviceId: String): String

    /** Whether the registry revoked this device since [forgetDeviceRevocation]. */
    external fun deviceRevoked(): Boolean

    /**
     * Whether that revocation was proven: the account wallet signed it for this device, or this
     * device asked for it. Only then was the device identity forgotten.
     */
    external fun deviceRevocationVerified(): Boolean

    /** The revocation was taken in. */
    external fun forgetDeviceRevocation()

    /**
     * Returns a JSON-encoded array of relay descriptors. Each entry is a `RelayInfo`-shaped object
     * with fields:
     * - `exit_id` : 16-byte stable identifier, lowercase hex
     * - `exit_pubkey_hex`: 32-byte Ed25519 pubkey, lowercase hex
     * - `endpoint` : "host:port" UDP endpoint
     * - `country` : ISO 3166-1 alpha-2
     * - `city` : city name
     * - `active` : whether the relay accepts new sessions today
     * - `weight` : selector-weight hint (higher = preferred)
     *
     * Fetches `GET /v1/exits` via warren-api-client and verifies the embedded server signature. On
     * network / signature failure, falls back to a hardcoded warren-exit-1 entry so the picker UI
     * is never empty (a `WarrenJni` warning is logged).
     */
    external fun listRelays(): String

    /**
     * [listRelays] over a socket that leaves on the physical network (`VpnService.protect`), for
     * the reads the list takes while no tunnel carries traffic: after a dial refusal and during an
     * outage, when the kill-switch blackhole captures this app's ordinary sockets. Its socket
     * connects only while the session status the engine publishes says no tunnel carries traffic,
     * checked just before the connect. Blocks on the round trip: call it off the main thread.
     */
    external fun listRelaysOutsideTunnel(): String

    /**
     * Milliseconds from the start of an outage to the list read numbered [read] (0 for the first),
     * [jitter] from -1 to 1 moving it by up to a fifth of its gap: the desktop daemon's schedule,
     * from the crate both clients share. Pure.
     */
    external fun outageReadDueMillis(read: Int, jitter: Double): Long

    /** Milliseconds between the outage read numbered [read] and the one before it. Pure. */
    external fun outageReadGapMillis(read: Int): Long

    /** How long a tunnel must stay up to end an outage, in milliseconds. Pure. */
    external fun outageHeldUpMillis(): Long

    /**
     * Whether a dial refusal asks for a list read, given the last one a refusal asked for:
     * [elapsedMs] ago (below zero: none yet), [answered] -1 while it runs, 0 failed, 1 answered,
     * after [failures] failed ones in a row, drawn [jitter] in `[0, 1)`. The desktop rule. Pure.
     */
    external fun refusalReadDue(elapsedMs: Long, answered: Int, failures: Int, jitter: Double): Boolean

    /**
     * [listRelaysOutsideTunnel] on the app's ordinary socket, which a tunnel that is up carries:
     * the reads taken off a location pin while the session runs elsewhere. Same answer shape.
     */
    external fun listRelaysInTunnel(): String

    /** The session connected outside the location pin [pin] (an encoded `ExitPin`). */
    external fun pinLeft(pin: String)

    /** The session is back on its location pin. */
    external fun pinReturned()

    /**
     * What the session may do about the pin it left: -1 free, -2 stay, -3 return, or the
     * milliseconds the hold has left. The shared `warren-pin-return` rule.
     */
    external fun pinDecide(pin: String, servable: Boolean, fresh: Boolean): Long

    /** Milliseconds to the next read of the list off the pin, -1 on the pin. */
    external fun pinPollDelayMillis(jitter: Double): Long

    /** The dial refusals the engine reported in this process, a count. Pure. */
    external fun dialRefusals(): Long

    /**
     * Whether the exit of [exitPubkeyHex] may still be dialled over [relaysJson] (the
     * [listRelays] array), its stale marks judged now. Pure.
     */
    external fun exitDialable(relaysJson: String, exitPubkeyHex: String): Boolean

    /**
     * The exit a location pin dials, chosen in Rust over the relay list. `pinJson` is the
     * `ExitPin` as `{"kind":"automatic"|"country"|"city"|"exit", ...}` and `relaysJson` the
     * [listRelays] array (the same schema, re-encoded from the snapshot the dial reads). Returns
     * `{"index":<position in relaysJson>}` or `{"index":null}` when the pin names nothing usable
     * (an empty scope, an inactive exit, an automatic pin, or an input Rust could not read).
     *
     * The choice is the shared `warren_discovery_core::pick_exit` rule the desktop daemon dials
     * by (highest weight, ties broken by the smallest exit id), so the same list resolves to the
     * same node on every platform. Pure: needs neither [initLogger] nor the runtime.
     */
    external fun resolveExitPin(pinJson: String, relaysJson: String): String

    /**
     * [resolveExitPin] for the return to a pin a withdrawal moved the session off: only an exit the
     * list shows as a candidate counts, never one it can say nothing of. Same shapes. Pure.
     */
    external fun resolveExitPinForReturn(pinJson: String, relaysJson: String): String

    /**
     * Whether the running session's entry sits outside the entry country the user pinned: the
     * list withdrew every entry there. Read with Connected. Pure.
     */
    external fun entryOutsidePin(): Boolean

    /**
     * Registers [vpnService]'s socket protector and physical resolver with the engine, so the
     * protected requests of a kill switch up before the first connect leave on the physical network
     * and resolve there. Connecting registers them again.
     */
    external fun registerVpnService(vpnService: android.net.VpnService)

    /**
     * Whether the pinned entry [country] has a node a session moved off it may go back to, over the
     * verified directory this process holds, by the rule the dial takes its entry with: not the
     * exit the return goes to ([exitPubkeyHex], empty when unknown), shown by [relaysJson] as a
     * candidate, and routed by this network (a kernel route lookup, nothing sent).
     */
    external fun entryCountryServable(
        country: String,
        exitPubkeyHex: String,
        relaysJson: String,
    ): Boolean

    /**
     * The exit an unpinned dial goes to, chosen in Rust: the shared pick among the active rows
     * of `exitCountry`, and among every active row when that country has none (a preference is
     * not a pin, so a country with nothing active still yields a circuit). An empty
     * `exitCountry` means none preferred. Same answer shape as [resolveExitPin]. Pure.
     */
    external fun resolveAutomaticExit(exitCountry: String, relaysJson: String): String

    /**
     * The exit a drop retry moves to, chosen in Rust: an active alternative inside `pinJson`'s
     * scope (an automatic pin narrowed to `exitCountry` when it is not empty), in the failed
     * exit's own country first, then anywhere the pin allows, never `failedExitPubkeyHex` itself.
     * Same JSON shapes and answer as [resolveExitPin]; `{"index":null}` when nothing fits. Pure.
     */
    external fun resolveFailoverExit(
        pinJson: String,
        exitCountry: String,
        relaysJson: String,
        failedExitPubkeyHex: String,
    ): String

    /**
     * Fetch the raw signed multi-hop directory (`GET /v1/multihop/directory`) as its verbatim JSON
     * string, or an empty string on any network failure.
     *
     * Called from the connect flow BEFORE the VpnService TUN is established, so the fetch egresses
     * the physical network (a fetch issued after the TUN is up would be captured by the half-open
     * tunnel and blackholed). The raw blob is handed to warren-jni `run_multi_hop_session` via the
     * tunnel config; the signature/version are verified Rust-side there, so passing the unverified
     * blob through the config carries no trust.
     */
    external fun fetchMultihopDirectory(): String

    /**
     * The address families the entries a circuit to [exitPubkeyHex] may use publish, from the
     * verified directory: bit 0 (`1`) IPv4, bit 1 (`2`) IPv6, `0` when the blob carries nothing
     * dialable, does not verify, or does not list the exit.
     *
     * The candidates are the ones the dial chooses among: the nodes of [entryCountry] when it has
     * any that can front the exit (every node distinct from the exit otherwise), [entryRelayPubkeyHex]
     * first, or the exit itself when [twoHop] is false. The retry loop compares them with the
     * families the device holds, so "this network cannot reach Warren" means no entry this
     * circuit may use can be dialed, whatever the rest of the fleet publishes. Empty strings mean
     * "none".
     */
    external fun circuitEntryFamilies(
        directoryRaw: String,
        exitPubkeyHex: String,
        twoHop: Boolean,
        entryCountry: String,
        entryRelayPubkeyHex: String,
    ): Int

    /**
     * Fetch the wallet's subscription status via a signed `GET /v1/subscription`. The [mnemonic]
     * derives the signing key at the JNI boundary and is not retained.
     *
     * Returns a JSON object:
     * - `{"ok": true, "expires_at": <unix seconds>}` on success
     * - `{"ok": false, "error": "..."}` on failure
     */
    external fun getSubscription(mnemonic: String): String

    /**
     * Redeem a subscription voucher (`POST /v1/register`), binding the wallet pubkey to a new
     * subscription. Returns `{"ok": true, "expires_at": <unix seconds>}` or `{"ok": false, "error":
     * "..."}`. The voucher and mnemonic are not retained.
     */
    external fun redeemVoucher(mnemonic: String, voucher: String): String

    /**
     * Collect the voucher an app-initiated purchase paid for WITHOUT redeeming it: [claimCode] is
     * the wpid then the pull secret. Returns `{"ok": true, "voucher": ".."}`, `{"ok": false,
     * "error": "purchase pending"}` while the payment has queued nothing, or `{"ok": false,
     * "error": ".."}`. The server hands a voucher out once, so the caller seals it before it
     * redeems it. Blocks on a network call: invoke off the main thread.
     */
    external fun pullPurchaseVoucher(claimCode: String): String

    /**
     * Fetch the public `GET /v1/network` environment descriptor (unauthenticated display data:
     * environment label, degraded flag, default bandwidth cap, payments flag). Returns
     * `{"ok":true,"environment":...,"degraded":...,"default_rate_bps":..., "payments_enabled":...}`
     * or `{"ok":false}` on any failure. Blocks on a network fetch; call off the main thread.
     */
    external fun fetchNetworkInfo(): String

    /**
     * One fetch of the public `GET /v1/network/stats` snapshot, bounded and version-checked:
     * `{"ok":true,"stats":{..}}` or `{"ok":false,"reason":".."}`. Blocks on a network fetch; call
     * off the main thread.
     */
    external fun fetchNetworkStats(): String

    /**
     * Both verdicts of the signed `android.json` update manifest from one fetch, as
     * `{"supported":bool,"latest":"x.y.z"}`: whether the running version may keep running (the
     * forced-update gate) and the newest stable release strictly newer than [currentVersion]
     * (`latest` empty when there is none). The manifest comes from the Let's-Encrypt-pinned host
     * and its Ed25519 signature is verified against the embedded trusted pubkey with the same
     * verifier as the desktop app.
     *
     * Fail-open on support and fail-closed on the prompt: any failure (network, signature,
     * unparseable version, runtime not ready) answers `{"supported":true,"latest":""}`, so a flaky
     * network never locks the user out and never shows an update that may not exist. Blocks on a
     * network fetch, so it must be invoked off the main thread.
     *
     * @param currentVersion the running app version string (`BuildConfig.VERSION_NAME`).
     */
    external fun fetchVersionInfo(currentVersion: String): String

    /**
     * Whether the API refused this build's sign-in with `update_required` since the process
     * started: the account now signs in with its post-quantum key and only a newer build can. A
     * process flag read, no network.
     */
    external fun accountUpdateRequired(): Boolean
}
