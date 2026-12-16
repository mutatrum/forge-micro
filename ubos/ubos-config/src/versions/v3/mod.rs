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

//! Version 3 of the config schema, which adds `ProtocolKind::StratumLocal`.
//!
//! Only the pool domain changed; every other domain is re-exported from
//! version 2.

mod pool;

pub use super::v2::{
    ApiConfig, CoolingConfig, DNS_SERVERS, FanMode, FrequencyVoltageTarget, HOSTNAME_MAX,
    MinerConfig, NetworkConfig, NetworkMode, PidConfig, PidTarget, PowerTarget, Source, Statistic,
    TemperatureDescriptor, ThermalConfig, Tuning,
};
pub use pool::{
    GRAFFITI_CAPACITY, MAX_POOLS, NAME_CAPACITY, PAYOUT_ADDRESS_CAPACITY, PoolEntry, ProtocolKind,
};

use super::{Step, Versioned, schema_hash, v2};

#[derive(
    Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, postcard_schema::Schema,
)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config {
    /// Tried in order.
    pub pool: heapless::Vec<PoolEntry, MAX_POOLS>,
    pub thermal: ThermalConfig,
    pub cooling: CoolingConfig,
    pub miner: MinerConfig,
    pub api: ApiConfig,
    pub network: NetworkConfig,
}

impl Versioned for Config {
    // Pin this to a byte literal once verified under `nix flake check`
    // before merging to master (see `versions/mod.rs`).
    const HASH: [u8; 8] = schema_hash::<Config>();
}

const _: () = assert!(
    u64::from_ne_bytes(schema_hash::<Config>()) == u64::from_ne_bytes(<Config as Versioned>::HASH),
    "The config schema is not the schema of version 3. Do the steps for a schema change in ubos/ubos-config/src/versions/mod.rs."
);

impl Step for v2::Config {
    type Next = Config;

    fn up(self) -> Config {
        let v2::Config {
            pool,
            thermal,
            cooling,
            miner,
            api,
            network,
        } = self;
        let mut upgraded = heapless::Vec::new();
        for entry in pool {
            let v2::PoolEntry {
                host,
                port,
                user,
                protocol,
                weight,
            } = entry;
            let protocol = match protocol {
                v2::ProtocolKind::Sv1 { password } => ProtocolKind::Sv1 { password },
                v2::ProtocolKind::Sv2 { pool_pubkey } => ProtocolKind::Sv2 { pool_pubkey },
            };
            let _ = upgraded.push(PoolEntry {
                host,
                port,
                user,
                protocol,
                weight,
            });
        }
        Config {
            pool: upgraded,
            thermal,
            cooling,
            miner,
            api,
            network,
        }
    }

    fn down(next: &Config) -> Self {
        let Config {
            pool,
            thermal,
            cooling,
            miner,
            api,
            network,
        } = next.clone();
        let mut downgraded = heapless::Vec::new();
        for entry in pool {
            let PoolEntry {
                host,
                port,
                user,
                protocol,
                weight,
            } = entry;
            let protocol = match protocol {
                ProtocolKind::Sv1 { password } => v2::ProtocolKind::Sv1 { password },
                ProtocolKind::Sv2 { pool_pubkey } => v2::ProtocolKind::Sv2 { pool_pubkey },
                // Version 2 has no Stratum Local variant; fall back to Sv1
                // without a password on downgrade.
                ProtocolKind::StratumLocal { .. } => v2::ProtocolKind::Sv1 { password: None },
            };
            let _ = downgraded.push(v2::PoolEntry {
                host,
                port,
                user,
                protocol,
                weight,
            });
        }
        Self {
            pool: downgraded,
            thermal,
            cooling,
            miner,
            api,
            network,
        }
    }
}
