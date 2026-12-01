//! A NAT-PMP gateway reached through the consent path, for tests: it grants
//! every Map and remembers what it was asked.

use std::sync::{Arc, Mutex};

use warrenguard_natpmp_client::GatewayTransport;
use warrenguard_natpmp_protocol::{ResultCode, serialize_response};

/// A gateway reached through the consent path: records the ports its
/// flows were opened for and grants `external_port` to every Map.
#[derive(Clone, Default)]
pub(crate) struct ConsentGateway {
    pub(crate) opened: Arc<Mutex<Vec<u16>>>,
    /// The suggested external port of every Map, in order.
    pub(crate) suggested: Arc<Mutex<Vec<u16>>>,
    pub(crate) external_port: u16,
    /// The lifetime of every Map, deletes included, in order.
    pub(crate) lifetimes: Arc<Mutex<Vec<u32>>>,
    /// Leaves every delete unanswered.
    pub(crate) silent_on_deletes: bool,
}

struct ConsentFlow {
    answer: Option<Vec<u8>>,
    external_port: u16,
    suggested: Arc<Mutex<Vec<u16>>>,
    lifetimes: Arc<Mutex<Vec<u32>>>,
    silent_on_deletes: bool,
}

impl GatewayTransport for ConsentGateway {
    fn open(
        &self,
        internal_port: u16,
    ) -> warrenguard_natpmp_client::BoxFuture<
        '_,
        std::io::Result<Box<dyn warrenguard_natpmp_client::GatewayFlow>>,
    > {
        self.opened
            .lock()
            .expect("test lock poisoned")
            .push(internal_port);
        let flow: Box<dyn warrenguard_natpmp_client::GatewayFlow> = Box::new(ConsentFlow {
            answer: None,
            external_port: self.external_port,
            suggested: Arc::clone(&self.suggested),
            lifetimes: Arc::clone(&self.lifetimes),
            silent_on_deletes: self.silent_on_deletes,
        });
        Box::pin(async move { Ok(flow) })
    }
}

impl warrenguard_natpmp_client::GatewayFlow for ConsentFlow {
    fn send<'a>(
        &'a mut self,
        datagram: &'a [u8],
    ) -> warrenguard_natpmp_client::BoxFuture<'a, std::io::Result<()>> {
        if let Ok(warrenguard_natpmp_protocol::Request::Map {
            proto,
            internal_port,
            lifetime_secs,
            suggested_external_port,
        }) = warrenguard_natpmp_protocol::parse_request(datagram)
        {
            self.suggested
                .lock()
                .expect("test lock poisoned")
                .push(suggested_external_port);
            self.lifetimes
                .lock()
                .expect("test lock poisoned")
                .push(lifetime_secs);
            if lifetime_secs == 0 && self.silent_on_deletes {
                return Box::pin(async { Ok(()) });
            }
            self.answer = Some(serialize_response(
                &warrenguard_natpmp_protocol::Response::Map {
                    proto,
                    result_code: ResultCode::Success,
                    epoch_secs: 0,
                    internal_port,
                    external_port: self.external_port,
                    lifetime_secs,
                    rate_limit: None,
                },
            ));
        }
        Box::pin(async { Ok(()) })
    }

    fn recv<'a>(
        &'a mut self,
        buf: &'a mut [u8],
    ) -> warrenguard_natpmp_client::BoxFuture<'a, std::io::Result<usize>> {
        let answer = self.answer.take();
        Box::pin(async move {
            match answer {
                Some(answer) => {
                    buf[..answer.len()].copy_from_slice(&answer);
                    Ok(answer.len())
                }
                None => std::future::pending().await,
            }
        })
    }
}
