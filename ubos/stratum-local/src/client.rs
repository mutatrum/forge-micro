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

//! `StratumLocalClient` implementing [`mining_protocol::MiningClient`].

use embedded_io_async::{Read, Write};
use heapless::Vec;
use mining_protocol::{
    DriveEvent, Error, LazyMerkle, MiningClient, MiningClientVisitor, MiningJob, SessionRejection,
    SessionUpdate, Share, SubmitResult,
};
use stratum_local_proto::{
    FrameBuffer, FrameError, MAX_MINER_EXTRANONCE_LEN, MAX_TXOUT_LEN, MiningJob as WireMiningJob,
    RegisterRequest, RegisterResponse, RegisterStatus, SetTarget, ShareResponse, ShareStatus,
    StratumMessage, SubmitShare, build_txout, decode_payload, encode_frame, validate_job_additions,
    write_compact_size,
};
use ubos_logging::{info, trace, warn};

use crate::config::SlConfig;
use crate::state::{DESIRED_EN2_LEN, PreparedSlot, SessionState, StoredJob};

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;

/// Static receive buffer size (4 KiB, recommended embedded profile ceiling).
pub const WIRE_BUFFER_BYTES: usize = 4096;

/// Static transmit buffer size (512 bytes, covers `RegisterRequest` and `SubmitShare`).
pub const ENCODE_BUFFER_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlState {
    Active,
    Rejected(SessionRejection),
    DecodeError,
}

/// Stratum Local protocol adapter.
///
/// Owns the static RX/TX buffers and per-session state. Built fresh per
/// TCP connection by the outer reconnect loop.
pub struct StratumLocalClient<'cfg> {
    config: &'cfg SlConfig,
    wire_buffer: FrameBuffer<WIRE_BUFFER_BYTES>,
    session: SessionState,
    encode_buffer: [u8; ENCODE_BUFFER_BYTES],
    outbound_len: usize,
    outbound_offset: usize,
    state: SlState,
}

impl<'cfg> StratumLocalClient<'cfg> {
    /// Construct a new client for `config`.
    #[must_use]
    pub fn new(config: &'cfg SlConfig) -> Self {
        Self {
            config,
            wire_buffer: FrameBuffer::new(),
            session: SessionState::new(),
            encode_buffer: [0u8; ENCODE_BUFFER_BYTES],
            outbound_len: 0,
            outbound_offset: 0,
            state: SlState::Active,
        }
    }

    async fn flush_outbound<T: Write>(&mut self, transport: &mut T) -> Result<(), Error> {
        while self.outbound_offset < self.outbound_len {
            let written = transport
                .write(&self.encode_buffer[self.outbound_offset..self.outbound_len])
                .await
                .map_err(|_| Error::Transport)?;
            if written == 0 {
                return Err(Error::Transport);
            }
            self.outbound_offset += written;
        }
        transport.flush().await.map_err(|_| Error::Transport)?;
        self.outbound_len = 0;
        self.outbound_offset = 0;
        Ok(())
    }
}

