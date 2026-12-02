//! When a Warren client reads the signed exit list again: after a dial
//! refusal, and while the tunnel the user wants is down. One copy for the
//! desktop daemon and the Android library, so a stale mark or a drain reaches
//! both on the same timings.

pub mod outage;
pub mod refusal;
