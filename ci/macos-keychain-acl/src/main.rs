//! Makes the System Keychain calls of `mullvad-daemon/src/os_secret_storage/macos.rs`, one per
//! run, so check.sh can run two differently built copies under one Developer ID and see what
//! each may read. Prints one line: `OK`, `OK match=<bool>` or `ERR <OSStatus>`.

use std::path::Path;

use security_framework::os::macos::keychain::SecKeychain;

// Baked in at build time so the two builds check.sh compares differ in their code hash, as two
// releases do.
const BUILD: &str = match option_env!("WARREN_KEYCHAIN_PROBE_BUILD") {
    Some(build) => build,
    None => "unset",
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [op, service, account, rest @ ..] = args.as_slice() else {
        println!("usage: <write|read|delete> <service> <account> [value]");
        std::process::exit(2);
    };
    let keychain = match SecKeychain::open(Path::new("/Library/Keychains/System.keychain")) {
        Ok(keychain) => keychain,
        Err(e) => {
            println!("ERR {}", e.code());
            return;
        }
    };
    let line = match (op.as_str(), rest) {
        ("write", [value]) => match keychain.set_generic_password(service, account, value.as_bytes())
        {
            Ok(()) => "OK".to_owned(),
            Err(e) => format!("ERR {}", e.code()),
        },
        ("read", [expected]) => match keychain.find_generic_password(service, account) {
            Ok((password, _)) => format!("OK match={}", password.as_ref() == expected.as_bytes()),
            Err(e) => format!("ERR {}", e.code()),
        },
        ("delete", []) => match keychain.find_generic_password(service, account) {
            Ok((_, item)) => {
                item.delete();
                "OK".to_owned()
            }
            Err(e) => format!("ERR {}", e.code()),
        },
        _ => format!("unknown operation {op} (build {BUILD})"),
    };
    println!("{line}");
}
