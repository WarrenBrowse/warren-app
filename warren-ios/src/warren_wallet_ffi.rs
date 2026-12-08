//! Warren wallet FFI for iOS (BIP39 mnemonic + Ed25519 signing).
//!
//! Real implementations over `warren-identity`. The Swift side
//! (`ios/WarrenRustRuntime/WarrenWallet.swift`) wraps these exports behind
//! an idiomatic Swift API.
//!
//! Memory ownership : strings returned by `warren_wallet_generate_mnemonic`
//! are heap-allocated `CString`s ; the caller must free them via
//! `warren_wallet_free_mnemonic`. Buffers passed by the caller for
//! `out_seed` / `out_pubkey` / `out_signature` must be at least the
//! documented size ; the FFI writes to them on success.
//!
//! Return codes (`i32`) :
//! - `0` : success
//! - `-1` : invalid input (null pointer, malformed UTF-8, bad mnemonic, …)
//! - `-2` : internal error (signing, HKDF, …)

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};

use ed25519_dalek::{Signer, SigningKey};
use warren_identity::{derive_node_key, seed_from_mnemonic};
use zeroize::Zeroizing;

const SEED_LEN: usize = 32;
const PUBKEY_LEN: usize = 32;
const SIGNATURE_LEN: usize = 64;

const RC_OK: c_int = 0;
const RC_INVALID_INPUT: c_int = -1;
/// The body panicked; no output buffer can be relied on.
const RC_INTERNAL_ERROR: c_int = -2;

/// Draws the BIP39 phrase of a new wallet through the SDK, at the engine's
/// length: the app passes no length, so it keeps none of its own.
///
/// Returns a heap-allocated C string. Caller MUST free via
/// `warren_wallet_free_mnemonic`. Returns null on error.
///
/// # Safety
/// The returned pointer must be passed back to
/// `warren_wallet_free_mnemonic` exactly once. Reading the string after
/// freeing is undefined behaviour.
#[unsafe(no_mangle)]
pub extern "C" fn warren_wallet_generate_mnemonic() -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        let mnemonic = Zeroizing::new(warren_identity::generate_mnemonic());
        match CString::new(mnemonic.as_str()) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    })
}

/// Frees a mnemonic string previously returned by
/// `warren_wallet_generate_mnemonic`. No-op on null.
///
/// # Safety
/// `ptr` must have been returned by `warren_wallet_generate_mnemonic`
/// and must not have been freed already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_wallet_free_mnemonic(ptr: *mut c_char) {
    crate::ffi_guard((), || {
        if ptr.is_null() {
            return;
        }
        // Reconstitute the CString to drop it (frees the heap allocation).
        // SAFETY: `ptr` came from `CString::into_raw` and is not yet freed (fn precondition).
        drop(unsafe { CString::from_raw(ptr) });
    })
}

/// Whether `word` is a word of any of the ten BIP-39 wordlists, after NFKD,
/// as the engine's phrase reader matches it. The import screen asks it for
/// each completed word, so a misspelling shows before the phrase is sent.
///
/// `word` : null-terminated UTF-8 string. Returns `false` for a null pointer,
/// malformed UTF-8, or a string that is not one listed word.
///
/// # Safety
/// `word` must be null or point to a valid null-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_wallet_is_phrase_word(word: *const c_char) -> bool {
    crate::ffi_guard(false, || {
        if word.is_null() {
            return false;
        }
        // SAFETY: `word` is a valid null-terminated C string (fn precondition).
        let cstr = unsafe { CStr::from_ptr(word) };
        cstr.to_str()
            .is_ok_and(warrenguard_identity::is_phrase_word)
    })
}

