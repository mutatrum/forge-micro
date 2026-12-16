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

//! Unit tests for blob framing and storage error paths.

use core::num::NonZeroU32;

use ubos_core::units::{Efficiency, Frequency, Power, Temperature, Voltage};

use crate::seed::Taken;
use crate::tests_fixture::default_config;
use crate::{
    ApiConfig, Config, CoolingConfig, FanMode, FrequencyVoltageTarget, LOAD_BUFFER_SIZE, LoadError,
    MinerConfig, NetworkConfig, NetworkMode, PidConfig, PidTarget, PoolEntry, PowerTarget,
    ProtocolKind, Seed, SeedField, Source, Statistic, TAKEN_BUFFER_SIZE, TemperatureDescriptor,
    ThermalConfig, Tuning, decode_blob, encode_blob,
};

#[test]
fn round_trip_default() {
    let config = default_config();
    let mut buffer = [0u8; 512];
    let length = encode_blob(&config, &mut buffer).expect("encode must succeed");
    let decoded: Config = decode_blob::<()>(&buffer[..length]).expect("decode must succeed");
    assert_eq!(decoded, config);
}

#[test]
fn round_trip_static_network() {
    let mut dns = heapless::Vec::new();
    dns.push([1, 1, 1, 1]).expect("dns slot available");
    dns.push([8, 8, 8, 8]).expect("dns slot available");
    let config = Config {
        network: NetworkConfig {
            mode: NetworkMode::Static {
                address: [192, 168, 1, 50],
                prefix_len: 24,
                gateway: [192, 168, 1, 1],
                dns,
            },
            hostname: heapless::String::try_from("miner-1").expect("BUG: hostname fits"),
        },
        ..default_config()
    };
    let mut buffer = [0u8; 512];
    let length = encode_blob(&config, &mut buffer).expect("encode must succeed");
    let decoded: Config = decode_blob::<()>(&buffer[..length]).expect("decode must succeed");
    assert_eq!(decoded, config);
}

#[test]
fn schema_mismatch_returns_error() {
    let blob = [0u8; 32];
    let result = decode_blob::<()>(&blob);
    match result {
        Err(LoadError::SchemaMismatch { stored, expected }) => {
            assert_eq!(stored, [0u8; 8]);
            assert_eq!(expected, Config::SCHEMA_HASH);
        }
        other => panic!("expected SchemaMismatch, got {other:?}"),
    }
}

#[test]
fn corrupted_payload_returns_corrupt() {
    let config = default_config();
    let mut buffer = [0u8; 512];
    let length = encode_blob(&config, &mut buffer).expect("encode must succeed");
    if length > 8 {
        buffer[8] ^= 0xFF;
    }
    let result = decode_blob::<()>(&buffer[..length]);
    assert!(
        matches!(result, Err(LoadError::Corrupt)),
        "expected Corrupt, got {result:?}"
    );
}

/// Golden snapshot guards the schema hash and the default-config encoding.
///
/// These hardcoded values were captured on first run. Any change to
/// `Config`'s field set, field order, field types, or type names shifts
/// the schema hash, breaks this test, and forces the developer to
/// consciously update both the expected hash and the golden bytes before
/// the commit can land.
///
/// Precondition: the `POOL_*` env vars consumed by [`Config::for_board`]
/// must be unset at build time. The golden bytes capture the unmodified
/// factory defaults; setting any override shifts the encoded payload.
// Schema hash for ubos_config::Config as of this commit.
// Update this when Config's shape changes.
const EXPECTED_HASH: [u8; 8] = [106, 216, 242, 114, 108, 37, 39, 57];

