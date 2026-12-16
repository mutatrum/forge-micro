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

//! Async `MiningClient` session tests for [`crate::StratumLocalClient`].
//!
//! Wire codec, coinbase/Merkle, prefix slicing, address decoding, and role
//! helpers are tested directly in the `stratum-local-proto` crate.

extern crate std;

use std::vec::Vec as StdVec;

use embedded_io_adapters::tokio_1::FromTokio;
use mining_protocol::{
    DriveEvent, Error, JobId, MiningClient, MiningClientVisitor, MiningJob, SessionRejection,
    SessionUpdate, Share, SubmitResult,
};
use stratum_local_proto::{MAX_FRAME_SIZE, StratumMessage, decode_payload, parse_frame_len};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{MAINNET_MAGIC, REGTEST_MAGIC, SlConfig, StratumLocalClient};

fn hex_decode(hex: &str) -> StdVec<u8> {
    let clean: StdVec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    assert!(clean.len().is_multiple_of(2), "odd hex length");
    clean
        .chunks_exact(2)
        .map(|pair| {
            let s = core::str::from_utf8(pair).expect("ASCII hex");
            u8::from_str_radix(s, 16).expect("valid hex byte")
        })
        .collect()
}

async fn read_self_framed<R: tokio::io::AsyncRead + Unpin>(reader: &mut R) -> StdVec<u8> {
    let mut hdr = [0u8; 8];
    reader.read_exact(&mut hdr).await.expect("read Word 0");
    let total_len = parse_frame_len(&hdr, MAX_FRAME_SIZE).expect("valid Word 0");
    let mut frame = std::vec![0u8; total_len];
    frame[..8].copy_from_slice(&hdr);
    if total_len > 8 {
        reader
            .read_exact(&mut frame[8..])
            .await
            .expect("read frame body");
    }
    frame
}

const TV2_REGISTER_RESPONSE: &str = "\
000000000b0000000000000001000100010000000000000000000000\
0100040000000000f9beb4d90d0000003a0000000d000000320000000d000000\
220000000000000000000000706f6f6c30310000726561647900000001020304\
00000000";

const TV3_MINING_JOB: &str = "\
00000000240000000000000001000100020000000000000000000000\
0800060065000000e0ffff1f02000000ffffffff000000000100040000000020\
00f15365978a051740d10c00a04f9b1500000000a04f9b1500000000401f0000\
20000000150000003a000000000000000000000000000000000000000d000000\
7a01000021000000020200003d000000020100000320a107534cff0000000000\
00000000266a24aa21a9ed000000000000000000000000000000000000000000\
000000000000000000000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\
aaaaaaaaaaaaaaaaaaaaaaaabbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\
bbbbbbbbbbbbbbbbbbbbbbbbab948491071265ad552351d0ad625745668da54b\
017201000000000000000000";

const TV6_SHARE_RESPONSE: &str = "\
00000000050000000000000001000100040000000000000000000000\
0100010054000000650000000000000000000000";

const TV7_SET_TARGET: &str = "\
0000000009000000000000000100010005000000000000000000000001000100\
0100000000000000010000000201000000000000000000000000000000000000\
00000000000000000000000000000100";

#[derive(Default)]
struct RecordingVisitor {
    jobs: StdVec<(JobId, bool, [u8; 32], u32)>,
    accepted: u32,
    rejected: u32,
    target_updates: u32,
    version_mask: u32,
    extranonce_prefix: StdVec<u8>,
}

impl MiningClientVisitor for RecordingVisitor {
    fn visit_new_job(&mut self, job: MiningJob<'_>) {
        let en2 = [0u8; 4];
        let root = job
            .merkle
            .compute(&en2[..usize::from(job.extranonce_2_size)]);
        self.jobs.push((job.id, job.clean_jobs, root, job.version));
    }

    fn visit_submit_result(&mut self, result: SubmitResult<'_>) {
        match result {
            SubmitResult::Accepted { count, .. } => self.accepted += count,
            SubmitResult::Rejected { .. } => self.rejected += 1,
        }
    }

    fn visit_session_update(&mut self, update: SessionUpdate<'_>) {
        match update {
            SessionUpdate::SetTarget(_) => self.target_updates += 1,
            SessionUpdate::SetVersionMask(mask) => self.version_mask = mask,
            SessionUpdate::SetExtranonce { prefix, .. } => {
                self.extranonce_prefix = prefix.to_vec();
            }
            SessionUpdate::Reconnect { .. } => {}
        }
    }
}

