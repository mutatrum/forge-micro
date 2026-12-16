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

//! Static configuration for a Stratum Local session.

use heapless::String;
pub use stratum_local_proto::{
    DEFAULT_PORT, MAINNET_MAGIC, MAX_USER_AGENT_LEN, MAX_USER_IDENTITY_LEN, REGTEST_MAGIC,
    SIGNET_MAGIC, TESTNET4_MAGIC, TESTNET5_MAGIC,
};

/// Default software banner sent in `RegisterRequest.userAgent`.
pub const DEFAULT_USER_AGENT: &str = "ubos-stratum-local/0.1.0";

/// Maximum byte length of a configured Bitcoin payout address.
pub const MAX_PAYOUT_ADDRESS_LEN: usize = 128;

/// Maximum byte length of configured vanity graffiti.
pub const MAX_GRAFFITI_LEN: usize = 64;

/// Reason [`SlConfig::new`] or a builder setter rejected an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SlConfigError {
    /// `user_identity` exceeded [`MAX_USER_IDENTITY_LEN`].
    UserTooLong,
    /// `user_agent` exceeded [`MAX_USER_AGENT_LEN`].
    UserAgentTooLong,
    /// `payout_address` exceeded [`MAX_PAYOUT_ADDRESS_LEN`].
    PayoutAddressTooLong,
    /// `graffiti` exceeded [`MAX_GRAFFITI_LEN`].
    GraffitiTooLong,
}

/// Configuration for [`crate::StratumLocalClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlConfig {
    /// Worker or account identifier (`RegisterRequest.userIdentity`).
    pub user: String<MAX_USER_IDENTITY_LEN>,
    /// Client software banner (`RegisterRequest.userAgent`).
    pub user_agent: String<MAX_USER_AGENT_LEN>,
    /// Declared physical hashrate in H/s (`0` for unspecified/intermediary).
    pub nominal_hash_rate: u64,
    /// Optional Bitcoin payout address used when `MiningJob.unallocatedSats > 0`.
    pub payout_address: Option<String<MAX_PAYOUT_ADDRESS_LEN>>,
    /// Optional vanity graffiti appended in Open Mode within `graffitiBudget`.
    pub graffiti: Option<String<MAX_GRAFFITI_LEN>>,
    /// Optional expected `RegisterResponse.networkMagic`; `None` accepts any chain.
    pub expected_network_magic: Option<u32>,
}

impl SlConfig {
    /// Create a configuration with `user`, optional `payout_address`, and
    /// optional `graffiti`.
    ///
    /// # Errors
    ///
    /// Returns [`SlConfigError`] if any string exceeds its protocol capacity.
    pub fn new(
        user: &str,
        payout_address: Option<&str>,
        graffiti: Option<&str>,
    ) -> Result<Self, SlConfigError> {
        let user = String::try_from(user).map_err(|()| SlConfigError::UserTooLong)?;
        let user_agent =
            String::try_from(DEFAULT_USER_AGENT).map_err(|()| SlConfigError::UserAgentTooLong)?;
        let payout_address = match payout_address {
            Some(addr) if !addr.is_empty() => {
                Some(String::try_from(addr).map_err(|()| SlConfigError::PayoutAddressTooLong)?)
            }
            _ => None,
        };
        let graffiti = match graffiti {
            Some(text) if !text.is_empty() => {
                Some(String::try_from(text).map_err(|()| SlConfigError::GraffitiTooLong)?)
            }
            _ => None,
        };
        Ok(Self {
            user,
            user_agent,
            nominal_hash_rate: 0,
            payout_address,
            graffiti,
            expected_network_magic: None,
        })
    }

    /// Set the client software banner (`RegisterRequest.userAgent`).
    ///
    /// # Errors
    ///
    /// Returns [`SlConfigError::UserAgentTooLong`] if `agent` exceeds
    /// [`MAX_USER_AGENT_LEN`].
    pub fn with_user_agent(mut self, agent: &str) -> Result<Self, SlConfigError> {
        self.user_agent = String::try_from(agent).map_err(|()| SlConfigError::UserAgentTooLong)?;
        Ok(self)
    }

    /// Set the declared device hashrate in H/s.
    #[must_use]
    pub const fn with_nominal_hash_rate(mut self, hashrate_hps: u64) -> Self {
        self.nominal_hash_rate = hashrate_hps;
        self
    }

    /// Require `RegisterResponse.networkMagic` to match `magic`.
    #[must_use]
    pub const fn with_expected_network_magic(mut self, magic: u32) -> Self {
        self.expected_network_magic = Some(magic);
        self
    }
}