impl MiningClient for StratumLocalClient<'_> {
    async fn connect<T>(&mut self, transport: &mut T) -> Result<(), Error>
    where
        T: Read + Write,
    {
        let req = StratumMessage::RegisterRequest(RegisterRequest {
            user_identity: self.config.user.as_str(),
            user_agent: self.config.user_agent.as_str(),
            nominal_hash_rate: self.config.nominal_hash_rate,
        });
        let len = encode_frame(&req, &mut self.encode_buffer).map_err(|_| Error::BufferTooSmall)?;
        self.outbound_len = len;
        self.outbound_offset = 0;
        self.flush_outbound(transport).await?;
        info!(
            "stratum-local: sent RegisterRequest user={} hashrate={}",
            self.config.user.as_str(),
            self.config.nominal_hash_rate,
        );
        Ok(())
    }

    fn submit(&mut self, share: &Share<'_>) -> Result<(), Error> {
        match self.state {
            SlState::Active => {}
            SlState::Rejected(cause) => return Err(Error::SessionRejected(cause)),
            SlState::DecodeError => return Err(Error::Decode),
        }
        if self.outbound_len > 0 {
            return Err(Error::Busy);
        }

        let stored = *self
            .session
            .lookup_job(share.id)
            .ok_or(Error::UnknownJobId)?;

        if share.extranonce_2.len() != usize::from(stored.en2_len) {
            return Err(Error::Adapter);
        }

        let mut miner_extranonce = Vec::<u8, MAX_MINER_EXTRANONCE_LEN>::new();
        if miner_extranonce
            .extend_from_slice(self.session.session_extranonce.as_slice())
            .is_err()
            || miner_extranonce
                .extend_from_slice(share.extranonce_2)
                .is_err()
        {
            return Err(Error::Adapter);
        }

        let Some(share_id) = self
            .session
            .in_flight
            .allocate(stored.job_id, stored.difficulty)
        else {
            return Err(Error::Busy);
        };

        let graffiti = self
            .config
            .graffiti
            .as_deref()
            .map_or(&[][..], str::as_bytes);
        let miner_graffiti =
            &graffiti[..usize::from(stored.miner_graffiti_len).min(graffiti.len())];

        let mut miner_vout_buf = [0u8; MAX_TXOUT_LEN];
        let (miner_vout_count, miner_vout_len) = if stored.has_miner_vout {
            let Some(spk) = self.session.payout_script.as_deref() else {
                let _ = self.session.in_flight.take(stored.job_id, share_id);
                return Err(Error::Adapter);
            };
            let Some(len) = build_txout(stored.unallocated_sats, spk, &mut miner_vout_buf) else {
                let _ = self.session.in_flight.take(stored.job_id, share_id);
                return Err(Error::Adapter);
            };
            (1u16, len)
        } else {
            (0u16, 0usize)
        };

        let full_version = stored.version | (share.version_bits & stored.version_rolling_mask);
        let wire_share = SubmitShare {
            share_id,
            target_id: stored.target_id,
            job_id: stored.job_id,
            nonce: share.nonce,
            ntime: share.ntime,
            version: full_version,
            miner_extranonce: miner_extranonce.as_slice(),
            miner_graffiti,
            miner_vout_count,
            miner_vouts: &miner_vout_buf[..miner_vout_len],
            coinbase_weight_need: stored.coinbase_weight_need,
        };

        let Ok(len) = encode_frame(
            &StratumMessage::SubmitShare(wire_share),
            &mut self.encode_buffer,
        ) else {
            let _ = self.session.in_flight.take(stored.job_id, share_id);
            return Err(Error::BufferTooSmall);
        };

        self.outbound_len = len;
        self.outbound_offset = 0;
        info!(
            "stratum-local: queued SubmitShare share_id={} target_id={} job_id={} nonce={:#010x} ntime={:#010x} version={:#010x}",
            share_id, stored.target_id, stored.job_id, share.nonce, share.ntime, full_version,
        );
        Ok(())
    }

    fn user(&self) -> &str {
        self.config.user.as_str()
    }

    async fn drive<T>(&mut self, transport: &mut T) -> Result<DriveEvent, Error>
    where
        T: Read + Write,
    {
        match self.state {
            SlState::Active => {}
            SlState::Rejected(cause) => return Err(Error::SessionRejected(cause)),
            SlState::DecodeError => return Err(Error::Decode),
        }
        if self.wire_buffer.is_ready() {
            return Ok(DriveEvent::FrameReceived);
        }
        if self.outbound_len > 0 {
            self.flush_outbound(transport).await?;
            return Ok(DriveEvent::OutboundFlushed);
        }

        match self.wire_buffer.read_frame(transport).await {
            Ok(()) => Ok(DriveEvent::FrameReceived),
            Err(FrameError::Transport) => Err(Error::Transport),
            Err(_) => Err(Error::Decode),
        }
    }

    fn accept<V: MiningClientVisitor>(&mut self, visitor: &mut V) {
        if let Some(frame) = self.wire_buffer.frame() {
            match decode_payload(frame) {
                Ok(StratumMessage::RegisterResponse(resp)) => {
                    dispatch_register_response(
                        self.config,
                        &mut self.session,
                        &mut self.state,
                        resp,
                        visitor,
                    );
                }
                Ok(StratumMessage::SetTarget(msg)) => {
                    dispatch_set_target(self.config, &mut self.session, &msg, visitor);
                }
                Ok(StratumMessage::MiningJob(job)) => {
                    dispatch_mining_job(self.config, &mut self.session, &job, visitor);
                }
                Ok(StratumMessage::ShareResponse(resp)) => {
                    dispatch_share_response(&mut self.session, resp, visitor);
                }
                Ok(StratumMessage::Unknown(disc)) => {
                    trace!("stratum-local: ignoring unknown discriminant {}", disc);
                }
                Ok(StratumMessage::RegisterRequest(_) | StratumMessage::SubmitShare(_))
                | Err(_) => {
                    warn!(
                        "stratum-local: invalid or undecodable inbound frame (len={})",
                        frame.len()
                    );
                    self.state = SlState::DecodeError;
                }
            }
        }
        self.wire_buffer.consume();
    }
}

