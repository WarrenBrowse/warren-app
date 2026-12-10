use super::{FirewallArguments, FirewallPolicy};
use crate::split_tunnel;
use ipnetwork::IpNetwork;
use nftnl::{
    Batch, Chain, FinalizedBatch, ProtoFamily, Rule, Table,
    expr::{self, IcmpCode, Payload, RejectionType, Verdict},
    nft_expr, table,
};
use std::{
    env,
    ffi::{CStr, CString},
    fs, io,
    net::{IpAddr, Ipv4Addr},
    sync::LazyLock,
};
use talpid_cgroup::v2::CGroup2;
use talpid_dns::ResolvedDnsConfig;
use talpid_tunnel::TunnelMetadata;
use talpid_types::net::{
    ALLOWED_IN_TUNNEL_LAN_NETS, ALLOWED_LAN_MULTICAST_NETS, ALLOWED_LAN_NETS, AllowedEndpoint,
    AllowedTunnelTraffic, Endpoint, TransportProtocol,
};
use talpid_types::split_tunnel::INCLUDE_FWMARK;

/// Priority for rules that tag split tunneling packets. Equals NF_IP_PRI_MANGLE.
const MANGLE_CHAIN_PRIORITY: i32 = libc::NF_IP_PRI_MANGLE;
const PREROUTING_CHAIN_PRIORITY: i32 = libc::NF_IP_PRI_CONNTRACK + 1;
const PROC_SYS_NET_IPV4_CONF_SRC_VALID_MARK: &str = "/proc/sys/net/ipv4/conf/all/src_valid_mark";
const PROC_SYS_NET_IPV4_CONF_ARP_IGNORE: &str = "/proc/sys/net/ipv4/conf/all/arp_ignore";

