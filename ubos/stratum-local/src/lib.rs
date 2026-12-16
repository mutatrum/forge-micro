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

//! `no_std`, zero-allocation Stratum Local client adapter.
//!
//! Implements [`mining_protocol::MiningClient`] for Direct Framed TCP
//! (`stratum-local://`, default port `3332`) over single-segment
//! unpacked Cap'n Proto frames using the standalone `stratum-local`
//! protocol library.

#![no_std]

mod client;
mod config;
mod state;

pub use crate::client::{ENCODE_BUFFER_BYTES, StratumLocalClient, WIRE_BUFFER_BYTES};
pub use crate::config::{
    DEFAULT_PORT, DEFAULT_USER_AGENT, MAINNET_MAGIC, MAX_GRAFFITI_LEN, MAX_PAYOUT_ADDRESS_LEN,
    MAX_USER_AGENT_LEN, MAX_USER_IDENTITY_LEN, REGTEST_MAGIC, SIGNET_MAGIC, SlConfig,
    SlConfigError, TESTNET4_MAGIC, TESTNET5_MAGIC,
};