fn dispatch_register_response<V: MiningClientVisitor>(
    config: &SlConfig,
    session: &mut SessionState,
    state: &mut SlState,
    resp: RegisterResponse<'_>,
    visitor: &mut V,
) {
    if resp.status != RegisterStatus::Accepted {
        warn!(
            "stratum-local: registration refused status={:?} reason={}",
            resp.status, resp.reject_reason,
        );
        *state = SlState::Rejected(SessionRejection::RegisterRefused);
        return;
    }

    if let Some(expected) = config.expected_network_magic
        && resp.network_magic != expected
    {
        warn!(
            "stratum-local: networkMagic mismatch got={:#010x} expected={:#010x}",
            resp.network_magic, expected,
        );
        *state = SlState::Rejected(SessionRejection::RegisterRefused);
        return;
    }

    if let Some(addr) = config.payout_address.as_deref()
        && !session.configure_payout(addr, resp.network_magic)
    {
        warn!(
            "stratum-local: payout address invalid or does not match networkMagic={:#010x}",
            resp.network_magic,
        );
        *state = SlState::Rejected(SessionRejection::RegisterRefused);
        return;
    }

    session.session_extranonce.clear();
    if session
        .session_extranonce
        .extend_from_slice(resp.session_extranonce)
        .is_err()
    {
        *state = SlState::Rejected(SessionRejection::ExtranonceTooLarge);
        return;
    }
    session.registered = true;

    info!(
        "stratum-local: registered server={} agent={} magic={:#010x} en_len={}",
        resp.server_identity,
        resp.server_agent,
        resp.network_magic,
        session.session_extranonce.len(),
    );

    visitor.visit_session_update(SessionUpdate::SetExtranonce {
        prefix: session.session_extranonce.as_slice(),
        en2_size: DESIRED_EN2_LEN as u8,
    });
}

fn dispatch_set_target<V: MiningClientVisitor>(
    config: &SlConfig,
    session: &mut SessionState,
    msg: &SetTarget<'_>,
    visitor: &mut V,
) {
    session.target.apply(msg);
    visitor.visit_session_update(SessionUpdate::SetTarget(session.target.target()));

    if session.registered
        && session.target.ready_for_jobs(config.nominal_hash_rate)
        && session.current_job.is_some()
    {
        emit_current_job(session, visitor);
    }
}

fn dispatch_mining_job<V: MiningClientVisitor>(
    config: &SlConfig,
    session: &mut SessionState,
    job: &WireMiningJob<'_>,
    visitor: &mut V,
) {
    if !session.registered {
        warn!("stratum-local: dropping MiningJob before registration");
        return;
    }

    let Some(prepared) = build_prepared_slot(config, session, job) else {
        return;
    };
    let wire_job_id = prepared.job_id;
    session.current_job = Some(prepared);

    if !session.target.ready_for_jobs(config.nominal_hash_rate) {
        trace!(
            "stratum-local: deferring MiningJob job_id={} until SetTarget arrives",
            wire_job_id,
        );
        return;
    }

    emit_current_job(session, visitor);
}