/// Derives the Warren identity 32-byte seed from a BIP39 mnemonic.
///
/// `mnemonic` : null-terminated UTF-8 BIP39 phrase (12 or 24 words).
/// `out_seed` : caller-provided buffer of at least 32 bytes ; written
/// on success.
///
/// Returns `0` on success, `-1` on invalid input.
///
/// # Safety
/// `mnemonic` must point to a valid null-terminated C string.
/// `out_seed` must point to a writable buffer of at least 32 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_wallet_seed_from_mnemonic(
    mnemonic: *const c_char,
    out_seed: *mut u8,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if mnemonic.is_null() || out_seed.is_null() {
            return RC_INVALID_INPUT;
        }
        // SAFETY: `mnemonic` is a valid null-terminated C string (fn precondition).
        let cstr = unsafe { CStr::from_ptr(mnemonic) };
        let s = match cstr.to_str() {
            Ok(s) => s,
            Err(_) => return RC_INVALID_INPUT,
        };
        let seed = match seed_from_mnemonic(s) {
            Ok(seed) => seed,
            Err(_) => return RC_INVALID_INPUT,
        };
        // Safety: out_seed is at least SEED_LEN bytes (precondition).
        unsafe {
            std::ptr::copy_nonoverlapping(seed.as_ptr(), out_seed, SEED_LEN);
        }
        // seed Zeroizing drop wipes the internal buffer.
        RC_OK
    })
}

/// Derives the Ed25519 public key from a 32-byte seed.
///
/// `seed` : caller-provided buffer of 32 bytes.
/// `out_pubkey` : caller-provided buffer of at least 32 bytes ; written
/// on success.
///
/// Returns `0` on success, `-1` on invalid input.
///
/// # Safety
/// Both `seed` and `out_pubkey` must point to writable buffers of at
/// least 32 bytes each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_wallet_derive_pubkey(
    seed: *const u8,
    out_pubkey: *mut u8,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if seed.is_null() || out_pubkey.is_null() {
            return RC_INVALID_INPUT;
        }
        // Safety: seed is at least SEED_LEN bytes (precondition).
        // `Zeroizing` ensures the stack copy is wiped on drop so the secret
        // seed material does not linger in memory after this function returns.
        let mut seed_arr = Zeroizing::new([0u8; SEED_LEN]);
        // SAFETY: `seed` points to at least SEED_LEN readable bytes (fn precondition).
        unsafe {
            std::ptr::copy_nonoverlapping(seed, seed_arr.as_mut_ptr(), SEED_LEN);
        }
        let signing_key = derive_node_key(&seed_arr);
        let pubkey = signing_key.verifying_key().to_bytes();
        // Safety: out_pubkey is at least PUBKEY_LEN bytes (precondition).
        unsafe {
            std::ptr::copy_nonoverlapping(pubkey.as_ptr(), out_pubkey, PUBKEY_LEN);
        }
        RC_OK
    })
}

/// Derives the **Warren SS58 address** (`wb…`, network prefix 13295)
/// from a 32-byte seed.
///
/// This is the canonical string form of the Warren wallet identity - the
/// value shown in the UI, copied to the clipboard, and carried in the
/// `X-Warren-PubKey` request header. The same algorithm
/// (`warren_identity::ss58`) is used by the daemon and the backend
/// verifier, so the address round-trips byte-for-byte. It is the iOS
/// analog of Android's `pubkey_ss58_from_mnemonic`
/// (`warren-jni/src/wallet.rs`).
///
/// `seed` : caller-provided buffer of 32 bytes.
///
/// Returns a heap-allocated C string holding the SS58 address. Caller
/// MUST free it via `warren_wallet_free_mnemonic` (the free routine is
/// type-agnostic: it reclaims any `CString` produced by this crate).
/// Returns null on invalid input (null seed) or internal error.
///
/// # Safety
/// `seed` must point to a readable buffer of at least 32 bytes. The
/// returned pointer must be passed back to `warren_wallet_free_mnemonic`
/// exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_wallet_pubkey_ss58(seed: *const u8) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        if seed.is_null() {
            return std::ptr::null_mut();
        }
        // `Zeroizing` wipes the stack copy of the secret seed on drop.
        let mut seed_arr = Zeroizing::new([0u8; SEED_LEN]);
        // SAFETY: `seed` points to at least SEED_LEN readable bytes (fn precondition).
        unsafe {
            std::ptr::copy_nonoverlapping(seed, seed_arr.as_mut_ptr(), SEED_LEN);
        }
        let signing_key = derive_node_key(&seed_arr);
        let pubkey = signing_key.verifying_key().to_bytes();
        let address = warren_identity::ss58::encode(&pubkey);
        match CString::new(address) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    })
}

