//! The signed client floor a verified `/v3` directory carries, applied to the
//! floors every dial of this process reads.
//!
//! The desktop daemon, the Android engine and the iOS bridge each verify the
//! directory in one place and dial from many: the main session, its bonded
//! legs, the overlap redial, every route session. They share one holder, the
//! engine's [`SharedClientFloors::process`]: each verified directory raises
//! it ([`adopt_directory_floor`]), and every supervisor configuration takes
//! its three floor fields from [`session_floors`], so each dial reads it, a
//! raise reaches the next dial of a running tunnel, and a later directory
//! naming a lower floor lowers nothing.

use warren_discovery_core::VerifiedMultiHopDirectory;
use warrenguard_transport::{
    ClientFloors, KemSuite, KxFloor, SharedClientFloors, SignedFloorOutcome,
};

/// The three floor fields of a supervisor configuration of this process
/// (`min_suite`, `min_tls_kx`, `signed_floors`).
#[derive(Debug, Clone)]
pub struct SessionFloors {
    /// The seal floor the session's own setting asks for.
    pub min_suite: KemSuite,
    /// Classical until the signed floor of a verified directory raises it,
    /// once every exit of the environment negotiates the hybrid.
    pub min_tls_kx: KxFloor,
    /// The process holder, which every dial of the session reads.
    pub signed_floors: Option<SharedClientFloors>,
}

impl SessionFloors {
    /// The floors the session's next dial starts under, as the supervisor
    /// computes them (`SupervisorConfig::dial_floors`).
    #[must_use]
    pub fn at_dial(&self) -> ClientFloors {
        ClientFloors::compiled(self.min_suite, self.min_tls_kx)
            .raised_by(self.signed_floors.as_ref())
    }
}

/// The floor fields of a session sealed at `min_suite` or above.
#[must_use]
pub fn session_floors(min_suite: KemSuite) -> SessionFloors {
    SessionFloors {
        min_suite,
        min_tls_kx: KxFloor::Classical,
        signed_floors: Some(SharedClientFloors::process().clone()),
    }
}

/// Raise this process's floors from the signed floor `dir` carries.
pub fn adopt_directory_floor(dir: &VerifiedMultiHopDirectory) -> SignedFloorOutcome {
    apply_directory_floor(SharedClientFloors::process(), dir)
}

/// Raise `floors` from the signed floor `dir` carries: a member above its
/// floor raises it, one at or below it is ignored, and one this build cannot
/// read is refused alone and logged, the build being outdated for it.
pub fn apply_directory_floor(
    floors: &SharedClientFloors,
    dir: &VerifiedMultiHopDirectory,
) -> SignedFloorOutcome {
    let floor = dir.client_floor.as_ref();
    let outcome = floors.apply_signed(
        floor.and_then(|f| f.min_seal_suite),
        floor.and_then(|f| f.min_tls_kx.as_deref()),
    );
    if outcome.refused() {
        log::warn!(
            "signed client floor: the directory names a floor this build does not know; \
             that member is ignored until the app is updated"
        );
    }
    if outcome.raised() {
        let now = floors.current();
        log::info!(
            "signed client floor raised: seal suite {:?}, TLS key exchange {}",
            now.seal(),
            now.tls_kx().name()
        );
    }
    outcome
}

/// A verified directory carrying `min_tls_kx` as its signed key-exchange
/// floor, for the platform tests of this crate's consumers.
#[cfg(any(test, feature = "test-helpers"))]
#[must_use]
pub fn directory_with_tls_kx_floor(min_tls_kx: &str) -> VerifiedMultiHopDirectory {
    let mut dir = crate::plan::fixture::directory(Vec::new());
    dir.client_floor = Some(warren_discovery_core::ClientFloorV3 {
        min_seal_suite: None,
        min_tls_kx: Some(min_tls_kx.to_owned()),
    });
    dir
}

#[cfg(test)]
mod tests {
    use warren_discovery_core::ClientFloorV3;
    use warrenguard_transport::KxFloorChange;

    use super::*;
    use crate::plan::fixture;

    fn directory_with(
        min_seal_suite: Option<u16>,
        min_tls_kx: Option<&str>,
    ) -> VerifiedMultiHopDirectory {
        let mut dir = fixture::directory(Vec::new());
        dir.client_floor = Some(ClientFloorV3 {
            min_seal_suite,
            min_tls_kx: min_tls_kx.map(str::to_owned),
        });
        dir
    }

    fn lowest() -> SharedClientFloors {
        SharedClientFloors::new(ClientFloors::compiled(KemSuite::Dhkem, KxFloor::Classical))
    }

    #[test]
    fn a_signed_floor_raise_is_applied_and_a_signed_floor_drop_is_ignored() {
        let floors = lowest();
        assert!(apply_directory_floor(&floors, &directory_with(None, Some("hybrid"))).raised());
        assert_eq!(floors.current().tls_kx(), KxFloor::Hybrid);

        let later = apply_directory_floor(&floors, &directory_with(None, Some("classical")));
        assert!(!later.raised() && !later.refused());
        assert_eq!(
            floors.current().tls_kx(),
            KxFloor::Hybrid,
            "a later directory naming the classical floor lowers nothing"
        );
        assert_eq!(floors.current().seal(), KemSuite::Dhkem);
    }

    #[test]
    fn a_directory_without_a_floor_or_with_an_unknown_member_changes_only_what_it_can() {
        let floors = lowest();
        let mut bare = fixture::directory(Vec::new());
        bare.client_floor = None;
        let outcome = apply_directory_floor(&floors, &bare);
        assert_eq!((outcome.seal, outcome.tls_kx), (None, None));

        let outcome = apply_directory_floor(
            &floors,
            &directory_with(Some(KemSuite::XWing768.id()), Some("hybrid-1024")),
        );
        assert!(outcome.refused() && outcome.raised());
        assert_eq!(
            floors.current(),
            ClientFloors::compiled(KemSuite::XWing768, KxFloor::Classical),
            "the unknown key-exchange member is refused alone"
        );
    }

    /// Through the process holder, as the desktop and Android main sessions
    /// build their configuration from [`session_floors`]. Only the
    /// key-exchange floor is raised, which every loopback exit of these
    /// tests passes (they negotiate the hybrid), so the process-wide raise
    /// disturbs no other test.
    #[test]
    fn a_directory_raising_the_key_exchange_floor_makes_the_next_main_dial_hybrid() {
        let next_dial = || session_floors(KemSuite::DEFAULT_FLOOR).at_dial();
        assert_eq!(
            session_floors(KemSuite::Dhkem).min_tls_kx,
            KxFloor::Classical
        );

        let raised = adopt_directory_floor(&directory_with_tls_kx_floor("hybrid"));
        assert!(!raised.refused());
        assert_eq!(next_dial().tls_kx(), KxFloor::Hybrid);
        assert_eq!(next_dial().seal(), KemSuite::DEFAULT_FLOOR);

        let later = adopt_directory_floor(&directory_with_tls_kx_floor("classical"));
        assert_eq!(later.tls_kx, Some(Ok(KxFloorChange::Kept)));
        assert_eq!(
            next_dial().tls_kx(),
            KxFloor::Hybrid,
            "a later directory naming the classical floor leaves the next dial hybrid"
        );
    }
}