fn build_prepared_slot(
    config: &SlConfig,
    session: &mut SessionState,
    job: &WireMiningJob<'_>,
) -> Option<PreparedSlot> {
    let graffiti = config.graffiti.as_deref().map_or(&[][..], str::as_bytes);
    let mut miner_vout_buf = [0u8; MAX_TXOUT_LEN];
    let (miner_vout_count, miner_vout_len) = if job.unallocated_sats > 0 {
        let Some(spk) = session.payout_script.as_deref() else {
            warn!(
                "stratum-local: dropping MiningJob job_id={} (unallocated_sats > 0 without payout address)",
                job.job_id,
            );
            return None;
        };
        let Some(len) = build_txout(job.unallocated_sats, spk, &mut miner_vout_buf) else {
            warn!(
                "stratum-local: dropping MiningJob job_id={} (payout TxOut build failed)",
                job.job_id,
            );
            return None;
        };
        (1u16, len)
    } else {
        if session.payout_script.is_some() && !session.warned_unused_payout {
            session.warned_unused_payout = true;
            warn!(
                "stratum-local: payout address configured, but server manages coinbase (unallocated_sats == 0); ignoring payout address",
            );
        }
        (0u16, 0usize)
    };
    let miner_vouts = &miner_vout_buf[..miner_vout_len];

    let validated = match validate_job_additions(
        job,
        session.session_extranonce.as_slice(),
        DESIRED_EN2_LEN,
        miner_vouts,
        miner_vout_count,
        graffiti,
    ) {
        Ok(v) => v,
        Err(err) => {
            warn!(
                "stratum-local: dropping MiningJob job_id={} err={:?}",
                job.job_id, err,
            );
            return None;
        }
    };

    let Ok(prev_hash) = <[u8; 32]>::try_from(job.prev_hash) else {
        warn!(
            "stratum-local: dropping MiningJob job_id={} (bad prev_hash len)",
            job.job_id,
        );
        return None;
    };

    let mut coinbase_prefix = Vec::new();
    let mut cs_buf = [0u8; 9];
    let cs_ss = write_compact_size(u64::from(validated.script_sig_len), &mut cs_buf);
    let mut ok = coinbase_prefix
        .extend_from_slice(&job.coinbase_version.to_le_bytes())
        .is_ok()
        && coinbase_prefix.push(0x01).is_ok()
        && coinbase_prefix.extend_from_slice(&[0u8; 32]).is_ok()
        && coinbase_prefix
            .extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes())
            .is_ok()
        && coinbase_prefix.extend_from_slice(&cs_buf[..cs_ss]).is_ok()
        && coinbase_prefix
            .extend_from_slice(job.script_sig_head)
            .is_ok();

    let miner_graffiti = &graffiti[..usize::from(validated.miner_graffiti_len).min(graffiti.len())];
    let cs_vout = write_compact_size(u64::from(validated.total_vout_count), &mut cs_buf);
    let mut coinbase_suffix = Vec::new();
    ok = ok
        && coinbase_suffix
            .extend_from_slice(job.template_graffiti)
            .is_ok()
        && coinbase_suffix.extend_from_slice(miner_graffiti).is_ok()
        && coinbase_suffix
            .extend_from_slice(job.script_sig_tail)
            .is_ok()
        && coinbase_suffix
            .extend_from_slice(&job.coinbase_sequence.to_le_bytes())
            .is_ok()
        && coinbase_suffix
            .extend_from_slice(&cs_buf[..cs_vout])
            .is_ok()
        && coinbase_suffix.extend_from_slice(miner_vouts).is_ok()
        && coinbase_suffix
            .extend_from_slice(job.template_vouts)
            .is_ok()
        && coinbase_suffix
            .extend_from_slice(&job.coinbase_lock_time.to_le_bytes())
            .is_ok();

    let mut branches = Vec::new();
    if !job.merkle_path.len().is_multiple_of(32) {
        ok = false;
    } else {
        for chunk in job.merkle_path.chunks_exact(32) {
            let Ok(hash) = <[u8; 32]>::try_from(chunk) else {
                ok = false;
                break;
            };
            if branches.push(hash).is_err() {
                ok = false;
                break;
            }
        }
    }

    if !ok {
        warn!(
            "stratum-local: dropping MiningJob job_id={} (exceeds static coinbase/merkle buffer)",
            job.job_id,
        );
        return None;
    }

    Some(PreparedSlot {
        job_id: job.job_id,
        version: job.version,
        version_rolling_mask: job.version_rolling_mask,
        prev_hash,
        ntime: job.ntime,
        nbits: job.nbits,
        height: job.height,
        unallocated_sats: job.unallocated_sats,
        en2_len: validated.en2_len,
        miner_graffiti_len: validated.miner_graffiti_len,
        has_miner_vout: miner_vout_count > 0,
        total_vout_count: validated.total_vout_count,
        coinbase_weight_need: validated.coinbase_weight_need,
        coinbase_prefix,
        coinbase_suffix,
        branches,
    })
}