#[tokio::test]
async fn full_session_handshake_job_and_submit() {
    let config = SlConfig::new(
        "worker01",
        Some("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"),
        Some("forge"),
    )
    .expect("valid config")
    .with_nominal_hash_rate(500_000_000_000)
    .with_expected_network_magic(MAINNET_MAGIC);

    let mut client = StratumLocalClient::new(&config);
    let (client_io, mut server_io) = tokio::io::duplex(4096);
    let mut transport = FromTokio::new(client_io);
    let mut visitor = RecordingVisitor::default();

    // 1. connect sends RegisterRequest.
    client.connect(&mut transport).await.expect("connect ok");
    let req_frame = read_self_framed(&mut server_io).await;
    let StratumMessage::RegisterRequest(req) =
        decode_payload(&req_frame).expect("valid RegisterRequest")
    else {
        panic!("expected RegisterRequest");
    };
    assert_eq!(req.user_identity, "worker01");
    assert_eq!(req.nominal_hash_rate, 500_000_000_000);

    // 2. Server replies with RegisterResponse, SetTarget, and MiningJob.
    server_io
        .write_all(&hex_decode(TV2_REGISTER_RESPONSE))
        .await
        .expect("write TV2");
    server_io
        .write_all(&hex_decode(TV7_SET_TARGET))
        .await
        .expect("write TV7");
    server_io
        .write_all(&hex_decode(TV3_MINING_JOB))
        .await
        .expect("write TV3");

    for _ in 0..3 {
        let ev = client.drive(&mut transport).await.expect("drive ok");
        assert_eq!(ev, DriveEvent::FrameReceived);
        client.accept(&mut visitor);
    }

    assert_eq!(visitor.extranonce_prefix, &[0x01, 0x02, 0x03, 0x04]);
    assert_eq!(visitor.target_updates, 1);
    assert_eq!(visitor.version_mask, 0x1FFF_FFE0);
    assert_eq!(visitor.jobs.len(), 1);
    assert!(visitor.jobs[0].1, "first job must set clean_jobs");

    // 3. Submit a share with a 4-byte rolled extranonce_2 and flush it.
    let share = Share {
        id: visitor.jobs[0].0,
        nonce: 0xDEAD_BEEF,
        ntime: 1_700_000_010,
        version_bits: 0x0000_2000,
        extranonce_2: &[0xAA, 0xBB, 0xCC, 0xDD],
    };
    client.submit(&share).expect("submit queued");
    let ev = client.drive(&mut transport).await.expect("flush ok");
    assert_eq!(ev, DriveEvent::OutboundFlushed);

    let sub_frame = read_self_framed(&mut server_io).await;
    let StratumMessage::SubmitShare(sub) = decode_payload(&sub_frame).expect("valid SubmitShare")
    else {
        panic!("expected SubmitShare");
    };
    assert_eq!(sub.job_id, 101);
    assert_eq!(sub.target_id, 1);
    assert_eq!(sub.nonce, 0xDEAD_BEEF);
    assert_eq!(
        sub.miner_extranonce,
        &[0x01, 0x02, 0x03, 0x04, 0xAA, 0xBB, 0xCC, 0xDD]
    );
    assert_eq!(sub.miner_graffiti, b"forge");
    assert_eq!(sub.miner_vout_count, 1);

    // 4. Server sends ShareResponse (TV6: accepted).
    server_io
        .write_all(&hex_decode(TV6_SHARE_RESPONSE))
        .await
        .expect("write TV6");
    let ev = client.drive(&mut transport).await.expect("drive ok");
    assert_eq!(ev, DriveEvent::FrameReceived);
    client.accept(&mut visitor);
    assert_eq!(visitor.accepted, 1);
    assert_eq!(visitor.rejected, 0);
}