// Postcard encoding of default_config() with the schema-hash prefix.
// 127 bytes total: 8-byte hash + 117-byte pre-network payload + 2-byte
// network section.
// Update this when Config's default values or shape changes.
const EXPECTED_BLOB: &[u8] = &[
    106, 216, 242, 114, 108, 37, 39, 57, // schema hash
    1,  // pool: heapless::Vec<PoolEntry, 3> (length=1)
    19, 115, 116, 114, 97, 116, 117, 109, 46, 98, 114, 97, 105, 105, 110, 115, 46, 99, 111,
    109, // pool[0].host = "stratum.braiins.com" (len 19)
    133, 26, // pool[0].port = 3333 (varint)
    0,  // pool[0].user = "" (len 0)
    1,  // pool[0].protocol tag = 1 (Sv2)
    1,  // pool[0].protocol.pool_pubkey = Some
    41, 149, 76, 151, 69, 107, 89, 156, 131, 111, 112, 245, 8, 214, 25, 211, 40, 82, 123, 184, 114,
    41, 215, 215, 210, 230, 126, 109, 205, 24, 235, 207, //
    0,   // pool[0].weight = 0 (varint)
    1, 240, 144, 10, // thermal.dangerous_hashboard_temp = Some(83000) (zigzag varint)
    0,  // thermal.dangerous_chip_temp = None: a BMM101 reads no die
    144, 191, 5, // thermal.cooldown_temp = 45000 (zigzag varint)
    0, // cooling.mode = Auto (variant 0)
    0, // cooling.target.source = Hashboard (variant 0)
    0, // cooling.target.statistic = Max (variant 0)
    192, 169, 7,  // cooling.target.temp = 60000 (zigzag varint)
    50, // cooling.fixed_fan_pwm = 50 (varint)
    20, // cooling.pid.min_fan_pwm = 20 (varint)
    0, 0, 0, 0, 0, 0, 20, 192, // cooling.pid.p_gain = -5.0f64
    51, 51, 51, 51, 51, 51, 195, 191, // cooling.pid.i_gain = -0.15f64
    0, 0, 0, 0, 0, 0, 89, 192, // cooling.pid.d_gain = -100.0f64
    10,  // cooling.pid.smoother_half_decay_secs = 10 (varint)
    0,   // cooling.pid.input_smoother_half_decay_secs = 0 (varint)
    0,   // miner.tuning = Fixed (variant 0)
    200, 133, 32, // miner.tuning.Fixed.frequency_khz = 525000 (varint)
    248, 10, // miner.tuning.Fixed.voltage_mv = 1400 (varint)
    4, 114, 111, 111, 116, // api.username = "root"
    4, 114, 111, 111, 116, // api.password = "root"
    0,   // network.mode tag = 0 (Dhcp)
    0,   // network.hostname = "" (len 0)
];

// The golden bytes capture the BMM101 factory defaults, which is what
// the fixture config holds.
#[test]
fn golden_snapshot() {
    assert!(
        option_env!("POOL_HOST").is_none()
            && option_env!("POOL_PORT").is_none()
            && option_env!("POOL_USER").is_none(),
        "POOL_* env vars override the default pool; unset them to run this test",
    );

    assert_eq!(Config::SCHEMA_HASH, EXPECTED_HASH);

    let config = default_config();
    let mut buffer = [0u8; 512];
    let length = encode_blob(&config, &mut buffer).expect("encode must succeed");
    assert_eq!(&buffer[..length], EXPECTED_BLOB);
}

/// A string of `N` bytes, the most its capacity holds.
fn filled<const N: usize>() -> heapless::String<N> {
    let mut string = heapless::String::new();
    for _ in 0..N {
        string.push('a').expect("BUG: fill exceeds capacity");
    }
    string
}