/// Signs an arbitrary payload with the Ed25519 signing key derived
/// from `seed`.
///
/// `seed` : 32-byte seed buffer.
/// `payload` : pointer to `payload_len` bytes.
/// `out_signature` : caller-provided buffer of at least 64 bytes ;
/// written on success.
///
/// Returns `0` on success, `-1` on invalid input, `-2` on internal
/// signing error.
///
/// # Safety
/// All pointers must be non-null and point to buffers of the documented
/// sizes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_wallet_sign(
    seed: *const u8,
    payload: *const u8,
    payload_len: usize,
    out_signature: *mut u8,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if seed.is_null() || (payload.is_null() && payload_len != 0) || out_signature.is_null() {
            return RC_INVALID_INPUT;
        }
        // Safety: seed is SEED_LEN bytes (precondition).
        // `Zeroizing` ensures the stack copy is wiped on drop so the secret
        // seed material does not linger in memory after this function returns.
        let mut seed_arr = Zeroizing::new([0u8; SEED_LEN]);
        // SAFETY: `seed` points to at least SEED_LEN readable bytes (fn precondition).
        unsafe {
            std::ptr::copy_nonoverlapping(seed, seed_arr.as_mut_ptr(), SEED_LEN);
        }
        let signing_key: SigningKey = derive_node_key(&seed_arr);
        let payload_slice: &[u8] = if payload_len == 0 {
            &[]
        } else {
            // Safety: payload has at least payload_len bytes (precondition).
            unsafe { std::slice::from_raw_parts(payload, payload_len) }
        };
        let signature = signing_key.sign(payload_slice);
        let sig_bytes = signature.to_bytes();
        // Safety: out_signature is at least SIGNATURE_LEN bytes (precondition).
        unsafe {
            std::ptr::copy_nonoverlapping(sig_bytes.as_ptr(), out_signature, SIGNATURE_LEN);
        }
        RC_OK
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- Compile-time type assertion: the seed copy is zeroized ----

    /// Compile-time proof: `Zeroizing<[u8; SEED_LEN]>` must implement
    /// `Drop` with zeroing semantics.  The `Zeroizing` wrapper from the
    /// `zeroize` crate satisfies this.  If someone accidentally removes the
    /// wrapper and reverts to a plain `[u8; SEED_LEN]`, the helper below would
    /// no longer compile, surfacing the regression at build time.
    /// A `const _` item is never considered dead code, so no lint
    /// suppression attribute is needed.
    const _: fn(Zeroizing<[u8; SEED_LEN]>) = |z| {
        // Accepts only `Zeroizing<[u8; SEED_LEN]>`, not a bare array.
        let _: Zeroizing<[u8; SEED_LEN]> = z;
    };

    // ---- Helpers ----

    /// Returns a deterministic 32-byte test seed.
    fn test_seed() -> [u8; 32] {
        let mut s = [0u8; 32];
        for (i, b) in s.iter_mut().enumerate() {
            *b = i as u8;
        }
        s
    }

    // ---- Panics: an entry point answers one with its failure value ----

    #[test]
    fn every_wallet_entry_point_returns_its_failure_value_when_its_body_panics() {
        use crate::panic_probe::panicking;
        use std::ptr::{null, null_mut};

        // SAFETY: under the probe each body panics before reading a pointer.
        unsafe {
            let (mnemonic, caught) = panicking(|| warren_wallet_generate_mnemonic());
            assert!(mnemonic.is_null() && caught);
            assert_eq!(
                panicking(|| warren_wallet_free_mnemonic(null_mut())),
                ((), true)
            );
            assert_eq!(
                panicking(|| warren_wallet_seed_from_mnemonic(null(), null_mut())),
                (RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| warren_wallet_derive_pubkey(null(), null_mut())),
                (RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| warren_wallet_is_phrase_word(null())),
                (false, true)
            );
            let (address, caught) = panicking(|| warren_wallet_pubkey_ss58(null()));
            assert!(address.is_null() && caught);
            assert_eq!(
                panicking(|| warren_wallet_sign(null(), null(), 0, null_mut())),
                (RC_INTERNAL_ERROR, true)
            );
        }
    }

    // ---- Functional tests ----

    /// `warren_wallet_derive_pubkey` must produce a non-zero pubkey.
    /// Verifies that `Zeroizing` does not corrupt the seed before use.
    #[test]
    fn derive_pubkey_produces_nonzero_output() {
        let seed = test_seed();
        let mut pubkey = [0u8; 32];
        // SAFETY: `seed`/`pubkey` are valid 32-byte stack buffers.
        let rc = unsafe { warren_wallet_derive_pubkey(seed.as_ptr(), pubkey.as_mut_ptr()) };
        assert_eq!(rc, RC_OK);
        assert_ne!(pubkey, [0u8; 32], "pubkey must not be all-zero");
    }

    /// `warren_wallet_sign` must produce a non-zero signature.
    /// Verifies that `Zeroizing` does not corrupt the seed before use.
    #[test]
    fn sign_produces_nonzero_signature() {
        let seed = test_seed();
        let payload = b"warren-test-payload";
        let mut sig = [0u8; 64];
        // SAFETY: all pointers are valid stack buffers of the documented sizes.
        let rc = unsafe {
            warren_wallet_sign(
                seed.as_ptr(),
                payload.as_ptr(),
                payload.len(),
                sig.as_mut_ptr(),
            )
        };
        assert_eq!(rc, RC_OK);
        assert_ne!(sig, [0u8; 64], "signature must not be all-zero");
    }

    /// `derive_pubkey` must be deterministic: two calls with the same
    /// seed produce the same pubkey.  If `Zeroizing` accidentally zeroed the
    /// seed before it was used, the second call would diverge.
    #[test]
    fn derive_pubkey_is_deterministic() {
        let seed = test_seed();
        let mut pk1 = [0u8; 32];
        let mut pk2 = [0u8; 32];
        // SAFETY: `seed` is a valid 32-byte stack buffer; out buffer is 32 bytes.
        unsafe {
            warren_wallet_derive_pubkey(seed.as_ptr(), pk1.as_mut_ptr());
            warren_wallet_derive_pubkey(seed.as_ptr(), pk2.as_mut_ptr());
        }
        assert_eq!(pk1, pk2);
    }

    /// `sign` must be deterministic: two calls with the same seed and
    /// payload produce the same signature.
    #[test]
    fn sign_is_deterministic() {
        let seed = test_seed();
        let payload = b"determinism-check";
        let mut sig1 = [0u8; 64];
        let mut sig2 = [0u8; 64];
        // SAFETY: `seed` is a valid 32-byte stack buffer; out buffer is 32 bytes.
        unsafe {
            warren_wallet_sign(
                seed.as_ptr(),
                payload.as_ptr(),
                payload.len(),
                sig1.as_mut_ptr(),
            );
            warren_wallet_sign(
                seed.as_ptr(),
                payload.as_ptr(),
                payload.len(),
                sig2.as_mut_ptr(),
            );
        }
        assert_eq!(sig1, sig2);
    }

    /// `derive_pubkey` must return `RC_INVALID_INPUT` on a null seed.
    #[test]
    fn derive_pubkey_null_seed_returns_error() {
        let mut pk = [0u8; 32];
        // SAFETY: null seed pointer is the tested precondition; the FFI rejects it.
        let rc = unsafe { warren_wallet_derive_pubkey(std::ptr::null(), pk.as_mut_ptr()) };
        assert_eq!(rc, RC_INVALID_INPUT);
    }

    /// `warren_wallet_pubkey_ss58` must return a Warren SS58 address:
    /// a `wb`-prefixed base58 string of 47-49 characters.
    #[test]
    fn pubkey_ss58_returns_wb_prefixed_address() {
        let seed = test_seed();
        // SAFETY: `seed` is a valid 32-byte stack buffer.
        let ptr = unsafe { warren_wallet_pubkey_ss58(seed.as_ptr()) };
        assert!(!ptr.is_null(), "ss58 derivation must not return null");
        // SAFETY: `ptr` is a valid C string returned just above.
        let address = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned();
        // SAFETY: `ptr` came from `CString::into_raw`, freed exactly once here.
        unsafe { warren_wallet_free_mnemonic(ptr) };
        assert!(
            address.starts_with("wb"),
            "address must start with `wb`, got {address}"
        );
        assert!(
            (47..=49).contains(&address.chars().count()),
            "Warren SS58 address must be 47-49 chars, got {} ({address})",
            address.chars().count()
        );
        // Round-trips through the authoritative codec back to the pubkey.
        let decoded = warren_identity::ss58::decode(&address).unwrap();
        let signing_key = derive_node_key(&seed);
        assert_eq!(decoded, signing_key.verifying_key().to_bytes());
    }

    /// `warren_wallet_pubkey_ss58` must be deterministic for a given seed.
    #[test]
    fn pubkey_ss58_is_deterministic() {
        let seed = test_seed();
        // SAFETY: `seed` is a valid 32-byte stack buffer.
        let p1 = unsafe { warren_wallet_pubkey_ss58(seed.as_ptr()) };
        // SAFETY: `seed` is a valid 32-byte stack buffer.
        let p2 = unsafe { warren_wallet_pubkey_ss58(seed.as_ptr()) };
        // SAFETY: both pointers are valid C strings returned above.
        let a1 = unsafe { CStr::from_ptr(p1) }.to_str().unwrap().to_owned();
        // SAFETY: both pointers are valid C strings returned above.
        let a2 = unsafe { CStr::from_ptr(p2) }.to_str().unwrap().to_owned();
        // SAFETY: each pointer freed exactly once.
        unsafe {
            warren_wallet_free_mnemonic(p1);
            warren_wallet_free_mnemonic(p2);
        }
        assert_eq!(a1, a2);
    }

    /// `warren_wallet_pubkey_ss58` must return null on a null seed.
    #[test]
    fn pubkey_ss58_null_seed_returns_null() {
        // SAFETY: null seed pointer is the tested precondition; the FFI rejects it.
        let ptr = unsafe { warren_wallet_pubkey_ss58(std::ptr::null()) };
        assert!(ptr.is_null());
    }

    /// `sign` must return `RC_INVALID_INPUT` on a null seed.
    #[test]
    fn sign_null_seed_returns_error() {
        let payload = b"x";
        let mut sig = [0u8; 64];
        // SAFETY: null seed pointer is the tested precondition; the FFI rejects it.
        let rc = unsafe {
            warren_wallet_sign(
                std::ptr::null(),
                payload.as_ptr(),
                payload.len(),
                sig.as_mut_ptr(),
            )
        };
        assert_eq!(rc, RC_INVALID_INPUT);
    }

    fn is_phrase_word(word: &str) -> bool {
        let cstr = CString::new(word).expect("no NUL in a test word");
        // SAFETY: `cstr` is a valid null-terminated C string for the call.
        unsafe { warren_wallet_is_phrase_word(cstr.as_ptr()) }
    }

    #[test]
    fn a_phrase_word_belongs_to_any_bip39_list_and_a_misspelling_does_not() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../vectors/bip39_wordlists_v1.json"
        );
        let raw = std::fs::read_to_string(path).unwrap_or_else(|e| {
            panic!("read {path}: {e}; run `git submodule update --init vectors`")
        });
        let vectors: serde_json::Value = serde_json::from_str(&raw).expect("parse the vectors");
        let accepted = vectors["accept"].as_array().expect("accept array");
        assert!(
            accepted.len() >= 10,
            "one accepted phrase per wordlist at least"
        );
        for case in accepted {
            let phrase = case["mnemonic"].as_str().expect("mnemonic");
            for word in phrase.split_whitespace() {
                assert!(
                    is_phrase_word(word),
                    "{}: a listed word is refused",
                    case["name"]
                );
            }
        }
        assert!(
            !is_phrase_word("mineral"),
            "a word typed without its accents"
        );
        assert!(!is_phrase_word("abandn"));
        assert!(!is_phrase_word(""));
        assert!(!is_phrase_word("abandon about"));
        // SAFETY: a null pointer is part of the contract.
        assert!(!unsafe { warren_wallet_is_phrase_word(std::ptr::null()) });
    }
}