#[tokio::test]
async fn rejects_mismatched_network_magic() {
    let config = SlConfig::new("worker01", None, None)
        .expect("valid config")
        .with_expected_network_magic(REGTEST_MAGIC);

    let mut client = StratumLocalClient::new(&config);
    let (client_io, mut server_io) = tokio::io::duplex(4096);
    let mut transport = FromTokio::new(client_io);
    let mut visitor = RecordingVisitor::default();

    server_io
        .write_all(&hex_decode(TV2_REGISTER_RESPONSE))
        .await
        .expect("write TV2");

    let ev = client.drive(&mut transport).await.expect("drive ok");
    assert_eq!(ev, DriveEvent::FrameReceived);
    client.accept(&mut visitor);

    let err = client
        .drive(&mut transport)
        .await
        .expect_err("magic mismatch must reject session");
    assert_eq!(
        err,
        Error::SessionRejected(SessionRejection::RegisterRefused)
    );
}

#[tokio::test]
async fn defers_mining_job_until_set_target_arrives() {
    let config = SlConfig::new(
        "worker01",
        Some("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"),
        None,
    )
    .expect("valid config")
    .with_nominal_hash_rate(500_000_000_000);

    let mut client = StratumLocalClient::new(&config);
    let (client_io, mut server_io) = tokio::io::duplex(4096);
    let mut transport = FromTokio::new(client_io);
    let mut visitor = RecordingVisitor::default();

    // Send RegisterResponse, then MiningJob BEFORE SetTarget.
    server_io
        .write_all(&hex_decode(TV2_REGISTER_RESPONSE))
        .await
        .expect("write TV2");
    server_io
        .write_all(&hex_decode(TV3_MINING_JOB))
        .await
        .expect("write TV3");

    for _ in 0..2 {
        let ev = client.drive(&mut transport).await.expect("drive ok");
        assert_eq!(ev, DriveEvent::FrameReceived);
        client.accept(&mut visitor);
    }
    assert!(
        visitor.jobs.is_empty(),
        "job must be deferred until SetTarget arrives"
    );

    // Now send SetTarget; the deferred job must be emitted immediately.
    server_io
        .write_all(&hex_decode(TV7_SET_TARGET))
        .await
        .expect("write TV7");
    let ev = client.drive(&mut transport).await.expect("drive ok");
    assert_eq!(ev, DriveEvent::FrameReceived);
    client.accept(&mut visitor);

    assert_eq!(visitor.target_updates, 1);
    assert_eq!(visitor.jobs.len(), 1);
}

#[tokio::test]
async fn in_flight_share_keeps_original_target_id_after_retarget() {
    let config = SlConfig::new(
        "worker01",
        Some("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"),
        None,
    )
    .expect("valid config")
    .with_nominal_hash_rate(500_000_000_000);

    let mut client = StratumLocalClient::new(&config);
    let (client_io, mut server_io) = tokio::io::duplex(4096);
    let mut transport = FromTokio::new(client_io);
    let mut visitor = RecordingVisitor::default();

    server_io
        .write_all(&hex_decode(TV2_REGISTER_RESPONSE))
        .await
        .expect("write TV2");
    server_io
        .write_all(&hex_decode(TV7_SET_TARGET))
        .await
        .expect("write TV7 (target_id=1)");
    server_io
        .write_all(&hex_decode(TV3_MINING_JOB))
        .await
        .expect("write TV3");

    for _ in 0..3 {
        let ev = client.drive(&mut transport).await.expect("drive ok");
        assert_eq!(ev, DriveEvent::FrameReceived);
        client.accept(&mut visitor);
    }
    assert_eq!(visitor.jobs.len(), 1);
    let job_id = visitor.jobs[0].0;

    // Retarget to target_id = 2 before the ASIC submits its in-flight share.
    let mut retarget_buf = [0u8; 128];
    let retarget_len = stratum_local_proto::encode_frame(
        &StratumMessage::SetTarget(stratum_local_proto::SetTarget {
            target_id: 2,
            target: &[0xFF; 32],
        }),
        &mut retarget_buf,
    )
    .expect("encode SetTarget");
    server_io
        .write_all(&retarget_buf[..retarget_len])
        .await
        .expect("write retarget");
    let ev = client.drive(&mut transport).await.expect("drive ok");
    assert_eq!(ev, DriveEvent::FrameReceived);
    client.accept(&mut visitor);
    assert_eq!(visitor.target_updates, 2);
    assert_eq!(
        visitor.jobs.len(),
        2,
        "mid-job SetTarget must re-emit the active job under a new internal JobId"
    );
    let retargeted_job_id = visitor.jobs[1].0;
    assert_ne!(retargeted_job_id, job_id);
    assert!(
        !visitor.jobs[1].1,
        "mid-job SetTarget re-emit must keep clean_jobs = false"
    );

    // Submitting a share for the job issued under target_id=1 must keep target_id=1.
    let share = Share {
        id: job_id,
        nonce: 0x1234_5678,
        ntime: 1_700_000_010,
        version_bits: 0,
        extranonce_2: &[0x11, 0x22, 0x33, 0x44],
    };
    client.submit(&share).expect("submit queued");
    let ev = client.drive(&mut transport).await.expect("flush ok");
    assert_eq!(ev, DriveEvent::OutboundFlushed);

    let sub_frame = read_self_framed(&mut server_io).await;
    let StratumMessage::SubmitShare(sub) = decode_payload(&sub_frame).expect("valid SubmitShare")
    else {
        panic!("expected SubmitShare");
    };
    assert_eq!(sub.job_id, 101);
    assert_eq!(sub.target_id, 1);

    // Submitting a share for the re-emitted job must use target_id=2 on the same wire job_id.
    let share2 = Share {
        id: retargeted_job_id,
        nonce: 0x8765_4321,
        ntime: 1_700_000_010,
        version_bits: 0,
        extranonce_2: &[0x55, 0x66, 0x77, 0x88],
    };
    client.submit(&share2).expect("submit queued");
    let ev = client.drive(&mut transport).await.expect("flush ok");
    assert_eq!(ev, DriveEvent::OutboundFlushed);

    let sub_frame2 = read_self_framed(&mut server_io).await;
    let StratumMessage::SubmitShare(sub2) = decode_payload(&sub_frame2).expect("valid SubmitShare")
    else {
        panic!("expected SubmitShare");
    };
    assert_eq!(sub2.job_id, 101);
    assert_eq!(sub2.target_id, 2);
}