// The widest record has exactly the length of the record buffer, so a
// config the operator can save always reaches flash and the buffer holds
// no stack it never uses. StratumLocal with a full payout address and
// graffiti is wider than SV1 and SV2, and static addressing is wider
// than DHCP.
#[test]
fn widest_record_fills_the_buffer() {
    let entry = PoolEntry {
        host: filled(),
        port: u16::MAX,
        user: filled(),
        protocol: ProtocolKind::StratumLocal {
            payout_address: Some(filled()),
            graffiti: Some(filled()),
        },
        weight: u32::MAX,
    };
    let mut pool = heapless::Vec::new();
    while pool.push(entry.clone()).is_ok() {}
    let mut dns = heapless::Vec::new();
    while dns.push([u8::MAX; 4]).is_ok() {}
    let coldest = Temperature::from_millicelsius(i32::MIN);
    let widest = Config {
        pool,
        thermal: ThermalConfig {
            dangerous: TemperatureDescriptor {
                chip: Some(coldest),
                hashboard: Some(coldest),
            },
            cooldown_temp: coldest,
        },
        cooling: CoolingConfig {
            mode: FanMode::Fixed,
            target: PidTarget {
                source: Source::Chip,
                statistic: Statistic::Mean,
                temp: coldest,
            },
            fixed_fan_pwm: u8::MAX,
            pid: PidConfig {
                min_fan_pwm: u8::MAX,
                p_gain: f64::MAX,
                i_gain: f64::MAX,
                d_gain: f64::MAX,
                smoother_half_decay_secs: u32::MAX,
                input_smoother_half_decay_secs: u32::MAX,
            },
        },
        miner: MinerConfig {
            tuning: Tuning::Power(PowerTarget {
                input_power: Power::from_mw(u32::MAX),
                efficiency: Efficiency::from_mj_per_th(NonZeroU32::MAX),
            }),
        },
        api: ApiConfig {
            username: filled(),
            password: filled(),
        },
        network: NetworkConfig {
            mode: NetworkMode::Static {
                address: [u8::MAX; 4],
                prefix_len: u8::MAX,
                gateway: [u8::MAX; 4],
                dns,
            },
            hostname: filled(),
        },
    };

    let mut buffer = [0u8; 2 * LOAD_BUFFER_SIZE];
    let length = encode_blob(&widest, &mut buffer).expect("BUG: the probe holds any record");
    // Version 3 with StratumLocal is wider than version 1's 1408-byte
    // ceiling, so the live widest record sizes the buffer directly.
    assert_eq!(length, LOAD_BUFFER_SIZE);
}

#[test]
fn widest_seed_record_fills_its_buffer() {
    let widest = Seed {
        pool: Some(SeedField {
            value: heapless::Vec::new(),
            fingerprint: u32::MAX,
        }),
        api: Some(SeedField {
            value: ApiConfig::default(),
            fingerprint: u32::MAX,
        }),
        network_mode: Some(SeedField {
            value: NetworkMode::Dhcp,
            fingerprint: u32::MAX,
        }),
    };
    let mut taken = Taken::default();
    widest.apply(&mut default_config(), &mut taken);

    let mut buffer = [0u8; 2 * TAKEN_BUFFER_SIZE];
    let record = postcard::to_slice(&taken, &mut buffer).expect("BUG: the probe holds any record");
    assert_eq!(record.len(), TAKEN_BUFFER_SIZE);
}

// The two tunings keep the bytes the integers they replaced stored: a
// variant tag, then each field as a varint, with no wrapper around a
// unit.
#[test]
fn tuning_encoding_is_unchanged() {
    let mut buffer = [0u8; 16];
    let fixed = Tuning::Fixed(FrequencyVoltageTarget {
        frequency: Frequency::from_khz(525_000),
        voltage: Voltage::from_mv(1_400),
    });
    let written = postcard::to_slice(&fixed, &mut buffer).expect("BUG: the buffer holds a tuning");
    assert_eq!(
        written,
        [
            0, // Fixed
            200, 133, 32, // frequency = 525000
            248, 10, // voltage = 1400
        ]
    );
    let power = Tuning::Power(PowerTarget {
        input_power: Power::from_mw(44_000),
        efficiency: Efficiency::from_mj_per_th(NonZeroU32::new(40_000).expect("nonzero")),
    });
    let written = postcard::to_slice(&power, &mut buffer).expect("BUG: the buffer holds a tuning");
    assert_eq!(
        written,
        [
            1, // Power
            224, 215, 2, // input power = 44000
            192, 184, 2, // efficiency = 40000
        ]
    );
}
