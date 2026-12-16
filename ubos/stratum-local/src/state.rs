// Copyright (C) 2026  Braiins Systems s.r.o.
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.
//
// Braiins Systems s.r.o. reserves the right to grant any party a license
// to this program, or any part thereof, under any terms, and such a grant
// shall be considered distinct from the grant above.

//! Per-session state for [`crate::StratumLocalClient`].

use heapless::Vec;
use mining_protocol::difficulty::Target;
use mining_protocol::{JobId, JobIdRing};
use stratum_local_proto::{
    DEFAULT_MAX_IN_FLIGHT_SHARES, InFlightShares, MAINNET_MAGIC, MAX_SCRIPT_PUBKEY_LEN,
    MAX_SESSION_EXTRANONCE_LEN, REGTEST_MAGIC, SIGNET_MAGIC, TESTNET4_MAGIC, TESTNET5_MAGIC,
    TargetState, decode_script_pubkey,
};

/// Maximum unacknowledged shares tracked concurrently per session (Section 2.3).
pub const MAX_IN_FLIGHT_SHARES: usize = DEFAULT_MAX_IN_FLIGHT_SHARES;

/// Number of recent `MiningJob` entries retained for share submission.
pub const JOB_ID_RING_DEPTH: usize = 8;

/// Default rolling `extranonce_2` byte width requested in Open Mode.
pub const DESIRED_EN2_LEN: usize = 4;

/// Maximum buffered legacy coinbase prefix bytes (`nVersion + vin + prevout + cs + scriptSigHead`).
pub const MAX_COINBASE_PREFIX_LEN: usize = 160;

/// Maximum buffered legacy coinbase suffix bytes
/// (`templateGraffiti + minerGraffiti + scriptSigTail + nSeq + cs + vouts + nLockTime`).
pub const MAX_COINBASE_SUFFIX_LEN: usize = 1024;

/// Maximum Merkle branch hashes buffered per `MiningJob` (supports up to 65,536 txs).
pub const MAX_MERKLE_BRANCHES: usize = 16;

/// Validated `MiningJob` metadata + split coinbase materials ready to emit via
/// `LazyMerkle::Prepared` (or `LazyMerkle::Final` when `en2_len == 0`).
pub struct PreparedSlot {
    pub job_id: u32,
    pub version: u32,
    pub version_rolling_mask: u32,
    pub prev_hash: [u8; 32],
    pub ntime: u32,
    pub nbits: u32,
    pub height: u32,
    pub unallocated_sats: u64,
    pub en2_len: u8,
    pub miner_graffiti_len: u8,
    pub has_miner_vout: bool,
    pub total_vout_count: u16,
    pub coinbase_weight_need: u32,
    pub coinbase_prefix: Vec<u8, MAX_COINBASE_PREFIX_LEN>,
    pub coinbase_suffix: Vec<u8, MAX_COINBASE_SUFFIX_LEN>,
    pub branches: Vec<[u8; 32], MAX_MERKLE_BRANCHES>,
}

/// Dispatched job paired with the `target_id` and difficulty active when it was
/// handed to the hashboards (Section 2.3).
#[derive(Clone, Copy)]
pub struct StoredJob {
    pub job_id: u32,
    pub version: u32,
    pub version_rolling_mask: u32,
    pub unallocated_sats: u64,
    pub en2_len: u8,
    pub miner_graffiti_len: u8,
    pub has_miner_vout: bool,
    pub coinbase_weight_need: u32,
    pub target_id: u8,
    pub difficulty: u64,
}

/// Persistent session state across frames of one TCP connection.
pub struct SessionState {
    pub registered: bool,
    pub target: TargetState,
    pub session_extranonce: Vec<u8, MAX_SESSION_EXTRANONCE_LEN>,
    pub last_prev_hash: Option<[u8; 32]>,
    pub version_mask: Option<u32>,
    pub payout_script: Option<Vec<u8, MAX_SCRIPT_PUBKEY_LEN>>,
    pub warned_unused_payout: bool,
    pub current_job: Option<PreparedSlot>,
    pub jobs: JobIdRing<StoredJob, JOB_ID_RING_DEPTH>,
    pub in_flight: InFlightShares<MAX_IN_FLIGHT_SHARES, u64>,
}

impl SessionState {
    /// Initialise a fresh session state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            registered: false,
            target: TargetState::new(),
            session_extranonce: Vec::new(),
            last_prev_hash: None,
            version_mask: None,
            payout_script: None,
            warned_unused_payout: false,
            current_job: None,
            jobs: JobIdRing::new(),
            in_flight: InFlightShares::new(),
        }
    }

    /// Decode `address` and verify that its network matches `network_magic`.
    ///
    /// Returns `true` on success (storing the decoded `scriptPubKey`), or
    /// `false` if the address is malformed or belongs to a different chain.
    pub fn configure_payout(&mut self, address: &str, network_magic: u32) -> bool {
        if !address_matches_network_magic(address, network_magic) {
            return false;
        }
        let mut buf = [0u8; MAX_SCRIPT_PUBKEY_LEN];
        let Ok(len) = decode_script_pubkey(address, &mut buf) else {
            return false;
        };
        let Ok(script) = Vec::from_slice(&buf[..len]) else {
            return false;
        };
        self.payout_script = Some(script);
        true
    }

    /// Current session target difficulty in diff-1 units (0 if target is invalid).
    #[must_use]
    pub fn current_difficulty(&self) -> u64 {
        Target::from_le_array(*self.target.target())
            .difficulty()
            .unwrap_or(0)
    }

    /// Look up the [`StoredJob`] for `id`.
    #[must_use]
    pub fn lookup_job(&self, id: JobId) -> Option<&StoredJob> {
        self.jobs.lookup(id)
    }
}

/// Check whether a Bitcoin address prefix matches `network_magic`.
fn address_matches_network_magic(address: &str, magic: u32) -> bool {
    let trimmed = address.trim();
    let b = trimmed.as_bytes();
    if b.is_empty() {
        return false;
    }

    let is_regtest_bech32 = b.len() >= 5
        && b[0].eq_ignore_ascii_case(&b'b')
        && b[1].eq_ignore_ascii_case(&b'c')
        && b[2].eq_ignore_ascii_case(&b'r')
        && b[3].eq_ignore_ascii_case(&b't')
        && b[4] == b'1';
    let is_mainnet_bech32 = !is_regtest_bech32
        && b.len() >= 3
        && b[0].eq_ignore_ascii_case(&b'b')
        && b[1].eq_ignore_ascii_case(&b'c')
        && b[2] == b'1';
    let is_testnet_bech32 = b.len() >= 3
        && b[0].eq_ignore_ascii_case(&b't')
        && b[1].eq_ignore_ascii_case(&b'b')
        && b[2] == b'1';

    let is_mainnet_base58 = matches!(b[0], b'1' | b'3');
    let is_testnet_base58 = matches!(b[0], b'm' | b'n' | b'2');

    match magic {
        MAINNET_MAGIC => is_mainnet_bech32 || is_mainnet_base58,
        TESTNET4_MAGIC | TESTNET5_MAGIC | SIGNET_MAGIC => is_testnet_bech32 || is_testnet_base58,
        REGTEST_MAGIC => is_regtest_bech32 || is_testnet_base58,
        // Unknown / custom network magic: allow any decodable address.
        _ => true,
    }
}