#[tokio::test]
async fn rejects_payout_address_for_wrong_network_magic() {
    // Testnet address against mainnet RegisterResponse (TV2).
    let config = SlConfig::new(
        "worker01",
        Some("tb1q926s020s7nl8nv47vk5tgrfr3ckt8ja2um2k7z"),
        None,
    )
    .expect("valid config");

    let mut client = StratumLocalClient::new(&config);
    let (client_io, mut server_io) = tokio::io::duplex(4096);
    let mut transport = FromTokio::new(client_io);
    let mut visitor = RecordingVisitor::default();

    server_io
        .write_all(&hex_decode(TV2_REGISTER_RESPONSE))
        .await
        .expect("write TV2");

    let ev = client.drive(&mut transport).await.expect("drive ok");
    assert_eq!(ev, DriveEvent::FrameReceived);
    client.accept(&mut visitor);

    let err = client
        .drive(&mut transport)
        .await
        .expect_err("wrong-network payout address must reject session");
    assert_eq!(
        err,
        Error::SessionRejected(SessionRejection::RegisterRefused)
    );
}

#[tokio::test]
async fn fails_session_on_invalid_inbound_frame_direction() {
    let config = SlConfig::new("worker01", None, None).expect("valid config");
    let mut client = StratumLocalClient::new(&config);
    let (client_io, mut server_io) = tokio::io::duplex(4096);
    let mut transport = FromTokio::new(client_io);
    let mut visitor = RecordingVisitor::default();

    // Server illegally sends a client-to-server RegisterRequest.
    let mut bad_buf = [0u8; 128];
    let bad_len = stratum_local_proto::encode_frame(
        &StratumMessage::RegisterRequest(stratum_local_proto::RegisterRequest {
            user_identity: "bad",
            user_agent: "bad",
            nominal_hash_rate: 0,
        }),
        &mut bad_buf,
    )
    .expect("encode RegisterRequest");
    server_io
        .write_all(&bad_buf[..bad_len])
        .await
        .expect("write bad frame");

    let ev = client.drive(&mut transport).await.expect("drive ok");
    assert_eq!(ev, DriveEvent::FrameReceived);
    client.accept(&mut visitor);

    let err = client
        .drive(&mut transport)
        .await
        .expect_err("invalid inbound message direction must fail with Decode");
    assert_eq!(err, Error::Decode);
}