/// Results returned by functions interacting with Linux netfilter.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors that can happen when interacting with Linux netfilter.
#[derive(thiserror::Error, Debug)]
pub enum Error {
    /// Unable to open netlink socket to netfilter.
    #[error("Unable to open netlink socket to netfilter")]
    NetlinkOpenError(#[source] io::Error),

    /// Unable to send netlink command to netfilter.
    #[error("Unable to send netlink command to netfilter")]
    NetlinkSendError(#[source] io::Error),

    /// Error while reading from netlink socket.
    #[error("Error while reading from netlink socket")]
    NetlinkRecvError(#[source] io::Error),

    /// Error while processing an incoming netlink message.
    #[error("Error while processing an incoming netlink message")]
    ProcessNetlinkError(#[source] io::Error),

    /// Failed to verify that our tables are set. Probably means that
    /// it's the host that does not support nftables properly.
    #[error("Failed to set firewall rules")]
    NetfilterTableNotSetError,

    /// Our table is still present after a reset. The kill-switch block
    /// rules would remain in place and keep traffic blocked after
    /// disconnect.
    #[error("Failed to remove firewall rules")]
    NetfilterTableStillPresentError,

    /// Unable to translate network interface name into index.
    #[error("Unable to translate network interface name \"{0}\" into index")]
    LookupIfaceIndexError(String, #[source] crate::linux::IfaceIndexLookupError),
}

/// TODO(linus): This crate is not supposed to be Mullvad-aware. So at some point this should be
/// replaced by allowing the table name to be configured from the public API of this crate.
///
/// Scoped to the product environment: the table is one per machine and
/// `remove_table` deletes it BY NAME, so a beta daemon sharing prod's name
/// would tear down prod's kill-switch. Production keeps the bare historical
/// name, otherwise an upgrade would strand its existing rules under a name
/// nothing cleans up any more.
fn table_name() -> &'static CStr {
    static NAME: LazyLock<CString> = LazyLock::new(|| {
        CString::new(warren_product_env::FIREWALL_ID).expect("a firewall id has no interior nul")
    });
    &NAME
}
const IN_CHAIN_NAME: &CStr = c"input";
const OUT_CHAIN_NAME: &CStr = c"output";
const FORWARD_CHAIN_NAME: &CStr = c"forward";
const PREROUTING_CHAIN_NAME: &CStr = c"prerouting";
const MANGLE_CHAIN_NAME: &CStr = c"mangle";
const NAT_CHAIN_NAME: &CStr = c"nat";
const POSTROUTING_CHAIN_NAME: &CStr = c"postrouting";
const POSTNAT_CHAIN_NAME: &CStr = c"postnat";
const RAW_OUT_CHAIN_NAME: &CStr = c"rawoutput";

/// Allows controlling whether firewall rules should have packet counters or not from an env
/// variable. Useful for debugging the rules.
static ADD_COUNTERS: LazyLock<bool> = LazyLock::new(|| {
    env::var("TALPID_FIREWALL_DEBUG")
        .map(|v| v != "0")
        .unwrap_or(false)
});

static DONT_SET_SRC_VALID_MARK: LazyLock<bool> = LazyLock::new(|| {
    env::var("TALPID_FIREWALL_DONT_SET_SRC_VALID_MARK")
        .map(|v| v != "0")
        .unwrap_or(false)
});
static DONT_SET_ARP_IGNORE: LazyLock<bool> = LazyLock::new(|| {
    env::var("TALPID_FIREWALL_DONT_SET_ARP_IGNORE")
        .map(|v| v != "0")
        .unwrap_or(false)
});

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum Direction {
    In,
    Out,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum End {
    Src,
    Dst,
}

/// The Linux implementation for the firewall and DNS.
pub struct Firewall {
    /// Firewall mark is used to mark traffic which should be able to bypass the tunnel
    fwmark: u32,
    /// The cgroup2 used for split tunneling.
    /// Traffic from processes in this cgroup2 should be allowed outside the tunnel.
    excluded_cgroup2: Option<CGroup2>,
    /// The net_cls id of the v1 cgroup used for split tunneling.
    /// This is used as a fallback to [`Self::excluded_cgroup2`] since old kernels don't support cgroups v2.
    net_cls: Option<u32>,
    /// The cgroup2 whose processes alone are tunneled while [`Self::include_only`] holds.
    included_cgroup2: Option<CGroup2>,
    /// "VPN only for these apps": only the included cgroup's traffic is kept
    /// in the tunnel, everything else leaves outside it. Exclusion is off
    /// meanwhile, so the two modes never shape the same policy.
    include_only: bool,
}

impl Firewall {
    /// Create a `Firewall` from a `FirewallArguments`.
    ///
    /// A block the daemon keeps becomes its own here, with its API endpoint
    /// admitted. The block in force may be the early-boot unit's, which systemd
    /// runs again before every start of the daemon, a `systemctl restart`
    /// included, and which admits no endpoint: left in place until the first
    /// connecting policy, it refuses the daemon's first token round, and the
    /// tunnel waits for the next one. The programs of the exclusion group pass
    /// this block as they pass every blocked policy of the daemon, and
    /// include-only takes effect from the next policy. When this policy cannot
    /// be applied, the block in force stays and the daemon starts all the same.
    pub fn from_args(args: FirewallArguments) -> Result<Self> {
        let mut firewall = Firewall::new(
            args.linux_ids.fwmark,
            args.linux_ids.excluded_cgroup2,
            args.linux_ids.net_cls,
        )?;
        firewall.included_cgroup2 = args.linux_ids.included_cgroup2;
        if let super::InitialFirewallState::Blocked(allowed_endpoint) = args.initial_state {
            log::info!("Applying the kept blocked firewall policy, the API endpoint admitted");
            if let Err(error) = firewall.apply_policy(FirewallPolicy::Blocked {
                allow_lan: args.allow_lan,
                lan_networks: args.lan_networks,
                allowed_endpoint: Some(allowed_endpoint),
            }) {
                log::error!(
                    "Failed to apply the kept blocked firewall policy, the block in force stays: {error}"
                );
            }
        }
        Ok(firewall)
    }

    /// Create a `Firewall`.
    ///
    /// - `fwmark` is the metadata mark used by nft to allow some packets outside the tunnel.
    /// - `excluded_cgroup2` is the cgroup2 used by nft to apply `fwmark` on some packets.
    pub fn new(
        fwmark: u32,
        excluded_cgroup2: Option<CGroup2>,
        net_cls: Option<u32>,
    ) -> Result<Self> {
        if cfg!(not(feature = "cgroup2")) && excluded_cgroup2.is_some() {
            log::error!("cgroup2 support disabled, but excluded_cgroup2 was provided");
        }

        Ok(Firewall {
            fwmark,
            excluded_cgroup2,
            net_cls,
            included_cgroup2: None,
            include_only: false,
        })
    }

    /// Chooses between the full tunnel (with launch-based exclusion) and
    /// include-only for the policies applied from now on.
    pub fn set_include_only(&mut self, include_only: bool) {
        self.include_only = include_only;
    }

    /// Whether include-only can select anything: without the included
    /// cgroup, no rule could tell an included app from the rest.
    pub fn can_include(&self) -> bool {
        self.included_cgroup2.is_some()
    }

    /// Apply a [`FirewallPolicy`] by setting up [`table_name`] nftable.
    pub fn apply_policy(&mut self, policy: FirewallPolicy) -> Result<()> {
        let table = Table::new(table_name(), ProtoFamily::Inet);
        let batch = PolicyBatch::new(&table).finalize(&policy, self)?;
        Self::send_and_process(&batch)?;
        Self::apply_kernel_config(&policy);
        apply_tailnet_routes(tailnet_interfaces(&policy).first().map(String::as_str));
        self.verify_tables(&[table_name()])
    }

    /// Remove [`table_name`] nftable.
    pub fn reset_policy(&mut self) -> Result<()> {
        let table = Table::new(table_name(), ProtoFamily::Inet);
        let mut batch = Batch::new();

        // Our batch will add and remove the table even though the goal is just to remove
        // it. This because only removing it throws a strange error if the
        // table does not exist.
        batch.add(&table, nftnl::MsgType::Add);
        batch.add(&table, nftnl::MsgType::Del);

        let batch = batch.finalize();

        log::debug!("Removing table and chain from netfilter");
        Self::send_and_process(&batch)?;
        apply_tailnet_routes(None);

        // Confirm the table is actually gone. The apply path verifies the
        // table is present after applying; teardown must symmetrically confirm
        // removal, because a silently-failed delete leaves the default-drop
        // chains in place and keeps the kill-switch blocking traffic after
        // disconnect (the "no internet after disconnect" failure class).
        self.verify_table_removed(table_name())
    }

    /// Recovery: remove the nftables table of EVERY product environment.
    ///
    /// [`Self::reset_policy`] only removes this build's table, so a block left
    /// by another environment (or by an install that has since been replaced)
    /// keeps dropping traffic with nothing left on the machine that knows how
    /// to remove it.
    pub fn reset_policy_all_generations(&mut self) -> Result<()> {
        let mut first_error = None;

        for env in warren_product_env::ALL {
            let name = CString::new(env.firewall_id()).expect("a firewall id has no interior nul");
            let table = Table::new(&name, ProtoFamily::Inet);
            let mut batch = Batch::new();
            batch.add(&table, nftnl::MsgType::Add);
            batch.add(&table, nftnl::MsgType::Del);

            log::debug!("Removing netfilter table {}", env.firewall_id());
            // Sweep every environment before reporting: stopping at the first
            // failure would leave the remaining tables blocking. The locks
            // go too: recovery hands the whole machine back.
            if let Err(error) = Self::send_and_process(&batch.finalize())
                .and_then(|()| self.verify_table_removed(&name))
                .and_then(|()| remove_app_lock(env.firewall_id()))
            {
                first_error.get_or_insert(error);
            }
        }

        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn apply_kernel_config(policy: &FirewallPolicy) {
        if *DONT_SET_SRC_VALID_MARK {
            log::debug!("Not setting src_valid_mark");
        } else if let FirewallPolicy::Connecting { .. } = policy
            && let Err(err) = set_src_valid_mark_sysctl()
        {
            log::error!("Failed to apply src_valid_mark: {}", err);
        }

        // When we have a tunnel with an IP configured, we configure the system
        // to not reply to arp requests for this tunnel IP *on other interfaces*.
        // By default, Linux responds to incoming arp requests for any IP configured on any
        // interface on the system. This makes it possible to via ARP-pinging figure out the
        // VPN in-tunnel IP by spamming ARP requests to any physical interface on the device.
        //
        // We never store the initial value and restore it. We deem the default value
        // to be too relaxed and don't see any reason why anyone would want a more relaxed
        // setting than the one we are setting here.
        if *DONT_SET_ARP_IGNORE {
            log::debug!("Not setting arp_ignore");
        } else if let FirewallPolicy::Connecting { .. } | FirewallPolicy::Connected { .. } = policy
            && let Err(err) = lock_down_arp_ignore_sysctl()
        {
            log::error!("Failed to apply arp_ignore: {}", err);
        }
    }

    /// Send a [`nftnl::FinalizedBatch`] to the kernel and process the result.
    pub fn send_and_process(batch: &FinalizedBatch) -> Result<()> {
        // Create a netlink socket to netfilter.
        let socket = mnl::Socket::new(mnl::Bus::Netfilter).map_err(Error::NetlinkOpenError)?;
        let portid = socket.portid();

        // Send all the bytes in the batch.
        socket.send_all(batch).map_err(Error::NetlinkSendError)?;

        // TODO: this buffer must be aligned to nlmsghdr
        let mut buffer = vec![0; nftnl::nft_nlmsg_maxsize() as usize];
        let mut expected_seqs = batch.sequence_numbers();

        // Process acknowledgment messages from netfilter.
        while !expected_seqs.is_empty() {
            for message in socket
                .recv(&mut buffer[..])
                .map_err(Error::NetlinkSendError)?
            {
                let message = message.map_err(Error::ProcessNetlinkError)?;
                let expected_seq = expected_seqs.next().expect("Unexpected ACK");
                // Validate sequence number and check for error messages
                mnl::cb_run(message, expected_seq, portid).map_err(Error::ProcessNetlinkError)?;
            }
        }
        Ok(())
    }

    /// Enumerate the netfilter tables currently present in the inet family.
    fn fetch_table_set(&self) -> Result<std::collections::HashSet<CString>> {
        let socket = mnl::Socket::new(mnl::Bus::Netfilter).map_err(Error::NetlinkOpenError)?;
        let portid = socket.portid();
        let seq = 1;

        let get_tables_msg = table::get_tables_nlmsg(seq);
        socket
            .send(&get_tables_msg)
            .map_err(Error::NetlinkSendError)?;

        let mut table_set = std::collections::HashSet::new();
        let mut buffer = vec![0; nftnl::nft_nlmsg_maxsize() as usize];

        // Process acknowledgment messages from netfilter.
        for message in socket
            .recv(&mut buffer[..])
            .map_err(Error::NetlinkRecvError)?
        {
            let message = message.map_err(Error::ProcessNetlinkError)?;
            // Validate sequence number and check for error messages
            mnl::cb_run2(message, seq, portid, table::get_tables_cb, &mut table_set)
                .map_err(Error::ProcessNetlinkError)?;
        }
        Ok(table_set)
    }

    fn verify_tables(&self, expected_tables: &[&CStr]) -> Result<()> {
        let table_set = self.fetch_table_set()?;

        for expected_table in expected_tables {
            if !table_set.contains(*expected_table) {
                log::error!(
                    "Expected '{}' netfilter table to be set, but it is not",
                    expected_table.to_string_lossy()
                );
                return Err(Error::NetfilterTableNotSetError);
            }
        }
        Ok(())
    }

    fn verify_table_removed(&self, expected_table: &CStr) -> Result<()> {
        let table_set = self.fetch_table_set()?;

        if table_set.contains(expected_table) {
            log::error!(
                "'{}' netfilter table is still present after reset",
                expected_table.to_string_lossy()
            );
            return Err(Error::NetfilterTableStillPresentError);
        }
        Ok(())
    }
}

struct PolicyBatch<'a> {
    batch: Batch,
    in_chain: Chain<'a>,
    out_chain: Chain<'a>,
    forward_chain: Chain<'a>,
    prerouting_chain: Chain<'a>,
    mangle_chain: Chain<'a>,
    nat_chain: Chain<'a>,
    postrouting_chain: Chain<'a>,
    /// After source NAT, so it judges the address a packet leaves with.
    postnat_chain: Chain<'a>,
    /// Locally sent packets before connection tracking sees them.
    raw_out_chain: Chain<'a>,
}

impl<'a> PolicyBatch<'a> {
    /// Bootstrap a new nftnl message batch object and add the initial messages creating the
    /// table and chains.
    pub fn new(table: &'a Table) -> Self {
        let mut batch = Batch::new();

        // Create the table if it does not exist and clear it otherwise.
        batch.add(table, nftnl::MsgType::Add);
        batch.add(table, nftnl::MsgType::Del);
        batch.add(table, nftnl::MsgType::Add);

        let mut prerouting_chain = Chain::new(PREROUTING_CHAIN_NAME, table);
        prerouting_chain.set_hook(nftnl::Hook::PreRouting, PREROUTING_CHAIN_PRIORITY);
        prerouting_chain.set_type(nftnl::ChainType::Filter);
        batch.add(&prerouting_chain, nftnl::MsgType::Add);

        let mut out_chain = Chain::new(OUT_CHAIN_NAME, table);
        out_chain.set_hook(nftnl::Hook::Out, 0);
        out_chain.set_policy(nftnl::Policy::Drop);
        batch.add(&out_chain, nftnl::MsgType::Add);

        let mut in_chain = Chain::new(IN_CHAIN_NAME, table);
        in_chain.set_hook(nftnl::Hook::In, 0);
        in_chain.set_policy(nftnl::Policy::Drop);
        batch.add(&in_chain, nftnl::MsgType::Add);

        let mut forward_chain = Chain::new(FORWARD_CHAIN_NAME, table);
        forward_chain.set_hook(nftnl::Hook::Forward, 0);
        forward_chain.set_policy(nftnl::Policy::Drop);
        batch.add(&forward_chain, nftnl::MsgType::Add);

        let mut mangle_chain = Chain::new(MANGLE_CHAIN_NAME, table);
        mangle_chain.set_hook(nftnl::Hook::Out, MANGLE_CHAIN_PRIORITY);
        mangle_chain.set_type(nftnl::ChainType::Route);
        mangle_chain.set_policy(nftnl::Policy::Accept);
        batch.add(&mangle_chain, nftnl::MsgType::Add);

        let mut nat_chain = Chain::new(NAT_CHAIN_NAME, table);
        nat_chain.set_hook(nftnl::Hook::PostRouting, libc::NF_IP_PRI_NAT_SRC);
        nat_chain.set_type(nftnl::ChainType::Nat);
        nat_chain.set_policy(nftnl::Policy::Accept);
        batch.add(&nat_chain, nftnl::MsgType::Add);

        // The output hook sees the device a packet was routed to before the
        // mangle chain re-marked it; only postrouting sees where it leaves.
        let mut postrouting_chain = Chain::new(POSTROUTING_CHAIN_NAME, table);
        postrouting_chain.set_hook(nftnl::Hook::PostRouting, libc::NF_IP_PRI_FILTER);
        postrouting_chain.set_type(nftnl::ChainType::Filter);
        postrouting_chain.set_policy(nftnl::Policy::Accept);
        batch.add(&postrouting_chain, nftnl::MsgType::Add);

        // Past the masquerade of the nat chain: a packet that leaves through
        // it with a physical source is not judged by the address it had.
        let mut postnat_chain = Chain::new(POSTNAT_CHAIN_NAME, table);
        postnat_chain.set_hook(nftnl::Hook::PostRouting, libc::NF_IP_PRI_NAT_SRC + 1);
        postnat_chain.set_type(nftnl::ChainType::Filter);
        postnat_chain.set_policy(nftnl::Policy::Accept);
        batch.add(&postnat_chain, nftnl::MsgType::Add);

        // Before connection tracking: a source changed here is the one the
        // packet's connection is looked up by.
        let mut raw_out_chain = Chain::new(RAW_OUT_CHAIN_NAME, table);
        raw_out_chain.set_hook(nftnl::Hook::Out, libc::NF_IP_PRI_RAW);
        raw_out_chain.set_type(nftnl::ChainType::Filter);
        raw_out_chain.set_policy(nftnl::Policy::Accept);
        batch.add(&raw_out_chain, nftnl::MsgType::Add);

        PolicyBatch {
            batch,
            in_chain,
            out_chain,
            forward_chain,
            prerouting_chain,
            mangle_chain,
            nat_chain,
            postrouting_chain,
            postnat_chain,
            raw_out_chain,
        }
    }

    /// Finalize the nftnl message batch by adding every firewall rule needed to satisfy the given
    /// policy.
    pub fn finalize(
        mut self,
        policy: &FirewallPolicy,
        firewall: &Firewall,
    ) -> Result<FinalizedBatch> {
        self.add_loopback_rules()?;
        let include_only = firewall.include_only.then_some(&firewall.included_cgroup2);
        match include_only {
            Some(included_cgroup2) => {
                for rule in include_only_head(policy) {
                    self.add_include_only_rule(&rule, included_cgroup2.as_ref())?;
                }
            }
            // TODO: Investigate if these rules could/should be handled by PidManager instead.
            // It would allow for the firewall to be set up in a secure way even though split
            // tunneling does not work, which is okay. It would also allow us to de-duplicate
            // some copy-paste code which is present both in this module and in PidManager ..
            None => self.add_split_tunneling_rules(policy, firewall)?,
        }
        self.add_dhcp_client_rules();
        self.add_ndp_rules();
        self.add_policy_specific_rules(policy, firewall.fwmark, include_only.is_some())?;

        Ok(self.batch.finalize())
    }

    /// Adds one include-only rule. `included_cgroup2` is `None` when the
    /// cgroup could not be set up: no process can then be included, so the
    /// socket selector is left out and the other rules match nothing.
    fn add_include_only_rule(
        &mut self,
        rule: &IncludeRule<'_>,
        included_cgroup2: Option<&CGroup2>,
    ) -> Result<()> {
        match *rule {
            IncludeRule::TunnelDnsAsIncluded(server) => {
                // Every port, not only 53: a resolver reached over TLS or by
                // anything else must not take the physical route either.
                let mut nft_rule = Rule::new(&self.mangle_chain);
                check_ip(&mut nft_rule, End::Dst, server);
                set_include_marks(&mut nft_rule);
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::MarkIncludedSockets => {
                let Some(cgroup) = included_cgroup2 else {
                    return Ok(());
                };
                // `level 1`: the included cgroup sits right under the root and
                // every process launched in it stays in it (see the exclusion
                // selector below for the kernel rules this relies on).
                let mut nft_rule = Rule::new(&self.mangle_chain);
                nft_rule.add_expr(&nft_expr!(socket cgroupv2 level 1));
                nft_rule.add_expr(&nft_expr!(cmp == cgroup.inode()));
                set_include_marks(&mut nft_rule);
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::RemarkIncludedConnections => {
                // Packets with no full socket (a TCP reset from a timewait
                // socket, for one) still belong to their connection.
                let mut nft_rule = Rule::new(&self.mangle_chain);
                check_ct_included(&mut nft_rule);
                nft_rule.add_expr(&nft_expr!(immediate data INCLUDE_FWMARK));
                nft_rule.add_expr(&nft_expr!(meta mark set));
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::RejectIncluded => {
                let mut nft_rule = Rule::new(&self.out_chain);
                check_ct_included(&mut nft_rule);
                add_verdict(
                    &mut nft_rule,
                    &Verdict::Reject(RejectionType::Icmp(IcmpCode::PortUnreach)),
                );
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::AcceptIncludedDns(server) => {
                for protocol in [TransportProtocol::Udp, TransportProtocol::Tcp] {
                    let mut nft_rule = Rule::new(&self.out_chain);
                    check_ct_included(&mut nft_rule);
                    check_port(&mut nft_rule, protocol, End::Dst, 53);
                    check_ip(&mut nft_rule, End::Dst, server);
                    add_verdict(&mut nft_rule, &Verdict::Accept);
                    self.batch.add(&nft_rule, nftnl::MsgType::Add);
                }
            }
            IncludeRule::RejectIncludedOtherDns => {
                for protocol in [TransportProtocol::Udp, TransportProtocol::Tcp] {
                    let mut nft_rule = Rule::new(&self.out_chain);
                    check_ct_included(&mut nft_rule);
                    check_port(&mut nft_rule, protocol, End::Dst, 53);
                    add_verdict(
                        &mut nft_rule,
                        &Verdict::Reject(RejectionType::Icmp(IcmpCode::PortUnreach)),
                    );
                    self.batch.add(&nft_rule, nftnl::MsgType::Add);
                }
            }
            IncludeRule::AcceptIncluded => {
                let mut nft_rule = Rule::new(&self.out_chain);
                check_ct_included(&mut nft_rule);
                add_verdict(&mut nft_rule, &Verdict::Accept);
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::DropIncludedOffTunnel(tunnel) => {
                let mut nft_rule = Rule::new(&self.postrouting_chain);
                check_not_iface(&mut nft_rule, Direction::Out, "lo")?;
                if let Some(tunnel) = tunnel {
                    check_not_iface(&mut nft_rule, Direction::Out, tunnel)?;
                }
                check_ct_included(&mut nft_rule);
                add_verdict(&mut nft_rule, &Verdict::Drop);
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::DropIncludedArrivingOffTunnel(tunnel) => {
                let mut nft_rule = Rule::new(&self.in_chain);
                if let Some(tunnel) = tunnel {
                    check_not_iface(&mut nft_rule, Direction::In, tunnel)?;
                }
                check_ct_included(&mut nft_rule);
                add_verdict(&mut nft_rule, &Verdict::Drop);
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::DropArrivalsForIncludedSockets(tunnel) => {
                let Some(cgroup) = included_cgroup2 else {
                    return Ok(());
                };
                // The input hook looks the receiving socket up, listeners
                // included, so a connection to an included app's open port
                // never starts outside the tunnel.
                let mut nft_rule = Rule::new(&self.in_chain);
                if let Some(tunnel) = tunnel {
                    check_not_iface(&mut nft_rule, Direction::In, tunnel)?;
                }
                nft_rule.add_expr(&nft_expr!(socket cgroupv2 level 1));
                nft_rule.add_expr(&nft_expr!(cmp == cgroup.inode()));
                add_verdict(&mut nft_rule, &Verdict::Drop);
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::MarkArrivalsForIncludedSockets(tunnel) => {
                let Some(cgroup) = included_cgroup2 else {
                    return Ok(());
                };
                // The socket lookup finds the listener a new connection
                // arrives for, as it does in the input hook.
                let mut nft_rule = Rule::new(&self.prerouting_chain);
                check_iface(&mut nft_rule, Direction::In, tunnel)?;
                check_ct_new(&mut nft_rule);
                nft_rule.add_expr(&nft_expr!(socket cgroupv2 level 1));
                nft_rule.add_expr(&nft_expr!(cmp == cgroup.inode()));
                nft_rule.add_expr(&nft_expr!(immediate data INCLUDE_CT_MARK));
                nft_rule.add_expr(&nft_expr!(ct mark set));
                if *ADD_COUNTERS {
                    nft_rule.add_expr(&nft_expr!(counter));
                }
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::DropNewArrivalsNotIncluded(tunnel) => {
                let mut nft_rule = Rule::new(&self.in_chain);
                check_iface(&mut nft_rule, Direction::In, tunnel)?;
                check_ct_new(&mut nft_rule);
                nft_rule.add_expr(&nft_expr!(ct mark));
                nft_rule.add_expr(&nft_expr!(cmp != INCLUDE_CT_MARK));
                add_verdict(&mut nft_rule, &Verdict::Drop);
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::AnswerWildcardUdpFromTunnel(tunnel_ip) => {
                let Some(cgroup) = included_cgroup2 else {
                    return Ok(());
                };
                let mut nft_rule = Rule::new(&self.raw_out_chain);
                nft_rule.add_expr(&nft_expr!(meta nfproto));
                nft_rule.add_expr(&nft_expr!(cmp == libc::NFPROTO_IPV4 as u8));
                nft_rule.add_expr(&nft_expr!(meta l4proto));
                nft_rule.add_expr(&nft_expr!(cmp == libc::IPPROTO_UDP as u8));
                check_not_iface(&mut nft_rule, Direction::Out, "lo")?;
                nft_rule.add_expr(&nft_expr!(socket cgroupv2 level 1));
                nft_rule.add_expr(&nft_expr!(cmp == cgroup.inode()));
                nft_rule.add_expr(&nft_expr!(socket(nftnl::expr::SocketKey::Wildcard) level 0));
                nft_rule.add_expr(&nft_expr!(cmp == 1u8));
                nft_rule.add_expr(&nft_expr!(immediate data tunnel_ip.octets()));
                nft_rule.add_expr(&SetIpv4Source);
                if *ADD_COUNTERS {
                    nft_rule.add_expr(&nft_expr!(counter));
                }
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::RemarkIncludedReplies(tunnel) => {
                // Replies carry the include mark so a strict reverse-path
                // check finds their source through the tunnel table.
                let mut nft_rule = Rule::new(&self.prerouting_chain);
                check_iface(&mut nft_rule, Direction::In, tunnel)?;
                check_ct_included(&mut nft_rule);
                nft_rule.add_expr(&nft_expr!(immediate data INCLUDE_FWMARK));
                nft_rule.add_expr(&nft_expr!(meta mark set));
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::MasqueradeIncludedIntoTunnel(tunnel) => {
                // An included socket connects before its first packet is
                // marked, so it carries the physical source address `main`
                // chose; the exit must see the tunnel's instead.
                let mut nft_rule = Rule::new(&self.nat_chain);
                check_iface(&mut nft_rule, Direction::Out, tunnel)?;
                check_ct_included(&mut nft_rule);
                nft_rule.add_expr(&nft_expr!(masquerade));
                self.batch.add(&nft_rule, nftnl::MsgType::Add);
            }
            IncludeRule::BlockTunnelAddressProbes(tunnel) => {
                self.add_block_cve_2019_14899(tunnel);
            }
            IncludeRule::AcceptNotIncluded => {
                for chain in [&self.out_chain, &self.forward_chain, &self.in_chain] {
                    let mut nft_rule = Rule::new(chain);
                    nft_rule.add_expr(&nft_expr!(ct mark));
                    nft_rule.add_expr(&nft_expr!(cmp != INCLUDE_CT_MARK));
                    add_verdict(&mut nft_rule, &Verdict::Accept);
                    self.batch.add(&nft_rule, nftnl::MsgType::Add);
                }
            }
        }
        Ok(())
    }

    /// Allow split-tunneled traffic outside the tunnel.
    fn add_split_tunneling_rules(
        &mut self,
        policy: &FirewallPolicy,
        firewall: &Firewall,
    ) -> Result<()> {
        if cfg!(feature = "cgroup2")
            && let Some(cgroup2) = &firewall.excluded_cgroup2
        {
            self.add_actual_split_tunneling_rules(policy, firewall.fwmark, |rule| {
                // 1. From Linux kernel documentation:
                // cgroup(2) is a mechanism to organize processes hierarchically ... cgroups form a tree structure and
                // every process in the system belongs to one and only one cgroup ... On creation, all processes are put
                // in the cgroup that the parent process belongs to at the time.
                //
                // 2. From `man nft` on "Socket expression":
                // .. You can also use it [socket expression] to match on the socket cgroupv2 at a given ancestor level,
                // e.g. if the socket belongs to cgroupv2 a/b, ancestor level 1 checks for a matching on cgroup a and
                // ancestor level 2 checks for a matching on cgroup b.
                //
                // 3. Since the current split-tunnel implementation spawn each split process into the same cgroup2, the
                // nftables rule does not have to look at any level of ancestry away *from* `cgroup`. This applies for
                // any sub-process that a split process may spawn, as per the kernel docs.
                //
                // Following from 1,2,3, `socket cgroupv2 level 1` should be fine here.
                rule.add_expr(&nft_expr!(socket cgroupv2 level 1));
                rule.add_expr(&nft_expr!(cmp == cgroup2.inode()));
            })?;
        } else if let Some(net_cls) = firewall.net_cls {
            self.add_actual_split_tunneling_rules(policy, firewall.fwmark, |rule| {
                // For cgroups v1, processes are assigned to a net_cls.                                                                                                      ║
                // This causes all packets sent by that process to be marked with the                                                                                        ║
                // cgroups classid (`net_cls`), which we can reference in nftables.
                rule.add_expr(&nft_expr!(meta cgroup));
                rule.add_expr(&nft_expr!(cmp == net_cls));
            })?;
        } else {
            log::warn!("no cgroups, skipping add_split_tunneling_rules");
        };

        Ok(())
    }

    /// Mark connections initated by processes matched by `add_selector_rules` with `fwmark`.
    fn add_actual_split_tunneling_rules(
        &mut self,
        policy: &FirewallPolicy,
        fwmark: u32,
        mut add_selector_rules: impl FnMut(&mut Rule<'_>),
    ) -> Result<()> {
        // Send select DNS requests in the tunnel
        if let FirewallPolicy::Connected {
            tunnel, dns_config, ..
        } = policy
        {
            for server in super::allowed_tunnel_dns(dns_config) {
                let allow_rule = allow_tunnel_dns_rule(
                    &self.mangle_chain,
                    &tunnel.interface,
                    TransportProtocol::Udp,
                    server,
                )?;
                self.batch.add(&allow_rule, nftnl::MsgType::Add);
                let allow_rule = allow_tunnel_dns_rule(
                    &self.mangle_chain,
                    &tunnel.interface,
                    TransportProtocol::Tcp,
                    server,
                )?;
                self.batch.add(&allow_rule, nftnl::MsgType::Add);
            }
        }

        // Split tunneled processes have their PIDs added to a cgroup (v1 or v2).
        //
        // This rule matches packets sent by those processes.
        // Packet will have two new marks applied to it, the `split_tunnel::MARK`
        // as a connection tracking mark and the `fwmark` as packet metadata.
        let mut rule = Rule::new(&self.mangle_chain);
        // Add rules for matching packets from a cgroup.
        // This is the only implementation detail of the split tunneling rule that differs between cgroup v1 and v2.
        add_selector_rules(&mut rule);
        // Loads `split_tunnel::MARK` into first nftnl register
        rule.add_expr(&nft_expr!(immediate data split_tunnel::MARK));
        // Sets `split_tunnel::MARK` as connection tracker mark
        rule.add_expr(&nft_expr!(ct mark set));
        // Loads `fwmark` into first nftnl register
        rule.add_expr(&nft_expr!(immediate data fwmark));
        // Sets `fwmark` as metadata mark for packet
        rule.add_expr(&nft_expr!(meta mark set));
        if *ADD_COUNTERS {
            rule.add_expr(&nft_expr!(counter));
        }
        self.batch.add(&rule, nftnl::MsgType::Add);

        for chain in &[&self.in_chain, &self.out_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            rule.add_expr(&nft_expr!(ct mark));
            rule.add_expr(&nft_expr!(cmp == split_tunnel::MARK));
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }

        // Block remaining marked outgoing in-tunnel traffic
        if let FirewallPolicy::Connected { tunnel, .. } = policy {
            let mut block_tunnel_rule = Rule::new(&self.nat_chain);
            check_iface(&mut block_tunnel_rule, Direction::Out, &tunnel.interface)?;
            block_tunnel_rule.add_expr(&nft_expr!(ct mark));
            block_tunnel_rule.add_expr(&nft_expr!(cmp == split_tunnel::MARK));
            add_verdict(&mut block_tunnel_rule, &Verdict::Drop);
            self.batch.add(&block_tunnel_rule, nftnl::MsgType::Add);
        }

        // Fix source IP address in rerouted packets using masquerade.
        // Don't masquerade packets on the loopback device.
        let mut rule = Rule::new(&self.nat_chain);

        let iface_index = crate::linux::iface_index("lo")
            .map_err(|e| Error::LookupIfaceIndexError("lo".to_string(), e))?;
        rule.add_expr(&nft_expr!(meta oif));
        rule.add_expr(&nft_expr!(cmp != iface_index));

        rule.add_expr(&nft_expr!(ct mark));
        rule.add_expr(&nft_expr!(cmp == split_tunnel::MARK));

        rule.add_expr(&nft_expr!(masquerade));
        if *ADD_COUNTERS {
            rule.add_expr(&nft_expr!(counter));
        }
        self.batch.add(&rule, nftnl::MsgType::Add);

        // Route incoming traffic correctly to prevent strict rpf from rejecting packets
        // for excluded processes
        if let FirewallPolicy::Connected { tunnel, .. } = policy {
            let mut prerouting_rule = Rule::new(&self.prerouting_chain);
            check_not_iface(&mut prerouting_rule, Direction::In, &tunnel.interface)?;
            prerouting_rule.add_expr(&nft_expr!(ct mark));
            prerouting_rule.add_expr(&nft_expr!(cmp == split_tunnel::MARK));
            prerouting_rule.add_expr(&nft_expr!(immediate data fwmark));
            prerouting_rule.add_expr(&nft_expr!(meta mark set));
            if *ADD_COUNTERS {
                prerouting_rule.add_expr(&nft_expr!(counter));
            }
            self.batch.add(&prerouting_rule, nftnl::MsgType::Add);
        }

        Ok(())
    }

    fn add_loopback_rules(&mut self) -> Result<()> {
        const LOOPBACK_IFACE_NAME: &str = "lo";
        self.batch.add(
            &allow_interface_rule(&self.out_chain, Direction::Out, LOOPBACK_IFACE_NAME)?,
            nftnl::MsgType::Add,
        );
        self.batch.add(
            &allow_interface_rule(&self.in_chain, Direction::In, LOOPBACK_IFACE_NAME)?,
            nftnl::MsgType::Add,
        );
        Ok(())
    }

    fn add_dhcp_client_rules(&mut self) {
        use self::TransportProtocol::Udp;
        // Outgoing DHCPv4 request
        for chain in &[&self.out_chain, &self.forward_chain] {
            let mut out_v4 = Rule::new(chain);
            check_port(&mut out_v4, Udp, End::Src, super::DHCPV4_CLIENT_PORT);
            check_ip(&mut out_v4, End::Dst, IpAddr::V4(Ipv4Addr::BROADCAST));
            check_port(&mut out_v4, Udp, End::Dst, super::DHCPV4_SERVER_PORT);
            add_verdict(&mut out_v4, &Verdict::Accept);
            self.batch.add(&out_v4, nftnl::MsgType::Add);
        }
        // Incoming DHCPv4 response
        for chain in &[&self.in_chain, &self.forward_chain] {
            let mut in_v4 = Rule::new(chain);
            check_port(&mut in_v4, Udp, End::Src, super::DHCPV4_SERVER_PORT);
            check_port(&mut in_v4, Udp, End::Dst, super::DHCPV4_CLIENT_PORT);
            add_verdict(&mut in_v4, &Verdict::Accept);
            self.batch.add(&in_v4, nftnl::MsgType::Add);
        }
        // Outgoing DHCPv6 request
        for chain in &[&self.out_chain, &self.forward_chain] {
            for dhcpv6_server in super::DHCPV6_SERVER_ADDRS {
                let mut out_v6 = Rule::new(chain);
                check_net(&mut out_v6, End::Src, super::IPV6_LINK_LOCAL);
                check_port(&mut out_v6, Udp, End::Src, super::DHCPV6_CLIENT_PORT);
                check_ip(&mut out_v6, End::Dst, dhcpv6_server);
                check_port(&mut out_v6, Udp, End::Dst, super::DHCPV6_SERVER_PORT);
                add_verdict(&mut out_v6, &Verdict::Accept);
                self.batch.add(&out_v6, nftnl::MsgType::Add);
            }
        }
        // Incoming DHCPv6 response
        for chain in &[&self.in_chain, &self.forward_chain] {
            let mut in_v6 = Rule::new(chain);
            check_net(&mut in_v6, End::Src, super::IPV6_LINK_LOCAL);
            check_port(&mut in_v6, Udp, End::Src, super::DHCPV6_SERVER_PORT);
            check_net(&mut in_v6, End::Dst, super::IPV6_LINK_LOCAL);
            check_port(&mut in_v6, Udp, End::Dst, super::DHCPV6_CLIENT_PORT);
            add_verdict(&mut in_v6, &Verdict::Accept);
            self.batch.add(&in_v6, nftnl::MsgType::Add);
        }
    }

    fn add_ndp_rules(&mut self) {
        // The non-0 constants used are icmpv6 transport header types corresponding
        // to the type of message that each block deals with.

        // Outgoing Router solicitation (part of NDP)
        for chain in &[&self.out_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_ip(&mut rule, End::Dst, super::ROUTER_SOLICITATION_OUT_DST_ADDR);
            check_icmpv6(&mut rule, 133, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        // Incoming Router advertisement (part of NDP)
        for chain in &[&self.in_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_net(&mut rule, End::Src, super::IPV6_LINK_LOCAL);
            check_icmpv6(&mut rule, 134, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        // Incoming Redirect (part of NDP)
        for chain in &[&self.in_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_net(&mut rule, End::Src, super::IPV6_LINK_LOCAL);
            check_icmpv6(&mut rule, 137, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        // Outgoing Neighbor solicitation (part of NDP)
        for chain in &[&self.out_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_net(&mut rule, End::Dst, super::SOLICITED_NODE_MULTICAST);
            check_icmpv6(&mut rule, 135, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        for chain in &[&self.out_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_net(&mut rule, End::Dst, super::IPV6_LINK_LOCAL);
            check_icmpv6(&mut rule, 135, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        // Incoming Neighbor solicitation (part of NDP)
        for chain in &[&self.in_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_net(&mut rule, End::Src, super::IPV6_LINK_LOCAL);
            check_icmpv6(&mut rule, 135, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        // Outgoing Neighbor advertisement (part of NDP)
        for chain in &[&self.out_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_net(&mut rule, End::Dst, super::IPV6_LINK_LOCAL);
            check_icmpv6(&mut rule, 136, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        // Incoming Neighbor advertisement (part of NDP)
        for chain in &[&self.in_chain, &self.forward_chain] {
            let mut rule = Rule::new(chain);
            check_icmpv6(&mut rule, 136, 0);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
    }

    fn add_policy_specific_rules(
        &mut self,
        policy: &FirewallPolicy,
        fwmark: u32,
        include_only: bool,
    ) -> Result<()> {
        let allow_lan = match policy {
            FirewallPolicy::Connecting {
                peer_endpoints,
                tunnel,
                allow_lan,
                allowed_endpoint,
                allowed_tunnel_traffic,
                ..
            } => {
                for endpoint in peer_endpoints {
                    self.add_allow_tunnel_endpoint_rules(endpoint, fwmark);
                }
                self.add_allow_endpoint_rules(allowed_endpoint);
                self.add_allow_tailnet_rules(&tailnet_interfaces(policy))?;

                // Important to block DNS after allow relay rule (so the relay can operate
                // over port 53) but before allow LAN (so DNS does not leak to the LAN)
                self.add_drop_dns_rule();

                if let Some(tunnel) = tunnel {
                    self.add_drop_tunnel_source_off_tunnel(tunnel)?;
                    match allowed_tunnel_traffic {
                        AllowedTunnelTraffic::All => {
                            self.add_block_lan_in_tunnel_rules(&tunnel.interface)?;
                            self.add_allow_tunnel_rules(&tunnel.interface)?;
                        }
                        AllowedTunnelTraffic::None => (),
                        AllowedTunnelTraffic::One(endpoint) => {
                            self.add_allow_in_tunnel_endpoint_rules(&tunnel.interface, endpoint)?;
                        }
                        AllowedTunnelTraffic::Two(endpoint1, endpoint2) => {
                            self.add_allow_in_tunnel_endpoint_rules(&tunnel.interface, endpoint1)?;
                            self.add_allow_in_tunnel_endpoint_rules(&tunnel.interface, endpoint2)?;
                        }
                    }
                    if *allow_lan {
                        self.add_block_cve_2019_14899(tunnel);
                    }
                }
                *allow_lan
            }
            FirewallPolicy::Connected {
                peer_endpoints,
                tunnel,
                allow_lan,
                dns_config,
                ..
            } => {
                for endpoint in peer_endpoints {
                    self.add_allow_tunnel_endpoint_rules(endpoint, fwmark);
                }

                for server in super::allowed_tunnel_dns(dns_config) {
                    self.add_allow_tunnel_dns_rule(
                        &tunnel.interface,
                        TransportProtocol::Udp,
                        server,
                    )?;
                    self.add_allow_tunnel_dns_rule(
                        &tunnel.interface,
                        TransportProtocol::Tcp,
                        server,
                    )?;
                }
                for server in dns_config.non_tunnel_config() {
                    self.add_allow_local_dns_rule(
                        &tunnel.interface,
                        TransportProtocol::Udp,
                        *server,
                    )?;
                    self.add_allow_local_dns_rule(
                        &tunnel.interface,
                        TransportProtocol::Tcp,
                        *server,
                    )?;
                }

                // Tailscale's name service answers inside its own interface, so its rules come
                // before the DNS block (see `add_allow_tailnet_rules`).
                self.add_allow_tailnet_rules(&tailnet_interfaces(policy))?;

                for gate in connected_dns_gate(dns_config) {
                    match gate {
                        DnsGate::AcceptAnyThroughTunnel => {
                            self.add_allow_any_tunnel_dns_rules(&tunnel.interface)?
                        }
                        DnsGate::DropElsewhere => self.add_drop_dns_rule(),
                    }
                }
                self.add_drop_tunnel_source_off_tunnel(tunnel)?;
                // Private destinations stay out of the tunnel, past the DNS rules above.
                self.add_block_lan_in_tunnel_rules(&tunnel.interface)?;
                self.add_allow_tunnel_rules(&tunnel.interface)?;
                if *allow_lan {
                    self.add_block_cve_2019_14899(tunnel);
                }
                *allow_lan
            }
            FirewallPolicy::Blocked {
                allow_lan,
                allowed_endpoint,
                ..
            } => {
                if let Some(endpoint) = allowed_endpoint {
                    self.add_allow_endpoint_rules(endpoint);
                }

                // Important to drop DNS before allowing LAN (to stop DNS leaking to the LAN)
                self.add_drop_dns_rule();
                *allow_lan
            }
        };

        if allow_lan {
            self.add_allow_lan_rules(policy.lan_networks());
        }

        if include_only {
            for rule in include_only_tail(policy) {
                self.add_include_only_rule(&rule, None)?;
            }
        }

        // Reject any remaining outgoing traffic
        for chain in &[&self.out_chain, &self.forward_chain] {
            let mut reject_rule = Rule::new(chain);
            add_verdict(
                &mut reject_rule,
                &Verdict::Reject(RejectionType::Icmp(IcmpCode::PortUnreach)),
            );
            self.batch.add(&reject_rule, nftnl::MsgType::Add);
        }

        Ok(())
    }

    fn add_allow_tunnel_endpoint_rules(&mut self, endpoint: &AllowedEndpoint, fwmark: u32) {
        let mut prerouting_rule = Rule::new(&self.prerouting_chain);
        // Mark incoming traffic from endpoint with fwmark
        check_endpoint(&mut prerouting_rule, End::Src, &endpoint.endpoint);
        prerouting_rule.add_expr(&nft_expr!(immediate data fwmark));
        prerouting_rule.add_expr(&nft_expr!(meta mark set));

        if *ADD_COUNTERS {
            prerouting_rule.add_expr(&nft_expr!(counter));
        }

        self.batch.add(&prerouting_rule, nftnl::MsgType::Add);

        let mut in_rule = Rule::new(&self.in_chain);
        check_endpoint(&mut in_rule, End::Src, &endpoint.endpoint);

        // Allow all incoming traffic from established connections to the endpoint
        check_ct_established(&mut in_rule);
        add_verdict(&mut in_rule, &Verdict::Accept);

        self.batch.add(&in_rule, nftnl::MsgType::Add);

        // Allow any traffic to the endpoint which is marked with fwmark.
        // For upstream WireGuard: the userspace WG client runs in the
        // `split_tunnel` cgroup, its packets leave `mangle_chain`
        // marked -> this rule matches -> ACCEPT. WG-kernel has its own
        // fwmark logic. See also `add_allow_tunnel_endpoint_root_rule`
        // for the Warren case below.
        let mut out_rule = Rule::new(&self.out_chain);
        check_endpoint(&mut out_rule, End::Dst, &endpoint.endpoint);
        out_rule.add_expr(&nft_expr!(meta mark));
        out_rule.add_expr(&nft_expr!(cmp == fwmark));
        add_verdict(&mut out_rule, &Verdict::Accept);

        self.batch.add(&out_rule, nftnl::MsgType::Add);

        // Warren case (fork F6 audit): the `mullvad-daemon` itself
        // establishes the QUIC tunnel via `talpid-warren-tunnel::WarrenTunnelMonitor`.
        // Its sockets emit from the daemon's **root cgroup** (not the
        // `split_tunnel` cgroup reserved for split-tunneled processes). So
        // its packets do not traverse `mangle_chain` which sets the fwmark
        // -> the rule above with `meta mark == fwmark` never matches
        // -> fall-through to the final `reject` -> `sendmsg` returns EPERM.
        //
        // Symmetrically to `add_allow_endpoint_rules` (= mullvad API
        // accessible via root without fwmark), we add a rule here that
        // accepts traffic to the peer endpoint when `skuid == 0` (=
        // root). Security: equivalent to the existing API rule - a root
        // userspace attacker could always disable nftables, so this
        // rule does not widen the attack surface.
        let mut out_rule_root = Rule::new(&self.out_chain);
        check_endpoint(&mut out_rule_root, End::Dst, &endpoint.endpoint);
        out_rule_root.add_expr(&nft_expr!(meta skuid));
        out_rule_root.add_expr(&nft_expr!(cmp == super::ROOT_UID));
        add_verdict(&mut out_rule_root, &Verdict::Accept);

        self.batch.add(&out_rule_root, nftnl::MsgType::Add);

        // Symmetric on the inbound side: ack/datagrams returning from the exit must
        // be able to reach the daemon root. The in_chain rule above
        // already accepts via `ct state established`, but that is only valid
        // once the 1st pair (out, in) is established. The 1st pair itself
        // is carried by the out_rule_root above plus the existing in_rule
        // which does not check the mark (only established). So we do not
        // need a new in_rule here.

        // Used for local custom bridge, allows some local socks5 proxy to send traffic to the
        // endpoint
        if endpoint.clients.allow_all() {
            let mut rule = Rule::new(&self.mangle_chain);
            check_endpoint(&mut rule, End::Dst, &endpoint.endpoint);
            rule.add_expr(&nft_expr!(immediate data split_tunnel::MARK));
            rule.add_expr(&nft_expr!(ct mark set));
            rule.add_expr(&nft_expr!(immediate data fwmark));
            rule.add_expr(&nft_expr!(meta mark set));
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
    }

    /// Adds firewall rules allow traffic to flow to the API. Allows the app to reach the API in
    /// blocked states.
    fn add_allow_endpoint_rules(&mut self, endpoint: &AllowedEndpoint) {
        let mut in_rule = Rule::new(&self.in_chain);
        // Allow incoming traffic from established connections to the endpoint
        check_endpoint(&mut in_rule, End::Src, &endpoint.endpoint);
        check_ct_established(&mut in_rule);
        if !endpoint.clients.allow_all() {
            in_rule.add_expr(&nft_expr!(meta skuid));
            in_rule.add_expr(&nft_expr!(cmp == super::ROOT_UID));
        }

        add_verdict(&mut in_rule, &Verdict::Accept);

        self.batch.add(&in_rule, nftnl::MsgType::Add);

        let mut out_rule = Rule::new(&self.out_chain);
        check_endpoint(&mut out_rule, End::Dst, &endpoint.endpoint);
        if !endpoint.clients.allow_all() {
            out_rule.add_expr(&nft_expr!(meta skuid));
            out_rule.add_expr(&nft_expr!(cmp == super::ROOT_UID));
        }
        add_verdict(&mut out_rule, &Verdict::Accept);

        self.batch.add(&out_rule, nftnl::MsgType::Add);
    }

    fn add_allow_tunnel_dns_rule(
        &mut self,
        interface: &str,
        protocol: TransportProtocol,
        host: IpAddr,
    ) -> Result<()> {
        for chain in &[&self.out_chain, &self.forward_chain] {
            let allow_rule = allow_tunnel_dns_rule(chain, interface, protocol, host)?;
            self.batch.add(&allow_rule, nftnl::MsgType::Add);
        }
        Ok(())
    }

    fn add_allow_local_dns_rule(
        &mut self,
        tunnel_interface: &str,
        protocol: TransportProtocol,
        host: IpAddr,
    ) -> Result<()> {
        let chains = [
            (&self.out_chain, Direction::Out),
            (&self.forward_chain, Direction::Out),
            (&self.in_chain, Direction::In),
            (&self.forward_chain, Direction::In),
        ];

        for (chain, direction) in &chains {
            let mut allow_rule = Rule::new(chain);
            let addr = match (host, direction) {
                (IpAddr::V4(_), Direction::Out) => nft_expr!(payload ipv4 daddr),
                (IpAddr::V6(_), Direction::Out) => nft_expr!(payload ipv6 daddr),
                (IpAddr::V4(_), Direction::In) => nft_expr!(payload ipv4 saddr),
                (IpAddr::V6(_), Direction::In) => nft_expr!(payload ipv6 saddr),
            };

            let port_dir = match direction {
                Direction::In => End::Src,
                Direction::Out => End::Dst,
            };

            check_not_iface(&mut allow_rule, *direction, tunnel_interface)?;
            check_port(&mut allow_rule, protocol, port_dir, 53);
            check_l3proto(&mut allow_rule, host);

            allow_rule.add_expr(&addr);
            allow_rule.add_expr(&nft_expr!(cmp == host));

            if let Direction::In = direction {
                check_ct_established(&mut allow_rule);
            }

            add_verdict(&mut allow_rule, &Verdict::Accept);

            self.batch.add(&allow_rule, nftnl::MsgType::Add);
        }

        Ok(())
    }

    /// Accepts outgoing DNS (port 53) to any host, TCP and UDP, when it leaves by the tunnel.
    fn add_allow_any_tunnel_dns_rules(&mut self, tunnel_interface: &str) -> Result<()> {
        for chain in &[&self.out_chain, &self.forward_chain] {
            for protocol in [TransportProtocol::Udp, TransportProtocol::Tcp] {
                let mut rule = Rule::new(chain);
                check_iface(&mut rule, Direction::Out, tunnel_interface)?;
                check_port(&mut rule, protocol, End::Dst, 53);
                add_verdict(&mut rule, &Verdict::Accept);
                self.batch.add(&rule, nftnl::MsgType::Add);
            }
        }
        Ok(())
    }

    /// Blocks all outgoing DNS (port 53) on both TCP and UDP
    fn add_drop_dns_rule(&mut self) {
        for chain in &[&self.out_chain, &self.forward_chain] {
            let mut block_udp_rule = Rule::new(chain);
            check_port(&mut block_udp_rule, TransportProtocol::Udp, End::Dst, 53);
            add_verdict(
                &mut block_udp_rule,
                &Verdict::Reject(RejectionType::Icmp(IcmpCode::PortUnreach)),
            );
            self.batch.add(&block_udp_rule, nftnl::MsgType::Add);

            let mut block_tcp_rule = Rule::new(chain);
            check_port(&mut block_tcp_rule, TransportProtocol::Tcp, End::Dst, 53);
            add_verdict(&mut block_tcp_rule, &Verdict::Reject(RejectionType::TcpRst));
            self.batch.add(&block_tcp_rule, nftnl::MsgType::Add);
        }
    }

    fn add_allow_in_tunnel_endpoint_rules(
        &mut self,
        tunnel_interface: &str,
        endpoint: &Endpoint,
    ) -> Result<()> {
        for (chain, dir, end) in [
            (&self.out_chain, Direction::Out, End::Dst),
            (&self.in_chain, Direction::In, End::Src),
        ] {
            let mut rule = Rule::new(chain);
            check_iface(&mut rule, dir, tunnel_interface)?;
            check_ip(&mut rule, end, endpoint.address.ip());
            check_port(&mut rule, endpoint.protocol, end, endpoint.address.port());
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        Ok(())
    }

    /// Lets tailnet traffic through each coexisting Tailscale interface, and nothing else there:
    /// out towards, and in from, Tailscale's address ranges. Whatever enters that interface is
    /// encrypted by Tailscale, whose own sockets these rules leave to the rest of the policy (they
    /// go through Warren's tunnel). Tailscale's name service (100.100.100.100) answers tailnet
    /// names inside that interface, and forwards other names over the tailnet to the member's
    /// Tailscale exit node when one is configured: nothing leaves a physical interface in clear.
    fn add_allow_tailnet_rules(&mut self, interfaces: &[String]) -> Result<()> {
        // An interface gone since it was read is skipped: dropping its allowance fails closed,
        // while failing the whole policy would block the member for a Tailscale restart.
        let set = interfaces
            .iter()
            .filter(|name| crate::linux::iface_index(name).is_ok())
            .cloned()
            .collect();
        for pass in super::tailnet::tailnet_passes(&set) {
            let (chain, direction, end) = match pass.direction {
                super::tailnet::PassDirection::Out => (&self.out_chain, Direction::Out, End::Dst),
                super::tailnet::PassDirection::In => (&self.in_chain, Direction::In, End::Src),
            };
            let mut rule = Rule::new(chain);
            check_iface(&mut rule, direction, &pass.interface)?;
            check_net(&mut rule, end, pass.net);
            add_verdict(&mut rule, &Verdict::Accept);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        Ok(())
    }

    /// Drop traffic between the tunnel interface and the LAN, before allowing LAN traffic
    /// on other interfaces.
    fn add_block_lan_in_tunnel_rules(&mut self, tunnel_interface: &str) -> Result<()> {
        let ends = [
            (&self.out_chain, Direction::Out, End::Dst),
            (&self.forward_chain, Direction::Out, End::Dst),
        ];

        // Accept: Tunnel => LAN / Private IP ranges that *should* be reachable in the tunnel.
        for (chain, direction, end) in ends {
            for net in ALLOWED_IN_TUNNEL_LAN_NETS {
                let mut rule = Rule::new(chain);
                check_iface(&mut rule, direction, tunnel_interface)?;
                check_net(&mut rule, end, net);
                add_verdict(&mut rule, &Verdict::Accept);
                self.batch.add(&rule, nftnl::MsgType::Add);
            }
        }

        // Drop: LAN => Tunnel / Multicast ranges + LAN Sharing ranges.
        for (chain, direction, end) in ends {
            let nets = ALLOWED_LAN_NETS
                .iter()
                .chain(ALLOWED_LAN_MULTICAST_NETS.iter());

            for net in nets {
                let mut rule = Rule::new(chain);
                check_iface(&mut rule, direction, tunnel_interface)?;
                check_net(&mut rule, end, *net);
                add_verdict(&mut rule, &Verdict::Drop);
                self.batch.add(&rule, nftnl::MsgType::Add);
            }
        }

        Ok(())
    }

    fn add_allow_tunnel_rules(&mut self, tunnel_interface: &str) -> Result<()> {
        self.batch.add(
            &allow_interface_rule(&self.out_chain, Direction::Out, tunnel_interface)?,
            nftnl::MsgType::Add,
        );
        self.batch.add(
            &allow_interface_rule(&self.forward_chain, Direction::Out, tunnel_interface)?,
            nftnl::MsgType::Add,
        );
        self.batch.add(
            &allow_interface_rule(&self.in_chain, Direction::In, tunnel_interface)?,
            nftnl::MsgType::Add,
        );

        // Forward packets coming from the tunnel interface only if they are from established
        // connections.
        let mut interface_rule = Rule::new(&self.forward_chain);
        check_iface(&mut interface_rule, Direction::In, tunnel_interface)?;
        check_ct_established(&mut interface_rule);
        add_verdict(&mut interface_rule, &Verdict::Accept);
        self.batch.add(&interface_rule, nftnl::MsgType::Add);

        Ok(())
    }

    /// A packet that still carries the tunnel's address after source NAT
    /// leaves only through the tunnel (or stays on the host). The reply of an
    /// application outside the tunnel to a connection the tunnel delivered to
    /// it, a forwarded port above all, is one: that connection was not opened
    /// by the excluded process, so the split-tunnel masquerade never binds it,
    /// the reply is routed off the tunnel by the split-tunnel mark, and it
    /// would leave the physical interface with the tunnel's address, which a
    /// masquerading router then sends on with the user's own. Judged on the
    /// address, whichever process sent it.
    fn add_drop_tunnel_source_off_tunnel(&mut self, tunnel: &TunnelMetadata) -> Result<()> {
        for tunnel_ip in &tunnel.ips {
            let mut rule = Rule::new(&self.postnat_chain);
            check_not_iface(&mut rule, Direction::Out, &tunnel.interface)?;
            check_not_iface(&mut rule, Direction::Out, "lo")?;
            check_ip(&mut rule, End::Src, *tunnel_ip);
            if *ADD_COUNTERS {
                rule.add_expr(&nft_expr!(counter));
            }
            add_verdict(&mut rule, &Verdict::Drop);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
        Ok(())
    }

    /// Adds rules for stopping [CVE-2019-14899](https://seclists.org/oss-sec/2019/q4/122).
    /// An attacker on the same local network as the VPN connected device could figure out
    /// the tunnel IP the device used if the device was set to not filter reverse path (rp_filter.)
    /// These rules stops all packets coming in to the tunnel IP. As such, these rules must come
    /// after the rule allowing the tunnel, otherwise even the tunnel can't talk to that IP.
    fn add_block_cve_2019_14899(&mut self, tunnel: &TunnelMetadata) {
        for tunnel_ip in &tunnel.ips {
            let mut rule = Rule::new(&self.in_chain);
            check_ip(&mut rule, End::Dst, *tunnel_ip);
            add_verdict(&mut rule, &Verdict::Drop);
            self.batch.add(&rule, nftnl::MsgType::Add);
        }
    }

    fn add_allow_lan_rules(&mut self, lan_networks: &[IpNetwork]) {
        // Output and forward chains
        for chain in &[&self.out_chain, &self.forward_chain] {
            // LAN -> LAN
            for &net in lan_networks {
                let mut out_rule = Rule::new(chain);
                check_net(&mut out_rule, End::Dst, net);
                add_verdict(&mut out_rule, &Verdict::Accept);
                self.batch.add(&out_rule, nftnl::MsgType::Add);
            }

            // LAN -> Multicast
            for net in ALLOWED_LAN_MULTICAST_NETS {
                let mut rule = Rule::new(chain);
                check_net(&mut rule, End::Dst, net);
                add_verdict(&mut rule, &Verdict::Accept);
                self.batch.add(&rule, nftnl::MsgType::Add);
            }
        }

        // Input chain
        // LAN -> LAN
        for &net in lan_networks {
            let mut in_rule = Rule::new(&self.in_chain);
            check_net(&mut in_rule, End::Src, net);
            add_verdict(&mut in_rule, &Verdict::Accept);
            self.batch.add(&in_rule, nftnl::MsgType::Add);
        }
        self.add_dhcp_server_rules();
    }

    fn add_dhcp_server_rules(&mut self) {
        use TransportProtocol::Udp;
        // Outgoing DHCPv4 response
        {
            let mut out_v4 = Rule::new(&self.out_chain);
            check_port(&mut out_v4, Udp, End::Src, super::DHCPV4_SERVER_PORT);
            check_port(&mut out_v4, Udp, End::Dst, super::DHCPV4_CLIENT_PORT);
            add_verdict(&mut out_v4, &Verdict::Accept);
            self.batch.add(&out_v4, nftnl::MsgType::Add);
        }
        // Incoming DHCPv4 request
        {
            let mut in_v4 = Rule::new(&self.in_chain);
            check_port(&mut in_v4, Udp, End::Src, super::DHCPV4_CLIENT_PORT);
            check_endpoint(
                &mut in_v4,
                End::Dst,
                &Endpoint::new(Ipv4Addr::BROADCAST, super::DHCPV4_SERVER_PORT, Udp),
            );
            add_verdict(&mut in_v4, &Verdict::Accept);
            self.batch.add(&in_v4, nftnl::MsgType::Add);
        }
    }
}

fn allow_tunnel_dns_rule<'a>(
    chain: &'a Chain<'_>,
    iface: &str,
    protocol: TransportProtocol,
    host: IpAddr,
) -> Result<Rule<'a>> {
    let mut rule = Rule::new(chain);
    check_iface(&mut rule, Direction::Out, iface)?;
    check_port(&mut rule, protocol, End::Dst, 53);

    let daddr = match host {
        IpAddr::V4(_) => nft_expr!(payload ipv4 daddr),
        IpAddr::V6(_) => nft_expr!(payload ipv6 daddr),
    };
    if chain.get_table().get_family() == ProtoFamily::Inet {
        check_l3proto(&mut rule, host);
    }

    rule.add_expr(&daddr);
    rule.add_expr(&nft_expr!(cmp == host));
    add_verdict(&mut rule, &Verdict::Accept);

    Ok(rule)
}

/// The Tailscale interfaces coexisting with the tunnel of a policy that carries traffic, read from
/// the host now; none for a policy with no tunnel up.
fn tailnet_interfaces(policy: &FirewallPolicy) -> Vec<String> {
    let own = match policy {
        FirewallPolicy::Connected { tunnel, .. }
        | FirewallPolicy::Connecting {
            tunnel: Some(tunnel),
            ..
        } => &tunnel.interface,
        _ => return Vec::new(),
    };
    super::tailnet::current_coexisting_tailnet_interfaces(Some(own))
        .into_iter()
        .collect()
}

/// Points the tailnet ranges at `interface`, or clears that routing. A failure leaves the tailnet
/// in Warren's tunnel, where it goes nowhere: logged, never fatal to the policy.
fn apply_tailnet_routes(interface: Option<&str>) {
    if let Err(error) = super::tailnet::apply_linux_routes(interface) {
        log::warn!("Failed to route the tailnet ranges: {error}");
    }
}

fn allow_interface_rule<'a>(
    chain: &'a Chain<'_>,
    direction: Direction,
    iface: &str,
) -> Result<Rule<'a>> {
    let mut rule = Rule::new(chain);
    check_iface(&mut rule, direction, iface)?;
    add_verdict(&mut rule, &Verdict::Accept);

    Ok(rule)
}

fn check_iface(rule: &mut Rule<'_>, direction: Direction, iface: &str) -> Result<()> {
    let iface_index = crate::linux::iface_index(iface)
        .map_err(|e| Error::LookupIfaceIndexError(iface.to_owned(), e))?;
    rule.add_expr(&match direction {
        Direction::In => nft_expr!(meta iif),
        Direction::Out => nft_expr!(meta oif),
    });
    rule.add_expr(&nft_expr!(cmp == iface_index));
    Ok(())
}

fn check_not_iface(rule: &mut Rule<'_>, direction: Direction, iface: &str) -> Result<()> {
    let iface_index = crate::linux::iface_index(iface)
        .map_err(|e| Error::LookupIfaceIndexError(iface.to_owned(), e))?;
    rule.add_expr(&match direction {
        Direction::In => nft_expr!(meta iif),
        Direction::Out => nft_expr!(meta oif),
    });
    rule.add_expr(&nft_expr!(cmp != iface_index));
    Ok(())
}

fn check_net(rule: &mut Rule<'_>, end: End, net: impl Into<IpNetwork>) {
    let net = net.into();
    // Must check network layer protocol before loading network layer payload
    check_l3proto(rule, net.ip());

    rule.add_expr(&match (net, end) {
        (IpNetwork::V4(_), End::Src) => nft_expr!(payload ipv4 saddr),
        (IpNetwork::V4(_), End::Dst) => nft_expr!(payload ipv4 daddr),
        (IpNetwork::V6(_), End::Src) => nft_expr!(payload ipv6 saddr),
        (IpNetwork::V6(_), End::Dst) => nft_expr!(payload ipv6 daddr),
    });
    // Check that packet subnet is the same as `net`
    match net {
        IpNetwork::V4(_) => rule.add_expr(&nft_expr!(bitwise mask net.mask(), xor 0u32)),
        IpNetwork::V6(_) => rule.add_expr(&nft_expr!(bitwise mask net.mask(), xor &[0u16; 8][..])),
    };
    rule.add_expr(&nft_expr!(cmp == net.ip()));
}

fn check_icmpv6(rule: &mut Rule<'_>, r#type: u8, code: u8) {
    rule.add_expr(&nft_expr!(meta l4proto));
    rule.add_expr(&nft_expr!(cmp == libc::IPPROTO_ICMPV6 as u8));

    rule.add_expr(&Payload::Transport(
        nftnl::expr::TransportHeaderField::Icmpv6(nftnl::expr::Icmpv6HeaderField::Type),
    ));
    rule.add_expr(&nft_expr!(cmp == r#type));
    rule.add_expr(&nftnl::expr::Payload::Transport(
        nftnl::expr::TransportHeaderField::Icmpv6(nftnl::expr::Icmpv6HeaderField::Code),
    ));
    rule.add_expr(&nft_expr!(cmp == code));
}

fn check_endpoint(rule: &mut Rule<'_>, end: End, endpoint: &Endpoint) {
    check_ip(rule, end, endpoint.address.ip());
    check_port(rule, endpoint.protocol, end, endpoint.address.port());
}

fn check_ip(rule: &mut Rule<'_>, end: End, ip: impl Into<IpAddr>) {
    let ip = ip.into();
    // Must check network layer protocol before loading network layer payload
    check_l3proto(rule, ip);

    rule.add_expr(&match (ip, end) {
        (IpAddr::V4(..), End::Src) => nft_expr!(payload ipv4 saddr),
        (IpAddr::V4(..), End::Dst) => nft_expr!(payload ipv4 daddr),
        (IpAddr::V6(..), End::Src) => nft_expr!(payload ipv6 saddr),
        (IpAddr::V6(..), End::Dst) => nft_expr!(payload ipv6 daddr),
    });
    match ip {
        IpAddr::V4(addr) => rule.add_expr(&nft_expr!(cmp == addr)),
        IpAddr::V6(addr) => rule.add_expr(&nft_expr!(cmp == addr)),
    }
}

fn check_port(rule: &mut Rule<'_>, protocol: TransportProtocol, end: End, port: u16) {
    // Must check transport layer protocol before loading transport layer payload
    check_l4proto(rule, protocol);

    rule.add_expr(&match (protocol, end) {
        (TransportProtocol::Udp, End::Src) => nft_expr!(payload udp sport),
        (TransportProtocol::Udp, End::Dst) => nft_expr!(payload udp dport),
        (TransportProtocol::Tcp, End::Src) => nft_expr!(payload tcp sport),
        (TransportProtocol::Tcp, End::Dst) => nft_expr!(payload tcp dport),
    });
    rule.add_expr(&nft_expr!(cmp == port.to_be()));
}

fn check_l3proto(rule: &mut Rule<'_>, ip: IpAddr) {
    rule.add_expr(&nft_expr!(meta nfproto));
    rule.add_expr(&nft_expr!(cmp == l3proto(ip)));
}

fn l3proto(addr: IpAddr) -> u8 {
    match addr {
        IpAddr::V4(_) => libc::NFPROTO_IPV4 as u8,
        IpAddr::V6(_) => libc::NFPROTO_IPV6 as u8,
    }
}

fn check_l4proto(rule: &mut Rule<'_>, protocol: TransportProtocol) {
    rule.add_expr(&nft_expr!(meta l4proto));
    rule.add_expr(&nft_expr!(cmp == l4proto(protocol)));
}

fn l4proto(protocol: TransportProtocol) -> u8 {
    match protocol {
        TransportProtocol::Udp => libc::IPPROTO_UDP as u8,
        TransportProtocol::Tcp => libc::IPPROTO_TCP as u8,
    }
}

/// Add `ct state established` requirement to `rule`.
///
/// This matches packets which are a part of an already established connection.
fn check_ct_established(rule: &mut Rule<'_>) {
    // bitwise mask will bitwise-and the allowed_states and the ct state. It will then xor it
    // with 0 (which changes nothing). This means it works as a bitwise-and which checks that
    // the ESTABLISHED bit is set in the connection state.
    let established = nftnl::expr::ct::States::ESTABLISHED.bits();
    rule.add_expr(&nft_expr!(ct state));
    rule.add_expr(&nft_expr!(bitwise mask established, xor 0u32));
    rule.add_expr(&nft_expr!(cmp != 0u32));
}

/// Add `ct state new` requirement to `rule`: the first packet of a connection.
fn check_ct_new(rule: &mut Rule<'_>) {
    let new = nftnl::expr::ct::States::NEW.bits();
    rule.add_expr(&nft_expr!(ct state));
    rule.add_expr(&nft_expr!(bitwise mask new, xor 0u32));
    rule.add_expr(&nft_expr!(cmp != 0u32));
}

/// Writes register 1 over the IPv4 source address, and updates the IPv4
/// header checksum and the transport checksum's pseudo-header with it, as
/// `ip saddr set` does. The nftnl crate builds payload loads only.
struct SetIpv4Source;

/// `NFT_PAYLOAD_L4CSUM_PSEUDOHDR`: the transport checksum covers the address.
const NFT_PAYLOAD_L4CSUM_PSEUDOHDR: u32 = 1;
/// Offset of the source address in the IPv4 header.
const IPV4_SOURCE_OFFSET: u32 = 12;
/// Offset of the header checksum in the IPv4 header.
const IPV4_CHECKSUM_OFFSET: u32 = 10;

impl nftnl::expr::Expression for SetIpv4Source {
    fn to_expr(&self, _rule: &Rule<'_>) -> std::ptr::NonNull<nftnl::nftnl_sys::nftnl_expr> {
        use nftnl::nftnl_sys as sys;
        // SAFETY: a fresh expression of the kernel's "payload" type, owned
        // by the caller as the trait requires, set through libnftnl's own
        // setters only.
        unsafe {
            let expr = std::ptr::NonNull::new(sys::nftnl_expr_alloc(c"payload".as_ptr()))
                .expect("libnftnl could not allocate an expression");
            let set = |attribute: u32, value: u32| {
                sys::nftnl_expr_set_u32(expr.as_ptr(), attribute as u16, value);
            };
            set(sys::NFTNL_EXPR_PAYLOAD_SREG, libc::NFT_REG_1 as u32);
            set(
                sys::NFTNL_EXPR_PAYLOAD_BASE,
                libc::NFT_PAYLOAD_NETWORK_HEADER as u32,
            );
            set(sys::NFTNL_EXPR_PAYLOAD_OFFSET, IPV4_SOURCE_OFFSET);
            set(sys::NFTNL_EXPR_PAYLOAD_LEN, 4);
            set(
                sys::NFTNL_EXPR_PAYLOAD_CSUM_TYPE,
                libc::NFT_PAYLOAD_CSUM_INET as u32,
            );
            set(sys::NFTNL_EXPR_PAYLOAD_CSUM_OFFSET, IPV4_CHECKSUM_OFFSET);
            set(sys::NFTNL_EXPR_PAYLOAD_FLAGS, NFT_PAYLOAD_L4CSUM_PSEUDOHDR);
            expr
        }
    }
}

/// Conntrack mark of the connections an include-only tunnel carries. Distinct
/// from the exclusion mark ([`split_tunnel::MARK`]).
const INCLUDE_CT_MARK: u32 = warren_product_env::CURRENT.linux_include_ct_mark();

/// What include-only adds to a policy, by rule, in the order it is added.
/// Kept apart from the netfilter batch so the shape of every state can be
/// checked without root.
#[derive(Debug, PartialEq)]
enum IncludeRule<'a> {
    /// Traffic to a tunnel resolver, on any port, is carried like an
    /// included app's, so the system resolver, which no app owns, keeps
    /// resolving through the tunnel and never on the physical network.
    TunnelDnsAsIncluded(IpAddr),
    /// Marks the connections of the included cgroup's sockets.
    MarkIncludedSockets,
    /// Marks every packet of an included connection for the tunnel lookup.
    RemarkIncludedConnections,
    /// Rejects included traffic in the output hook: there is no tunnel to
    /// carry it yet, so it fails at once instead of timing out.
    RejectIncluded,
    /// Lets included traffic reach one of the resolvers the policy allows.
    AcceptIncludedDns(IpAddr),
    /// Rejects included DNS to any other resolver, as the full tunnel does.
    RejectIncludedOtherDns,
    /// Accepts included traffic in the output hook. The device that hook
    /// reports is the one the socket was routed to before the include mark
    /// sent the packet to the tunnel, so it cannot tell where the packet
    /// leaves: [`Self::DropIncludedOffTunnel`] does, after routing.
    AcceptIncluded,
    /// Drops included traffic leaving by any interface but loopback and
    /// this tunnel, or but loopback when there is no tunnel.
    DropIncludedOffTunnel(Option<&'a str>),
    /// Drops packets of included connections that arrive outside the tunnel.
    DropIncludedArrivingOffTunnel(Option<&'a str>),
    /// Drops packets that arrive outside the tunnel for an included socket,
    /// a listener included: an included app's open port must not answer the
    /// physical network, which would tie its exit address to the real one.
    DropArrivalsForIncludedSockets(Option<&'a str>),
    /// Makes a connection the tunnel delivers to an included socket, a
    /// forwarded port's listener above all, an included connection, so its
    /// answer is sent back through the tunnel. A TCP handshake's answer has no
    /// full socket the socket match could see: without the mark it took the
    /// physical route with the tunnel's address and was dropped.
    MarkArrivalsForIncludedSockets(&'a str),
    /// Drops a connection the tunnel delivers to anything not included: the
    /// answer of a program kept out of the tunnel takes the physical route,
    /// and a datagram's leaves with the host's own address, which tells the
    /// peer of a forwarded port who stands behind the exit.
    DropNewArrivalsNotIncluded(&'a str),
    /// Gives a datagram from an included UDP socket bound to every address
    /// the tunnel's address before connection tracking sees it. Its source was
    /// picked by the physical route, so the masquerade into the tunnel had to
    /// move it off the port a forwarded flow holds: a forward's peer got its
    /// answer from another port. IPv4 only, as the forwarded port is.
    AnswerWildcardUdpFromTunnel(Ipv4Addr),
    /// Marks replies arriving on the tunnel for the reverse-path check.
    RemarkIncludedReplies(&'a str),
    /// Gives included traffic leaving through the tunnel the tunnel address.
    MasqueradeIncludedIntoTunnel(&'a str),
    /// Drops probes for the tunnel address, which accepting the physical
    /// network's inbound traffic would otherwise let in.
    BlockTunnelAddressProbes(&'a TunnelMetadata),
    /// Lets everything that is not included go, both ways.
    AcceptNotIncluded,
}

/// How the connected policy treats DNS once the allowed resolvers are let
/// through, by rule, in the order it is added. Every gate comes before the
/// tunnel and LAN rules, which accept any port.
#[derive(Debug, PartialEq)]
enum DnsGate {
    /// Port 53 to any resolver, leaving by the tunnel interface only.
    AcceptAnyThroughTunnel,
    /// Port 53 on every other interface.
    DropElsewhere,
}

/// `allow_external_dns` lets queries reach any resolver, but through the exit:
/// without the trailing drop, the LAN rules would accept port 53 to a LAN
/// resolver beside the tunnel.
fn connected_dns_gate(dns_config: &ResolvedDnsConfig) -> Vec<DnsGate> {
    if dns_config.allow_external_dns() {
        vec![DnsGate::AcceptAnyThroughTunnel, DnsGate::DropElsewhere]
    } else {
        vec![DnsGate::DropElsewhere]
    }
}

fn policy_tunnel(policy: &FirewallPolicy) -> Option<&TunnelMetadata> {
    match policy {
        FirewallPolicy::Connecting { tunnel, .. } => tunnel.as_ref(),
        FirewallPolicy::Connected { tunnel, .. } => Some(tunnel),
        FirewallPolicy::Blocked { .. } => None,
    }
}

/// The include-only rules that precede every other rule of the policy but
/// the loopback ones. Included traffic only flows while connected; before
/// that the tunnel carries nothing of the user's.
fn include_only_head(policy: &FirewallPolicy) -> Vec<IncludeRule<'_>> {
    let connected = match policy {
        FirewallPolicy::Connected {
            tunnel, dns_config, ..
        } => Some((tunnel.interface.as_str(), dns_config)),
        _ => None,
    };
    let tunnel = connected.map(|(tunnel, _)| tunnel);
    // What arrives through a tunnel is judged whether or not it is connected
    // yet: a forward can deliver as soon as the interface carries anything.
    let any_tunnel = policy_tunnel(policy);
    let mut rules = Vec::new();
    if let Some((_, dns_config)) = connected {
        rules.extend(
            super::allowed_tunnel_dns(dns_config)
                .into_iter()
                .map(IncludeRule::TunnelDnsAsIncluded),
        );
    }
    rules.extend([
        IncludeRule::MarkIncludedSockets,
        IncludeRule::RemarkIncludedConnections,
    ]);
    match connected {
        Some((_, dns_config)) => {
            if !dns_config.allow_external_dns() {
                rules.extend(
                    super::allowed_tunnel_dns(dns_config)
                        .into_iter()
                        .map(IncludeRule::AcceptIncludedDns),
                );
                rules.push(IncludeRule::RejectIncludedOtherDns);
            }
            rules.push(IncludeRule::AcceptIncluded);
        }
        None => rules.push(IncludeRule::RejectIncluded),
    }
    rules.extend([
        IncludeRule::DropIncludedOffTunnel(tunnel),
        IncludeRule::DropIncludedArrivingOffTunnel(tunnel),
        IncludeRule::DropArrivalsForIncludedSockets(tunnel),
    ]);
    if let Some(any_tunnel) = any_tunnel {
        rules.extend([
            IncludeRule::MarkArrivalsForIncludedSockets(any_tunnel.interface.as_str()),
            IncludeRule::DropNewArrivalsNotIncluded(any_tunnel.interface.as_str()),
        ]);
    }
    if let Some(tunnel) = tunnel {
        rules.extend([
            IncludeRule::RemarkIncludedReplies(tunnel),
            IncludeRule::MasqueradeIncludedIntoTunnel(tunnel),
        ]);
    }
    if let FirewallPolicy::Connected { tunnel, .. } = policy {
        rules.extend(tunnel.ips.iter().find_map(|ip| match ip {
            IpAddr::V4(ip) => Some(IncludeRule::AnswerWildcardUdpFromTunnel(*ip)),
            IpAddr::V6(_) => None,
        }));
    }
    rules
}

/// The include-only rules that come after the policy's own, right before
/// the final reject: the rest of the host keeps its normal connection in
/// every state, blocked ones included.
fn include_only_tail(policy: &FirewallPolicy) -> Vec<IncludeRule<'_>> {
    let mut rules = Vec::new();
    if let Some(tunnel) = policy_tunnel(policy) {
        rules.push(IncludeRule::BlockTunnelAddressProbes(tunnel));
    }
    rules.push(IncludeRule::AcceptNotIncluded);
    rules
}

fn set_include_marks(rule: &mut Rule<'_>) {
    rule.add_expr(&nft_expr!(immediate data INCLUDE_CT_MARK));
    rule.add_expr(&nft_expr!(ct mark set));
    rule.add_expr(&nft_expr!(immediate data INCLUDE_FWMARK));
    rule.add_expr(&nft_expr!(meta mark set));
    if *ADD_COUNTERS {
        rule.add_expr(&nft_expr!(counter));
    }
}

fn check_ct_included(rule: &mut Rule<'_>) {
    rule.add_expr(&nft_expr!(ct mark));
    rule.add_expr(&nft_expr!(cmp == INCLUDE_CT_MARK));
}

fn add_verdict(rule: &mut Rule<'_>, verdict: &expr::Verdict) {
    if *ADD_COUNTERS {
        rule.add_expr(&nft_expr!(counter));
    }
    rule.add_expr(verdict);
}

fn set_src_valid_mark_sysctl() -> io::Result<()> {
    fs::write(PROC_SYS_NET_IPV4_CONF_SRC_VALID_MARK, b"1")
}

/// If the `net.ipv4.conf.all.arp_ignore` setting is below 2, sets it to 2.
///
/// 2 means: reply only if the target IP address is local address configured on the incoming
/// interface and both with the sender's IP address are part from same subnet on this interface.
fn lock_down_arp_ignore_sysctl() -> io::Result<()> {
    // Should be safe to treat the content as a string, since it should always be a number.
    let current_arp_ignore = fs::read_to_string(PROC_SYS_NET_IPV4_CONF_ARP_IGNORE)?;
    match current_arp_ignore.trim() {
        "0" | "1" => fs::write(PROC_SYS_NET_IPV4_CONF_ARP_IGNORE, b"2")?,
        "2" => (),
        _ => log::trace!("Not locking down arp_ignore since it is set to {current_arp_ignore}"),
    }
    Ok(())
}

/// The table of the apps locked to the VPN (docs/app-routing.md section 8):
/// one of its own, which the policy table's reset never removes, so a lock
/// holds while no daemon runs.
fn lock_table_name(firewall_id: &str) -> CString {
    CString::new(format!("{firewall_id}-locks")).expect("a firewall id has no interior nul")
}

/// The ancestor level of [`talpid_cgroup::LOCKED_CGROUP_NAME`]: under the
/// included cgroup, which sits right under the root.
const LOCKED_CGROUP_LEVEL: u32 = 2;

/// One rule of the lock table, in both its chains: output, where a locked
/// socket's packet is judged, and input, where one arriving for it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockRule {
    AcceptLoopback,
    AcceptLan(IpNetwork),
    /// Outbound: fails the app at once rather than letting it time out.
    Reject,
    /// Inbound.
    Drop,
}

/// The rules of the lock table. While a tunnel is up there are none: the
/// policy then holds every app that is not excluded to the tunnel (a locked
/// app never is), and the output hook could not tell where an include-only
/// packet leaves once the mangle chain rerouted it. Without one, a locked
/// socket gets loopback and, when shared, the LAN.
fn lock_rules(tunnel_up: bool, lan: &[IpNetwork], direction: Direction) -> Vec<LockRule> {
    if tunnel_up {
        return Vec::new();
    }
    let mut rules = vec![LockRule::AcceptLoopback];
    rules.extend(lan.iter().copied().map(LockRule::AcceptLan));
    rules.push(match direction {
        Direction::Out => LockRule::Reject,
        Direction::In => LockRule::Drop,
    });
    rules
}

/// The LAN a locked app keeps when it is shared: the built-in ranges and
/// multicast.
fn lock_lan(allow_lan: bool) -> Vec<IpNetwork> {
    if !allow_lan {
        return Vec::new();
    }
    talpid_types::net::ALLOWED_LAN_NETS
        .iter()
        .chain(ALLOWED_LAN_MULTICAST_NETS.iter())
        .copied()
        .collect()
}

/// Locks the programs in `locked` to the tunnel: replaces the lock table in
/// one batch. `tunnel_up` says whether a tunnel carries traffic now.
pub fn set_app_lock(locked: &CGroup2, tunnel_up: bool, allow_lan: bool) -> Result<()> {
    let name = lock_table_name(warren_product_env::FIREWALL_ID);
    let table = Table::new(&name, ProtoFamily::Inet);
    let mut batch = Batch::new();
    batch.add(&table, nftnl::MsgType::Add);
    batch.add(&table, nftnl::MsgType::Del);
    batch.add(&table, nftnl::MsgType::Add);

    let lan = lock_lan(allow_lan);
    for (direction, chain_name, hook) in [
        (Direction::Out, OUT_CHAIN_NAME, nftnl::Hook::Out),
        (Direction::In, IN_CHAIN_NAME, nftnl::Hook::In),
    ] {
        let mut chain = Chain::new(chain_name, &table);
        chain.set_hook(hook, 0);
        chain.set_type(nftnl::ChainType::Filter);
        chain.set_policy(nftnl::Policy::Accept);
        batch.add(&chain, nftnl::MsgType::Add);
        for lock_rule in lock_rules(tunnel_up, &lan, direction) {
            let mut rule = Rule::new(&chain);
            rule.add_expr(&nft_expr!(socket cgroupv2 level LOCKED_CGROUP_LEVEL));
            rule.add_expr(&nft_expr!(cmp == locked.inode()));
            let end = match direction {
                Direction::Out => End::Dst,
                Direction::In => End::Src,
            };
            let verdict = match lock_rule {
                LockRule::AcceptLoopback => {
                    check_iface(&mut rule, direction, "lo")?;
                    Verdict::Accept
                }
                LockRule::AcceptLan(net) => {
                    check_net(&mut rule, end, net);
                    Verdict::Accept
                }
                LockRule::Reject => Verdict::Reject(RejectionType::Icmp(IcmpCode::PortUnreach)),
                LockRule::Drop => Verdict::Drop,
            };
            add_verdict(&mut rule, &verdict);
            batch.add(&rule, nftnl::MsgType::Add);
        }
    }
    Firewall::send_and_process(&batch.finalize())
}

/// Removes the lock table of the environment `firewall_id`.
fn remove_app_lock(firewall_id: &str) -> Result<()> {
    let name = lock_table_name(firewall_id);
    let table = Table::new(&name, ProtoFamily::Inet);
    let mut batch = Batch::new();
    batch.add(&table, nftnl::MsgType::Add);
    batch.add(&table, nftnl::MsgType::Del);
    Firewall::send_and_process(&batch.finalize())
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    #[test]
    fn with_no_tunnel_a_locked_app_keeps_loopback_alone() {
        assert_eq!(
            lock_rules(false, &[], Direction::Out),
            [LockRule::AcceptLoopback, LockRule::Reject]
        );
        assert_eq!(
            lock_rules(false, &[], Direction::In),
            [LockRule::AcceptLoopback, LockRule::Drop]
        );
    }

    #[test]
    fn a_shared_lan_stays_open_to_a_locked_app() {
        let lan = lock_lan(true);
        let rules = lock_rules(false, &lan, Direction::Out);

        assert_eq!(rules.first(), Some(&LockRule::AcceptLoopback));
        assert_eq!(rules.last(), Some(&LockRule::Reject));
        assert!(rules.contains(&LockRule::AcceptLan("192.168.0.0/16".parse().unwrap())));
        assert!(lock_lan(false).is_empty());
    }

    #[test]
    fn a_tunnel_leaves_the_locked_apps_to_the_policy() {
        assert!(lock_rules(true, &lock_lan(true), Direction::Out).is_empty());
        assert!(lock_rules(true, &[], Direction::In).is_empty());
    }

    #[test]
    fn each_environment_locks_in_a_table_of_its_own() {
        assert_eq!(lock_table_name("mullvad").to_str(), Ok("mullvad-locks"));
        assert_ne!(lock_table_name("mullvad"), lock_table_name("warren-beta"));
    }
}

#[cfg(test)]
mod include_only_tests {
    use super::*;
    use std::net::Ipv4Addr;
    use talpid_dns::DnsConfig;

    const TUN: &str = "wg0-warren";
    const GATEWAY: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1));

    fn tunnel() -> TunnelMetadata {
        TunnelMetadata {
            interface: TUN.to_owned(),
            ips: vec![IpAddr::V4(Ipv4Addr::new(10, 66, 0, 2))],
            ipv4_gateway: Ipv4Addr::new(10, 66, 0, 1),
            ipv6_gateway: None,
            daita_active: false,
            effective_mtu: None,
            legs_bonded: 0,
            legs_not_delivering: 0,
            landed_next_hop: None,
            over_carrier: false,
        }
    }

    fn connected() -> FirewallPolicy {
        FirewallPolicy::Connected {
            peer_endpoints: vec![],
            tunnel: tunnel(),
            allow_lan: false,
            lan_networks: vec![],
            dns_config: DnsConfig::default().resolve(&[GATEWAY]),
        }
    }

    fn blocked() -> FirewallPolicy {
        FirewallPolicy::Blocked {
            allow_lan: false,
            lan_networks: vec![],
            allowed_endpoint: None,
        }
    }

    fn connecting() -> FirewallPolicy {
        FirewallPolicy::Connecting {
            peer_endpoints: vec![],
            tunnel: Some(tunnel()),
            allow_lan: false,
            lan_networks: vec![],
            allowed_endpoint: AllowedEndpoint {
                endpoint: Endpoint::new(Ipv4Addr::LOCALHOST, 443, TransportProtocol::Tcp),
                clients: talpid_types::net::AllowedClients::Root,
            },
            allowed_tunnel_traffic: AllowedTunnelTraffic::All,
        }
    }

    #[test]
    fn included_traffic_fails_at_once_until_the_tunnel_is_connected() {
        for policy in [blocked(), connecting()] {
            let head = include_only_head(&policy);

            assert!(head.contains(&IncludeRule::RejectIncluded), "{head:?}");
            assert!(!head.contains(&IncludeRule::AcceptIncluded), "{head:?}");
            assert!(
                head.contains(&IncludeRule::DropIncludedOffTunnel(None)),
                "{head:?}"
            );
            assert!(
                head.contains(&IncludeRule::DropArrivalsForIncludedSockets(None)),
                "{head:?}"
            );
        }
    }

    /// The regression the real-network test found: a check of the output
    /// device in the output hook sees the device the socket was routed to
    /// before the include mark, so it rejected every included packet.
    #[test]
    fn a_connected_host_judges_where_included_traffic_leaves_after_routing() {
        let policy = connected();

        let head = include_only_head(&policy);

        assert!(head.contains(&IncludeRule::AcceptIncluded));
        assert!(!head.contains(&IncludeRule::RejectIncluded));
        assert!(head.contains(&IncludeRule::DropIncludedOffTunnel(Some(TUN))));
        assert!(head.contains(&IncludeRule::DropIncludedArrivingOffTunnel(Some(TUN))));
        assert!(head.contains(&IncludeRule::DropArrivalsForIncludedSockets(Some(TUN))));
        assert!(head.contains(&IncludeRule::RemarkIncludedReplies(TUN)));
        assert!(head.contains(&IncludeRule::MasqueradeIncludedIntoTunnel(TUN)));
    }

    #[test]
    fn included_dns_reaches_only_the_tunnel_resolvers() {
        let policy = connected();

        let head = include_only_head(&policy);
        let position = |wanted: &IncludeRule<'_>| head.iter().position(|rule| rule == wanted);

        assert!(
            position(&IncludeRule::AcceptIncludedDns(GATEWAY))
                < position(&IncludeRule::RejectIncludedOtherDns)
        );
        assert!(
            position(&IncludeRule::RejectIncludedOtherDns) < position(&IncludeRule::AcceptIncluded)
        );
    }

    #[test]
    fn the_tunnel_resolvers_are_reached_like_an_included_app_while_connected() {
        let connected = connected();
        let blocked = blocked();

        let connected_head = include_only_head(&connected);
        let blocked_head = include_only_head(&blocked);

        assert!(connected_head.contains(&IncludeRule::TunnelDnsAsIncluded(GATEWAY)));
        assert!(
            !blocked_head
                .iter()
                .any(|rule| matches!(rule, IncludeRule::TunnelDnsAsIncluded(_))),
            "{blocked_head:?}"
        );
    }

    #[test]
    fn included_sockets_are_marked_before_their_traffic_is_judged() {
        let policy = connected();

        let head = include_only_head(&policy);
        let position = |wanted: &IncludeRule<'_>| head.iter().position(|rule| rule == wanted);

        assert!(
            position(&IncludeRule::MarkIncludedSockets) < position(&IncludeRule::AcceptIncluded)
        );
    }

    #[test]
    fn what_the_tunnel_delivers_is_judged_by_its_socket_whenever_there_is_a_tunnel() {
        for policy in [connected(), connecting()] {
            let head = include_only_head(&policy);
            let position = |wanted: &IncludeRule<'_>| head.iter().position(|rule| rule == wanted);

            assert!(
                position(&IncludeRule::MarkArrivalsForIncludedSockets(TUN))
                    < position(&IncludeRule::DropNewArrivalsNotIncluded(TUN)),
                "{head:?}"
            );
        }
        let blocked = blocked();
        let blocked_head = include_only_head(&blocked);
        assert!(
            !blocked_head.iter().any(|rule| matches!(
                rule,
                IncludeRule::MarkArrivalsForIncludedSockets(_)
                    | IncludeRule::DropNewArrivalsNotIncluded(_)
            )),
            "{blocked_head:?}"
        );
    }

    /// The reverse-path check of an arrival's first packet reads the mark
    /// the remark gives an included connection, so the connection must be
    /// marked included before.
    #[test]
    fn an_arrival_is_marked_included_before_its_packets_are_remarked() {
        let policy = connected();

        let head = include_only_head(&policy);
        let position = |wanted: &IncludeRule<'_>| head.iter().position(|rule| rule == wanted);

        assert!(
            position(&IncludeRule::MarkArrivalsForIncludedSockets(TUN))
                < position(&IncludeRule::RemarkIncludedReplies(TUN))
        );
    }

    #[test]
    fn wildcard_udp_answers_from_the_tunnel_address_only_while_connected() {
        let (connected, connecting) = (connected(), connecting());

        let connected_head = include_only_head(&connected);
        let connecting_head = include_only_head(&connecting);

        assert!(
            connected_head.contains(&IncludeRule::AnswerWildcardUdpFromTunnel(Ipv4Addr::new(
                10, 66, 0, 2
            )))
        );
        assert!(
            !connecting_head
                .iter()
                .any(|rule| matches!(rule, IncludeRule::AnswerWildcardUdpFromTunnel(_))),
            "{connecting_head:?}"
        );
    }

    #[test]
    fn the_rest_of_the_host_keeps_its_connection_in_every_state() {
        for policy in [connected(), blocked()] {
            let tail = include_only_tail(&policy);

            assert_eq!(tail.last(), Some(&IncludeRule::AcceptNotIncluded));
        }
    }

    #[test]
    fn probes_for_the_tunnel_address_stay_blocked_while_the_rest_is_accepted() {
        let policy = connected();

        let tail = include_only_tail(&policy);

        assert_eq!(
            tail.first(),
            Some(&IncludeRule::BlockTunnelAddressProbes(&tunnel()))
        );
    }
}

/// Against the kernel's nftables: run as root, or in a network namespace with `CAP_NET_ADMIN`
/// (`docker run --cap-add NET_ADMIN`). They add and remove this build's table.
#[cfg(test)]
mod drop_tests {
    use super::*;

    fn blocked() -> FirewallPolicy {
        FirewallPolicy::Blocked {
            allow_lan: false,
            lan_networks: vec![],
            allowed_endpoint: None,
        }
    }

    fn table_present() -> bool {
        Firewall::new(0, None, None)
            .unwrap()
            .fetch_table_set()
            .unwrap()
            .contains(table_name())
    }

    /// Dropping the firewall is never a decision to lift the kill switch:
    /// only an explicit reset does that, at the places that decide it.
    #[test]
    #[ignore = "needs CAP_NET_ADMIN"]
    fn a_dropped_firewall_keeps_its_policy() {
        let mut firewall = Firewall::new(0, None, None).unwrap();
        firewall.apply_policy(blocked()).unwrap();

        drop(firewall);

        let kept = table_present();
        Firewall::new(0, None, None)
            .unwrap()
            .reset_policy()
            .unwrap();
        assert!(kept);
    }

    #[test]
    #[ignore = "needs CAP_NET_ADMIN"]
    fn an_explicit_reset_removes_the_policy() {
        let mut firewall = Firewall::new(0, None, None).unwrap();
        firewall.apply_policy(blocked()).unwrap();

        firewall.reset_policy().unwrap();

        assert!(!table_present());
    }

    /// Off-link, so a refusal can only be the policy's: nothing answers there
    /// in time, and a connection the policy admits times out instead.
    const API: &str = "192.0.2.1:443";

    fn refused_by_the_policy() -> bool {
        let api: std::net::SocketAddr = API.parse().unwrap();
        match std::net::TcpStream::connect_timeout(&api, std::time::Duration::from_millis(1500)) {
            Err(error) => error.kind() == io::ErrorKind::ConnectionRefused,
            Ok(_) => false,
        }
    }

    /// Lifts this build's policy when dropped, a failing test included, so a
    /// run as root never leaves the host blocked.
    struct ResetOnDrop;

    impl Drop for ResetOnDrop {
        fn drop(&mut self) {
            if let Ok(mut firewall) = Firewall::new(0, None, None) {
                let _ = firewall.reset_policy();
            }
        }
    }

    /// A daemon restarted behind its kill switch starts behind the early-boot
    /// block, which admits no API: systemd runs that unit again before every
    /// start of the daemon. The block the daemon keeps is its own from its
    /// first instant, so its first token round reaches the API.
    #[test]
    #[ignore = "needs CAP_NET_ADMIN"]
    fn a_firewall_started_to_keep_the_block_admits_its_api_at_once() {
        let api: std::net::SocketAddr = API.parse().unwrap();
        let _reset = ResetOnDrop;
        Firewall::new(0, None, None)
            .unwrap()
            .apply_policy(blocked())
            .unwrap();
        let early_boot_refuses = refused_by_the_policy();

        let restarted = Firewall::from_args(FirewallArguments {
            initial_state: super::super::InitialFirewallState::Blocked(AllowedEndpoint {
                endpoint: Endpoint::from_socket_address(api, TransportProtocol::Tcp),
                clients: talpid_types::net::AllowedClients::Root,
            }),
            allow_lan: false,
            lan_networks: vec![],
            linux_ids: crate::tunnel_state_machine::LinuxNetworkingIdentifiers {
                fwmark: 0,
                table_id: 0,
                excluded_cgroup2: None,
                net_cls: None,
                included_cgroup2: None,
            },
        })
        .unwrap();
        let admitted = !refused_by_the_policy();
        let still_blocking = table_present();
        drop(restarted);

        assert!(
            early_boot_refuses,
            "the early-boot block let the API through"
        );
        assert!(admitted, "the kept block refused the daemon's own API");
        assert!(still_blocking, "the kept block was lifted");
    }
}

/// The lock table against the real kernel. Each test moves its own process
/// into a cgroup two levels down, as the locked programs are, then back.
#[cfg(test)]
mod lock_kernel_tests {
    use super::*;
    use std::net::{SocketAddr, TcpStream};
    use std::sync::Mutex;
    use std::time::Duration;

    /// One process, one cgroup: the tests take turns.
    static CGROUP: Mutex<()> = Mutex::new(());

    /// Off-link, so a refusal can only be the lock's: nothing answers there
    /// in time, and a connection that is not refused times out instead.
    const PROBE: &str = "192.0.2.1:9";

    struct InLockedCgroup {
        root: CGroup2,
        locked: CGroup2,
    }

    impl InLockedCgroup {
        fn enter() -> Self {
            let root = CGroup2::open(talpid_cgroup::CGROUP2_DEFAULT_MOUNT_PATH).unwrap();
            let locked = root
                .create_or_open_child("warren-lock-test")
                .unwrap()
                .create_or_open_child("locked")
                .unwrap();
            locked.add_pid(nix::unistd::getpid()).unwrap();
            InLockedCgroup { root, locked }
        }
    }

    impl Drop for InLockedCgroup {
        fn drop(&mut self) {
            let _ = self.root.add_pid(nix::unistd::getpid());
            let _ = remove_app_lock(warren_product_env::FIREWALL_ID);
        }
    }

    fn refused_by_the_lock() -> bool {
        let probe: SocketAddr = PROBE.parse().unwrap();
        match TcpStream::connect_timeout(&probe, Duration::from_millis(1500)) {
            Err(error) => error.kind() == io::ErrorKind::ConnectionRefused,
            Ok(_) => false,
        }
    }

    #[test]
    #[ignore = "needs root: moves this process between cgroups and edits nftables"]
    fn a_locked_program_reaches_nothing_with_no_tunnel_and_is_released_by_one() {
        let _turn = CGROUP.lock().unwrap_or_else(|poison| poison.into_inner());
        let cgroup = InLockedCgroup::enter();
        assert!(
            !refused_by_the_lock(),
            "something else refuses the probe already"
        );

        set_app_lock(&cgroup.locked, false, false).unwrap();
        let locked = refused_by_the_lock();
        set_app_lock(&cgroup.locked, true, false).unwrap();
        let released = !refused_by_the_lock();

        assert!(
            locked,
            "a locked program reached the network with no tunnel"
        );
        assert!(released, "the lock outlived the tunnel");
    }

    #[test]
    #[ignore = "needs root: moves this process between cgroups and edits nftables"]
    fn the_lock_outlives_a_reset_of_the_policy_and_recovery_removes_it() {
        let _turn = CGROUP.lock().unwrap_or_else(|poison| poison.into_inner());
        let cgroup = InLockedCgroup::enter();
        set_app_lock(&cgroup.locked, false, false).unwrap();

        Firewall::new(0, None, None)
            .unwrap()
            .reset_policy()
            .unwrap();
        let kept = refused_by_the_lock();
        Firewall::new(0, None, None)
            .unwrap()
            .reset_policy_all_generations()
            .unwrap();
        let removed = !refused_by_the_lock();

        assert!(kept, "a policy reset lifted the lock");
        assert!(removed, "recovery left the lock");
    }

    #[test]
    #[ignore = "needs root: moves this process between cgroups and edits nftables"]
    fn a_program_outside_the_locked_cgroup_is_never_held() {
        let _turn = CGROUP.lock().unwrap_or_else(|poison| poison.into_inner());
        let cgroup = InLockedCgroup::enter();
        set_app_lock(&cgroup.locked, false, false).unwrap();

        cgroup.root.add_pid(nix::unistd::getpid()).unwrap();

        assert!(
            !refused_by_the_lock(),
            "the lock held a program it does not name"
        );
    }
}

#[cfg(test)]
mod dns_gate_tests {
    use super::*;
    use std::net::Ipv4Addr;
    use talpid_dns::DnsConfig;

    const GATEWAY: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1));

    #[test]
    fn only_the_allowed_resolvers_get_through_by_default() {
        let config = DnsConfig::default().resolve(&[GATEWAY]);

        assert_eq!(connected_dns_gate(&config), [DnsGate::DropElsewhere]);
    }

    #[test]
    fn any_resolver_is_reached_through_the_tunnel_and_never_beside_it() {
        let config = DnsConfig::default()
            .allow_external_dns(true)
            .resolve(&[GATEWAY]);

        assert_eq!(
            connected_dns_gate(&config),
            [DnsGate::AcceptAnyThroughTunnel, DnsGate::DropElsewhere]
        );
    }
}

/// The DNS gate against the kernel's nftables: run as root. A dummy interface
/// stands in for the tunnel, and the probes are TCP so that the policy's reject
/// answers at once while an accepted connection times out.
#[cfg(test)]
mod dns_gate_kernel_tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use talpid_dns::DnsConfig;

    const TUN: &str = "warren-dnstest";
    /// Shared on the LAN, so only the DNS gate can refuse it.
    const LAN_RESOLVER: &str = "192.0.2.1:53";
    /// Routed into the stand-in tunnel, where nothing answers.
    const TUNNEL_RESOLVER: &str = "198.51.100.1:53";

    struct StandInTunnel;

    impl StandInTunnel {
        fn up() -> Self {
            let ip = |args: &[&str]| {
                let status = Command::new("ip").args(args).status().unwrap();
                assert!(status.success(), "ip {args:?}");
            };
            let _ = Command::new("ip")
                .args(["link", "del", TUN])
                .stderr(Stdio::null())
                .status();
            ip(&["link", "add", TUN, "type", "dummy"]);
            ip(&["addr", "add", "10.66.0.2/32", "dev", TUN]);
            ip(&["link", "set", TUN, "up"]);
            ip(&["route", "add", "198.51.100.0/24", "dev", TUN]);
            StandInTunnel
        }
    }

    impl Drop for StandInTunnel {
        fn drop(&mut self) {
            let _ = Command::new("ip").args(["link", "del", TUN]).status();
        }
    }

    fn connected_with_external_dns() -> FirewallPolicy {
        FirewallPolicy::Connected {
            peer_endpoints: vec![],
            tunnel: TunnelMetadata {
                interface: TUN.to_owned(),
                ips: vec![IpAddr::V4(Ipv4Addr::new(10, 66, 0, 2))],
                ipv4_gateway: Ipv4Addr::new(10, 66, 0, 1),
                ipv6_gateway: None,
                daita_active: false,
                effective_mtu: None,
                legs_bonded: 0,
                legs_not_delivering: 0,
                landed_next_hop: None,
                over_carrier: false,
            },
            allow_lan: true,
            lan_networks: vec!["192.0.2.0/24".parse().unwrap()],
            dns_config: DnsConfig::default()
                .allow_external_dns(true)
                .resolve(&[IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1))]),
        }
    }

    fn refused(target: &str) -> bool {
        let target: SocketAddr = target.parse().unwrap();
        match TcpStream::connect_timeout(&target, Duration::from_millis(1500)) {
            Err(error) => error.kind() == io::ErrorKind::ConnectionRefused,
            Ok(_) => false,
        }
    }

    #[test]
    #[ignore = "needs root"]
    fn external_dns_reaches_resolvers_through_the_tunnel_only() {
        let _tunnel = StandInTunnel::up();
        let mut firewall = Firewall::new(0, None, None).unwrap();
        firewall
            .apply_policy(connected_with_external_dns())
            .unwrap();

        let lan_refused = refused(LAN_RESOLVER);
        let tunnel_refused = refused(TUNNEL_RESOLVER);

        firewall.reset_policy().unwrap();
        assert!(lan_refused, "DNS to a LAN resolver left beside the tunnel");
        assert!(!tunnel_refused, "DNS through the tunnel was refused");
    }

    /// A shared LAN that routes the exit's pool, standing in for a network
    /// that claims the content-blocking resolver's address.
    const LAN: &str = "warren-dnslan";

    fn ip(args: &[&str]) {
        let status = Command::new("ip").args(args).status().unwrap();
        assert!(status.success(), "ip {args:?}");
    }

    struct StandInLan;

    impl StandInLan {
        fn up() -> Self {
            let _ = Command::new("ip")
                .args(["link", "del", LAN])
                .stderr(Stdio::null())
                .status();
            ip(&["link", "add", LAN, "type", "dummy"]);
            ip(&["addr", "add", "10.77.0.2/24", "dev", LAN]);
            ip(&["link", "set", LAN, "up"]);
            StandInLan
        }
    }

    impl Drop for StandInLan {
        fn drop(&mut self) {
            let _ = Command::new("ip").args(["link", "del", LAN]).status();
        }
    }

    #[test]
    #[ignore = "needs root"]
    fn a_content_blocking_resolver_is_reached_through_the_tunnel_only() {
        let resolver = talpid_types::net::content_blocking_resolver(
            talpid_types::net::BLOCK_ADS | talpid_types::net::BLOCK_TRACKERS,
        )
        .unwrap();
        let target = SocketAddr::from((resolver, 53)).to_string();
        let block = talpid_types::net::CONTENT_BLOCKING_RESOLVERS.to_string();
        let _tunnel = StandInTunnel::up();
        let _lan = StandInLan::up();
        let mut policy = connected_with_external_dns();
        if let FirewallPolicy::Connected {
            dns_config,
            lan_networks,
            ..
        } = &mut policy
        {
            *dns_config = DnsConfig::from_addresses(&[IpAddr::V4(resolver)], &[])
                .resolve(&[IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1))]);
            *lan_networks = vec!["10.0.0.0/8".parse().unwrap()];
        }
        let mut firewall = Firewall::new(0, None, None).unwrap();
        firewall.apply_policy(policy).unwrap();

        ip(&["route", "replace", &block, "dev", TUN]);
        let in_tunnel = sent(&target);
        ip(&["route", "replace", &block, "dev", LAN]);
        let beside_tunnel = sent(&target);

        firewall.reset_policy().unwrap();
        assert!(in_tunnel, "the resolver was not reached in the tunnel");
        assert!(!beside_tunnel, "the resolver was reached beside the tunnel");
    }

    /// Whether the SYN left: nothing answers on a dummy device, so a connection
    /// the policy lets out times out, while a reject or a drop in the output
    /// chain fails at once.
    fn sent(target: &str) -> bool {
        let target: SocketAddr = target.parse().unwrap();
        match TcpStream::connect_timeout(&target, Duration::from_millis(1500)) {
            Err(error) => error.kind() == io::ErrorKind::TimedOut,
            Ok(_) => false,
        }
    }
}

/// Private destinations sent into the tunnel, against the kernel's nftables: run
/// as root.
#[cfg(test)]
mod lan_in_tunnel_kernel_tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::process::{Command, Stdio};
    use talpid_dns::DnsConfig;

    const TUN: &str = "warren-lantest";

    struct StandInTunnel;

    impl StandInTunnel {
        fn up() -> Self {
            let ip = |args: &[&str]| {
                let status = Command::new("ip").args(args).status().unwrap();
                assert!(status.success(), "ip {args:?}");
            };
            let _ = Command::new("ip")
                .args(["link", "del", TUN])
                .stderr(Stdio::null())
                .status();
            ip(&["link", "add", TUN, "type", "dummy"]);
            ip(&["addr", "add", "10.66.0.2/32", "dev", TUN]);
            ip(&["link", "set", TUN, "up"]);
            // A private network and the exit's pool, both routed into the tunnel.
            ip(&["route", "add", "172.20.0.0/24", "dev", TUN]);
            ip(&["route", "add", "10.66.0.0/24", "dev", TUN]);
            StandInTunnel
        }
    }

    impl Drop for StandInTunnel {
        fn drop(&mut self) {
            let _ = Command::new("ip").args(["link", "del", TUN]).status();
        }
    }

    fn connected() -> FirewallPolicy {
        FirewallPolicy::Connected {
            peer_endpoints: vec![],
            tunnel: TunnelMetadata {
                interface: TUN.to_owned(),
                ips: vec![IpAddr::V4(Ipv4Addr::new(10, 66, 0, 2))],
                ipv4_gateway: Ipv4Addr::new(10, 66, 0, 1),
                ipv6_gateway: None,
                daita_active: false,
                effective_mtu: None,
                legs_bonded: 0,
                legs_not_delivering: 0,
                landed_next_hop: None,
                over_carrier: false,
            },
            allow_lan: false,
            lan_networks: vec![],
            dns_config: DnsConfig::default().resolve(&[IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1))]),
        }
    }

    /// A datagram the output chain drops fails its send with EPERM; one the
    /// policy lets into the stand-in tunnel is sent and vanishes.
    fn dropped(target: &str) -> bool {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        match socket.send_to(b"probe", target) {
            Err(error) => error.kind() == io::ErrorKind::PermissionDenied,
            Ok(_) => false,
        }
    }

    #[test]
    #[ignore = "needs root"]
    fn private_destinations_never_enter_the_tunnel_but_the_exit_pool_does() {
        let _tunnel = StandInTunnel::up();
        let mut firewall = Firewall::new(0, None, None).unwrap();
        firewall.apply_policy(connected()).unwrap();

        let private_dropped = dropped("172.20.0.9:80");
        let pool_dropped = dropped("10.66.0.9:80");

        firewall.reset_policy().unwrap();
        assert!(
            private_dropped,
            "a private destination was let into the tunnel"
        );
        assert!(
            !pool_dropped,
            "the exit's own pool was dropped in the tunnel"
        );
    }
}

/// A packet with the tunnel's source address leaves only through the tunnel,
/// against the real kernel: an application outside the tunnel that answers a
/// datagram the tunnel delivered to it (a forwarded port) must not answer
/// beside it.
#[cfg(test)]
mod tunnel_source_kernel_tests {
    use super::*;
    use std::net::{Ipv4Addr, UdpSocket};
    use std::process::{Command, Stdio};
    use talpid_dns::DnsConfig;

    const TUN: &str = "warren-srctun";
    const LAN: &str = "warren-srclan";
    const TUNNEL_IP: Ipv4Addr = Ipv4Addr::new(10, 66, 0, 2);
    const LAN_IP: Ipv4Addr = Ipv4Addr::new(10, 88, 0, 2);
    /// A peer on the shared LAN, which LAN sharing lets the host reach.
    const LAN_PEER: &str = "10.88.0.9:9";

    fn ip(args: &[&str]) {
        let status = Command::new("ip").args(args).status().unwrap();
        assert!(status.success(), "ip {args:?}");
    }

    /// A stand-in tunnel and a stand-in physical LAN, both dummies.
    struct StandIns;

    impl StandIns {
        fn up() -> Self {
            for link in [TUN, LAN] {
                let _ = Command::new("ip")
                    .args(["link", "del", link])
                    .stderr(Stdio::null())
                    .status();
                ip(&["link", "add", link, "type", "dummy"]);
            }
            ip(&["addr", "add", "10.66.0.2/32", "dev", TUN]);
            ip(&["addr", "add", "10.88.0.2/24", "dev", LAN]);
            ip(&["link", "set", TUN, "up"]);
            ip(&["link", "set", LAN, "up"]);
            StandIns
        }
    }

    impl Drop for StandIns {
        fn drop(&mut self) {
            for link in [TUN, LAN] {
                let _ = Command::new("ip").args(["link", "del", link]).status();
            }
        }
    }

    fn connected_sharing_the_lan() -> FirewallPolicy {
        FirewallPolicy::Connected {
            peer_endpoints: vec![],
            tunnel: TunnelMetadata {
                interface: TUN.to_owned(),
                ips: vec![IpAddr::V4(TUNNEL_IP)],
                ipv4_gateway: Ipv4Addr::new(10, 66, 0, 1),
                ipv6_gateway: None,
                daita_active: false,
                effective_mtu: None,
                legs_bonded: 0,
                legs_not_delivering: 0,
                landed_next_hop: None,
                over_carrier: false,
            },
            allow_lan: true,
            lan_networks: vec!["10.88.0.0/24".parse().unwrap()],
            dns_config: DnsConfig::default().resolve(&[IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1))]),
        }
    }

    fn sent_on_lan() -> u64 {
        std::fs::read_to_string(format!("/sys/class/net/{LAN}/statistics/tx_packets"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    /// How many of five datagrams from a socket bound to `source` left on the
    /// LAN toward its peer.
    fn left_on_lan_from(source: Ipv4Addr) -> u64 {
        left_on_lan_sized(source, b"reply")
    }

    fn left_on_lan_sized(source: Ipv4Addr, payload: &[u8]) -> u64 {
        let socket = UdpSocket::bind((source, 0)).unwrap();
        let before = sent_on_lan();
        for _ in 0..5 {
            let _ = socket.send_to(payload, LAN_PEER);
        }
        sent_on_lan() - before
    }

    #[test]
    #[ignore = "needs root"]
    fn a_packet_with_the_tunnel_source_never_leaves_beside_the_tunnel() {
        let _stand_ins = StandIns::up();
        let mut firewall = Firewall::new(0, None, None).unwrap();
        firewall.apply_policy(connected_sharing_the_lan()).unwrap();

        let tunnel_sourced = left_on_lan_from(TUNNEL_IP);
        let lan_sourced = left_on_lan_from(LAN_IP);

        firewall.reset_policy().unwrap();
        assert_eq!(
            tunnel_sourced, 0,
            "a packet with the tunnel's address left on the LAN"
        );
        assert_eq!(lan_sourced, 5, "LAN sharing was cut");
    }

    /// The kernel fragments a packet after the postrouting hook, so the rule
    /// judges the whole datagram and none of its fragments leaves either.
    #[test]
    #[ignore = "needs root"]
    fn a_reply_larger_than_the_mtu_leaves_no_fragment_beside_the_tunnel() {
        let _stand_ins = StandIns::up();
        let mut firewall = Firewall::new(0, None, None).unwrap();
        firewall.apply_policy(connected_sharing_the_lan()).unwrap();

        let large = [0u8; 3000];
        let tunnel_sourced = left_on_lan_sized(TUNNEL_IP, &large);
        let lan_sourced = left_on_lan_sized(LAN_IP, &large);

        firewall.reset_policy().unwrap();
        assert_eq!(
            tunnel_sourced, 0,
            "a fragment with the tunnel's address left"
        );
        assert!(lan_sourced >= 10, "the LAN's own large datagrams were cut");
    }
}

/// A forwarded port under include-only, against the real kernel: run as root.
/// A veth pair stands in for the tunnel, its far end in a network namespace
/// where the remote peer sends from, as an exit's forward would deliver it;
/// a dummy stands in for the physical network, which the host's main table
/// reaches the peer through. The tunnel table is looked up for the include
/// mark only, as the include-only route split installs it.
#[cfg(test)]
mod forwarded_inbound_kernel_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use talpid_dns::DnsConfig;

    /// One process, one cgroup: the tests take turns.
    static TURN: Mutex<()> = Mutex::new(());

    const NETNS: &str = "warren-fwd-remote";
    const TUN: &str = "warren-fwdtun";
    const PEER: &str = "warren-fwdpeer";
    const LAN: &str = "warren-fwdlan";
    const TUN_MAC: &str = "02:00:00:66:00:02";
    const PEER_MAC: &str = "02:00:00:66:00:01";
    const TUNNEL_TABLE: &str = "4711";
    const TUNNEL_IP: Ipv4Addr = Ipv4Addr::new(10, 66, 0, 2);
    const REMOTE_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 7);
    const INCLUDED_CGROUP: &str = "warren-fwd-test-included";
    const WAIT: Duration = Duration::from_millis(1500);

    fn ip(args: &[&str]) {
        let status = Command::new("ip").args(args).status().unwrap();
        assert!(status.success(), "ip {args:?}");
    }

    fn quiet_ip(args: &[&str]) {
        let _ = Command::new("ip").args(args).stderr(Stdio::null()).status();
    }

    /// The stand-in tunnel, the remote's namespace, the stand-in physical
    /// network, the include-only routing and the included cgroup.
    struct StandIns {
        root: CGroup2,
        included: CGroup2,
        home: CGroup2,
    }

    impl StandIns {
        fn up() -> Self {
            Self::down();
            let mark = format!("{INCLUDE_FWMARK:#x}");
            ip(&["netns", "add", NETNS]);
            ip(&[
                "link", "add", TUN, "address", TUN_MAC, "type", "veth", "peer", "name", PEER,
                "address", PEER_MAC,
            ]);
            ip(&["link", "set", PEER, "netns", NETNS]);
            ip(&["link", "add", LAN, "type", "dummy"]);
            // No router solicitation or listener report of their own: the
            // tests count every packet these links send.
            for link in [TUN, LAN] {
                fs::write(format!("/proc/sys/net/ipv6/conf/{link}/disable_ipv6"), "1").unwrap();
            }
            ip(&["addr", "add", "10.66.0.2/32", "dev", TUN]);
            ip(&["link", "set", TUN, "up"]);
            ip(&[
                "neigh",
                "replace",
                "203.0.113.7",
                "lladdr",
                PEER_MAC,
                "dev",
                TUN,
                "nud",
                "permanent",
            ]);
            ip(&[
                "route",
                "add",
                "203.0.113.0/24",
                "dev",
                TUN,
                "table",
                TUNNEL_TABLE,
            ]);
            ip(&[
                "rule",
                "add",
                "fwmark",
                &mark,
                "lookup",
                TUNNEL_TABLE,
                "pref",
                TUNNEL_TABLE,
            ]);
            ip(&["addr", "add", "10.88.0.2/24", "dev", LAN]);
            ip(&["link", "set", LAN, "up"]);
            ip(&["route", "add", "203.0.113.0/24", "dev", LAN]);
            ip(&["-n", NETNS, "link", "set", "lo", "up"]);
            ip(&["-n", NETNS, "addr", "add", "203.0.113.7/32", "dev", PEER]);
            ip(&["-n", NETNS, "link", "set", PEER, "up"]);
            ip(&["-n", NETNS, "route", "add", "10.66.0.2/32", "dev", PEER]);
            ip(&[
                "-n",
                NETNS,
                "neigh",
                "replace",
                "10.66.0.2",
                "lladdr",
                TUN_MAC,
                "dev",
                PEER,
                "nud",
                "permanent",
            ]);
            // Loose: what the tunnel delivers comes from an address the main
            // table reaches beside it, as it does on a real host.
            fs::write(format!("/proc/sys/net/ipv4/conf/{TUN}/rp_filter"), "2").unwrap();

            let root = CGroup2::open(talpid_cgroup::CGROUP2_DEFAULT_MOUNT_PATH).unwrap();
            let included = root.create_or_open_child(INCLUDED_CGROUP).unwrap();
            let own = fs::read_to_string("/proc/self/cgroup").unwrap();
            let own = own
                .lines()
                .find_map(|line| line.strip_prefix("0::"))
                .unwrap()
                .trim_start_matches('/')
                .to_owned();
            let home = CGroup2::open(
                std::path::Path::new(talpid_cgroup::CGROUP2_DEFAULT_MOUNT_PATH).join(own),
            )
            .unwrap();
            StandIns {
                root,
                included,
                home,
            }
        }

        fn down() {
            let mark = format!("{INCLUDE_FWMARK:#x}");
            quiet_ip(&[
                "rule",
                "del",
                "fwmark",
                &mark,
                "lookup",
                TUNNEL_TABLE,
                "pref",
                TUNNEL_TABLE,
            ]);
            quiet_ip(&["route", "flush", "table", TUNNEL_TABLE]);
            quiet_ip(&["link", "del", TUN]);
            quiet_ip(&["link", "del", LAN]);
            quiet_ip(&["netns", "del", NETNS]);
        }

        fn firewall(&self) -> Firewall {
            let mut firewall = Firewall::new(0, None, None).unwrap();
            firewall.included_cgroup2 = Some(self.included.try_clone().unwrap());
            firewall.set_include_only(true);
            firewall.apply_policy(connected()).unwrap();
            firewall
        }

        /// Binds a TCP listener and a UDP socket on every address, from the
        /// included cgroup or from this process's own, then comes back: a
        /// socket keeps the cgroup it was created in.
        fn listen(&self, included: bool, port: u16) -> (TcpListener, UdpSocket) {
            if included {
                self.included.add_pid(nix::unistd::getpid()).unwrap();
            }
            let sockets = (
                TcpListener::bind(("0.0.0.0", port)),
                UdpSocket::bind(("0.0.0.0", port)),
            );
            self.home.add_pid(nix::unistd::getpid()).unwrap();
            (sockets.0.unwrap(), sockets.1.unwrap())
        }
    }

    impl Drop for StandIns {
        fn drop(&mut self) {
            let _ = self.home.add_pid(nix::unistd::getpid());
            let _ = Firewall::new(0, None, None).unwrap().reset_policy();
            Self::down();
            let _ = fs::remove_dir(self.root.path().join(INCLUDED_CGROUP));
        }
    }

    fn connected() -> FirewallPolicy {
        FirewallPolicy::Connected {
            peer_endpoints: vec![],
            tunnel: TunnelMetadata {
                interface: TUN.to_owned(),
                ips: vec![IpAddr::V4(TUNNEL_IP)],
                ipv4_gateway: Ipv4Addr::new(10, 66, 0, 1),
                ipv6_gateway: None,
                daita_active: false,
                effective_mtu: None,
                legs_bonded: 0,
                legs_not_delivering: 0,
                landed_next_hop: None,
                over_carrier: false,
            },
            allow_lan: false,
            lan_networks: vec![],
            dns_config: DnsConfig::default().resolve(&[IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1))]),
        }
    }

    fn sent_on(link: &str) -> u64 {
        fs::read_to_string(format!("/sys/class/net/{link}/statistics/tx_packets"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    /// Runs `probe` as the remote peer, in its namespace.
    fn from_remote<T: Send + 'static>(probe: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::spawn(move || {
            let namespace = fs::File::open(format!("/run/netns/{NETNS}")).unwrap();
            // SAFETY: setns on a descriptor this thread owns; it moves only
            // this thread, which ends with the probe.
            let entered = unsafe { libc::setns(namespace.as_raw_fd(), libc::CLONE_NEWNET) };
            assert_eq!(entered, 0, "setns: {}", io::Error::last_os_error());
            probe()
        })
        .join()
        .unwrap()
    }

    /// Answers whatever reaches the UDP socket within the wait, and says
    /// whether anything did.
    fn answer_udp(socket: UdpSocket) -> std::thread::JoinHandle<bool> {
        std::thread::spawn(move || {
            socket.set_read_timeout(Some(WAIT)).unwrap();
            let mut buf = [0u8; 64];
            match socket.recv_from(&mut buf) {
                Ok((_, from)) => {
                    let _ = socket.send_to(&[b'U'; 64], from);
                    true
                }
                Err(_) => false,
            }
        })
    }

    /// Answers the first connection accepted within the wait, and says
    /// whether one was.
    fn answer_tcp(listener: TcpListener) -> std::thread::JoinHandle<bool> {
        std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + WAIT * 2;
            while Instant::now() < deadline {
                if let Ok((mut stream, _)) = listener.accept() {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(WAIT)).unwrap();
                    let mut buf = [0u8; 8];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(&[b'T'; 64]);
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        })
    }

    /// The address the remote's datagram to `port` was answered from.
    fn udp_answer_from_remote(port: u16) -> Option<SocketAddr> {
        from_remote(move || {
            let socket = UdpSocket::bind((REMOTE_IP, 0)).unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            socket.send_to(b"hi", (TUNNEL_IP, port)).unwrap();
            let mut buf = [0u8; 128];
            socket.recv_from(&mut buf).ok().map(|(_, from)| from)
        })
    }

    /// The bytes the remote's connection to `port` got back.
    fn tcp_answer_from_remote(port: u16) -> Option<usize> {
        from_remote(move || {
            let target = SocketAddr::from((TUNNEL_IP, port));
            let mut stream = TcpStream::connect_timeout(&target, WAIT).ok()?;
            stream.set_read_timeout(Some(WAIT)).unwrap();
            stream.write_all(b"hi").ok()?;
            let mut buf = [0u8; 128];
            stream.read(&mut buf).ok().filter(|read| *read > 0)
        })
    }

    #[test]
    #[ignore = "needs root: network namespaces, cgroups and nftables"]
    fn an_included_listener_answers_a_forwarded_datagram_from_its_port_through_the_tunnel() {
        let _turn = TURN.lock().unwrap_or_else(|poison| poison.into_inner());
        let stand_ins = StandIns::up();
        let mut firewall = stand_ins.firewall();
        let (_listener, socket) = stand_ins.listen(true, 47311);
        let answering = answer_udp(socket);
        let lan_before = sent_on(LAN);

        let answer = udp_answer_from_remote(47311);

        let received = answering.join().unwrap();
        let lan_sent = sent_on(LAN) - lan_before;
        firewall.reset_policy().unwrap();
        assert!(received, "the included listener never got the datagram");
        assert_eq!(
            answer,
            Some(SocketAddr::from((TUNNEL_IP, 47311))),
            "the answer did not come back from the forwarded port through the tunnel"
        );
        assert_eq!(lan_sent, 0, "the included listener sent beside the tunnel");
    }

    #[test]
    #[ignore = "needs root: network namespaces, cgroups and nftables"]
    fn an_included_listener_answers_a_forwarded_connection_through_the_tunnel() {
        let _turn = TURN.lock().unwrap_or_else(|poison| poison.into_inner());
        let stand_ins = StandIns::up();
        let mut firewall = stand_ins.firewall();
        let (listener, _socket) = stand_ins.listen(true, 47312);
        let answering = answer_tcp(listener);
        let lan_before = sent_on(LAN);

        let answer = tcp_answer_from_remote(47312);

        let accepted = answering.join().unwrap();
        let lan_sent = sent_on(LAN) - lan_before;
        firewall.reset_policy().unwrap();
        assert!(
            accepted,
            "the included listener never accepted the connection"
        );
        assert_eq!(answer, Some(64), "the connection got no answer");
        assert_eq!(lan_sent, 0, "the included listener sent beside the tunnel");
    }

    #[test]
    #[ignore = "needs root: network namespaces, cgroups and nftables"]
    fn a_listener_kept_out_of_the_tunnel_gets_no_forwarded_datagram_and_answers_nowhere() {
        let _turn = TURN.lock().unwrap_or_else(|poison| poison.into_inner());
        let stand_ins = StandIns::up();
        let mut firewall = stand_ins.firewall();
        let (_listener, socket) = stand_ins.listen(false, 47313);
        let answering = answer_udp(socket);
        let (lan_before, tun_before) = (sent_on(LAN), sent_on(TUN));

        let answer = udp_answer_from_remote(47313);

        let received = answering.join().unwrap();
        let (lan_sent, tun_sent) = (sent_on(LAN) - lan_before, sent_on(TUN) - tun_before);
        firewall.reset_policy().unwrap();
        assert!(
            !received,
            "the tunnel delivered to a program kept out of it"
        );
        assert_eq!(answer, None, "the remote got an answer");
        assert_eq!(lan_sent, 0, "an answer left beside the tunnel");
        assert_eq!(tun_sent, 0, "a program kept out of the tunnel sent into it");
    }

    #[test]
    #[ignore = "needs root: network namespaces, cgroups and nftables"]
    fn a_listener_kept_out_of_the_tunnel_gets_no_forwarded_connection_and_answers_nowhere() {
        let _turn = TURN.lock().unwrap_or_else(|poison| poison.into_inner());
        let stand_ins = StandIns::up();
        let mut firewall = stand_ins.firewall();
        let (listener, _socket) = stand_ins.listen(false, 47314);
        let answering = answer_tcp(listener);
        let (lan_before, tun_before) = (sent_on(LAN), sent_on(TUN));

        let answer = tcp_answer_from_remote(47314);

        let accepted = answering.join().unwrap();
        let (lan_sent, tun_sent) = (sent_on(LAN) - lan_before, sent_on(TUN) - tun_before);
        firewall.reset_policy().unwrap();
        assert!(
            !accepted,
            "the tunnel delivered to a program kept out of it"
        );
        assert_eq!(answer, None, "the remote got an answer");
        assert_eq!(lan_sent, 0, "an answer left beside the tunnel");
        assert_eq!(tun_sent, 0, "a program kept out of the tunnel sent into it");
    }
}