fn emit_current_job<V: MiningClientVisitor>(session: &mut SessionState, visitor: &mut V) {
    let target_id = session.target.target_id();
    let difficulty = session.current_difficulty();
    let Some(prepared) = session.current_job.as_ref() else {
        return;
    };

    if session.version_mask != Some(prepared.version_rolling_mask) {
        session.version_mask = Some(prepared.version_rolling_mask);
        visitor.visit_session_update(SessionUpdate::SetVersionMask(prepared.version_rolling_mask));
    }

    let clean_jobs = session.last_prev_hash != Some(prepared.prev_hash);
    session.last_prev_hash = Some(prepared.prev_hash);

    let prev_hash = prepared.prev_hash;
    let job_id = session.jobs.insert(StoredJob {
        job_id: prepared.job_id,
        version: prepared.version,
        version_rolling_mask: prepared.version_rolling_mask,
        unallocated_sats: prepared.unallocated_sats,
        en2_len: prepared.en2_len,
        miner_graffiti_len: prepared.miner_graffiti_len,
        has_miner_vout: prepared.has_miner_vout,
        coinbase_weight_need: prepared.coinbase_weight_need,
        target_id,
        difficulty,
    });

    info!(
        "stratum-local: MiningJob id={} wire_id={} target_id={} en2={} clean={} height={} vouts={}",
        job_id.0,
        prepared.job_id,
        target_id,
        prepared.en2_len,
        clean_jobs,
        prepared.height,
        prepared.total_vout_count,
    );

    let lazy = LazyMerkle::Prepared {
        extranonce_prefix: session.session_extranonce.as_slice(),
        coinbase_prefix: prepared.coinbase_prefix.as_slice(),
        coinbase_suffix: prepared.coinbase_suffix.as_slice(),
        branches: prepared.branches.as_slice(),
    };
    let final_root;
    let merkle = if prepared.en2_len == 0 {
        final_root = lazy.compute(&[]);
        LazyMerkle::Final(&final_root)
    } else {
        lazy
    };

    visitor.visit_new_job(MiningJob {
        id: job_id,
        prev_hash: &prev_hash,
        target: session.target.target(),
        version: prepared.version,
        nbits: prepared.nbits,
        ntime: prepared.ntime,
        clean_jobs,
        extranonce_2_size: prepared.en2_len,
        merkle,
    });
}

fn dispatch_share_response<V: MiningClientVisitor>(
    session: &mut SessionState,
    resp: ShareResponse<'_>,
    visitor: &mut V,
) {
    let work = session
        .in_flight
        .take(resp.job_id, resp.share_id)
        .unwrap_or_else(|| session.current_difficulty());

    match resp.status {
        ShareStatus::Accepted => {
            if resp.block_found {
                info!(
                    "stratum-local: BLOCK FOUND share_id={} job_id={}",
                    resp.share_id, resp.job_id,
                );
            } else {
                info!(
                    "stratum-local: share accepted share_id={} job_id={} work={}",
                    resp.share_id, resp.job_id, work,
                );
            }
            visitor.visit_submit_result(SubmitResult::Accepted { count: 1, work });
        }
        ShareStatus::Stale | ShareStatus::Rejected => {
            let error_message = if resp.reason.is_empty() {
                match resp.status {
                    ShareStatus::Stale => Some("stale"),
                    ShareStatus::Rejected => Some("rejected"),
                    ShareStatus::Accepted => None,
                }
            } else {
                Some(resp.reason)
            };
            warn!(
                "stratum-local: share {:?} share_id={} job_id={} reason={:?}",
                resp.status, resp.share_id, resp.job_id, error_message,
            );
            visitor.visit_submit_result(SubmitResult::Rejected {
                error_code: None,
                error_message,
                work,
            });
        }
    }
}
