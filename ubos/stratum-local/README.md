# stratum-local

`no_std`, zero-allocation Stratum Local protocol adapter implementing
`mining_protocol::MiningClient`.

## Overview

Connects to a Stratum Local server over Direct Framed TCP
(`stratum-local://`, default port `3332`) using self-framing
single-segment unpacked Cap'n Proto `StratumMessage` frames.

Supports:

- Registration (`RegisterRequest` / `RegisterResponse`) with optional
  network magic verification
- Dynamic difficulty targets (`SetTarget`)
- Candidate jobs (`MiningJob`) in both Open Mode and Closed Mode
- Single-pass coinbase `txid` and Merkle root derivation
- Optional miner-managed payouts (`minerVouts`) from a configured
  Bitcoin payout address (P2PKH, P2SH, P2WPKH, P2WSH, P2TR) when
  `unallocatedSats > 0`
- Optional vanity graffiti (`minerGraffiti`) within `graffitiBudget`
- Share submission (`SubmitShare`) and correlation (`ShareResponse`)

## Related crates

- `mining-protocol`: protocol-agnostic `MiningClient` trait
- `stratum-client`: session integration layer
- `stratum-v1`, `stratum-v2`: sibling protocol adapters
